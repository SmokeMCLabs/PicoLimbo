//! Builds report mappings for versions before 1.13 (pre-flattening).
//!
//! Before 1.13, blocks are identified by a numeric id and a 4-bit metadata value.
//! On the wire, a block state is encoded as `id << 4 | meta`. The mappings built here
//! map every internal (post-flattening) block state to that legacy value.
//!
//! The source data, `data_generator/data/legacy_blocks.json`, maps each legacy `id:meta` to the 1.13 block state it
//! became after the flattening (data from PrismarineJS/minecraft-data, MIT licensed).
//! Many modern states have no exact legacy counterpart, because legacy clients compute some
//! properties themselves (fence connections, stair shapes, snowy grass...). For those, the legacy
//! entry of the same block sharing the most property values is picked.

use crate::build_report_mappings::ReportMapping;
use blocks_report_data::internal_mapping::InternalMapping;
use blocks_report_data::report_mapping::BlocksReportId;
use minecraft_protocol::prelude::LengthPaddedVec;
use protocol_version::protocol_version::ProtocolVersion;
use quote::quote;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const LEGACY_AIR: BlocksReportId = 0;
const LEGACY_STONE: BlocksReportId = 1 << 4;

/// Blocks that were renamed after 1.13, mapped to their 1.13 name.
const RENAMED_BLOCKS: &[(&str, &str)] = &[
    ("minecraft:short_grass", "minecraft:grass"),
    ("minecraft:dirt_path", "minecraft:grass_path"),
    ("minecraft:oak_sign", "minecraft:sign"),
    ("minecraft:oak_wall_sign", "minecraft:wall_sign"),
    ("minecraft:smooth_stone_slab", "minecraft:stone_slab"),
    ("minecraft:cave_air", "minecraft:air"),
    ("minecraft:void_air", "minecraft:air"),
];

/// Legacy ids that should not be picked when another candidate matches equally well.
/// Flowing water (8) and flowing lava (10) are only updated by the server,
/// the stationary variants (9 and 11) are the ones found in saved worlds.
const DISCOURAGED_LEGACY_IDS: &[u16] = &[8, 10];

struct LegacyState {
    report_id: BlocksReportId,
    properties: HashMap<String, String>,
}

/// Pre-flattening versions with a report mapping, with the highest block id each one knows.
const LEGACY_VERSIONS: &[(ProtocolVersion, u16)] = &[(ProtocolVersion::V1_8, 197)];

pub fn build_legacy_report_mappings(
    data_dir: &Path,
    internal_mapping: &InternalMapping,
) -> anyhow::Result<Vec<ReportMapping>> {
    let legacy_path = data_dir.join("legacy_blocks.json");
    let raw: HashMap<String, String> = serde_json::from_str(&fs::read_to_string(&legacy_path)?)?;

    LEGACY_VERSIONS
        .iter()
        .map(|&(protocol_version, max_block_id)| {
            let legacy_states = parse_legacy_states(&raw, max_block_id)?;
            let mapping = map_internal_states(internal_mapping, &legacy_states);
            Ok(ReportMapping {
                protocol_version,
                mapping: LengthPaddedVec::new(mapping),
            })
        })
        .collect()
}

fn parse_legacy_states(
    raw: &HashMap<String, String>,
    max_block_id: u16,
) -> anyhow::Result<HashMap<String, Vec<LegacyState>>> {
    let mut states: HashMap<String, Vec<LegacyState>> = HashMap::new();

    for (legacy_key, state_string) in raw {
        let (id, meta) = legacy_key
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("Invalid legacy key {legacy_key}"))?;
        let id: u16 = id.parse()?;
        let meta: u16 = meta.parse()?;
        anyhow::ensure!(meta < 16, "Invalid metadata in {legacy_key}");
        if id > max_block_id {
            continue;
        }

        let (name, properties) = parse_state_string(state_string);
        states.entry(name).or_default().push(LegacyState {
            report_id: (id << 4) | meta,
            properties,
        });
    }

    // Deterministic order: lowest legacy value first
    for candidates in states.values_mut() {
        candidates.sort_by_key(|state| state.report_id);
    }

    Ok(states)
}

/// Parses `minecraft:name[key=value,...]` into its name and properties.
fn parse_state_string(state: &str) -> (String, HashMap<String, String>) {
    match state.split_once('[') {
        Some((name, rest)) => {
            let properties = rest
                .trim_end_matches(']')
                .split(',')
                .filter_map(|pair| pair.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            (name.to_string(), properties)
        }
        None => (state.to_string(), HashMap::new()),
    }
}

fn map_internal_states(
    internal_mapping: &InternalMapping,
    legacy_states: &HashMap<String, Vec<LegacyState>>,
) -> Vec<BlocksReportId> {
    let state_count = internal_mapping
        .mapping
        .inner()
        .iter()
        .map(|block| block.states.inner().len())
        .sum();
    let mut mapping = vec![LEGACY_STONE; state_count];

    for block in internal_mapping.mapping.inner() {
        let legacy_name = RENAMED_BLOCKS
            .iter()
            .find(|(modern, _)| *modern == block.name)
            .map_or(block.name.as_str(), |(_, legacy)| legacy);

        for state in block.states.inner() {
            let internal_id = state.state_data.internal_id() as usize;
            let report_id = if legacy_name == "minecraft:air" {
                LEGACY_AIR
            } else {
                legacy_states
                    .get(legacy_name)
                    .and_then(|candidates| {
                        best_candidate(candidates, |key, value| {
                            state
                                .properties
                                .inner()
                                .iter()
                                .any(|p| p.name == key && p.value == value)
                        })
                    })
                    .unwrap_or(LEGACY_STONE)
            };
            mapping[internal_id] = report_id;
        }
    }

    mapping
}

/// Picks the candidate sharing the most property values with the state.
fn best_candidate(
    candidates: &[LegacyState],
    has_property: impl Fn(&str, &str) -> bool,
) -> Option<BlocksReportId> {
    candidates
        .iter()
        .map(|candidate| {
            let matching = candidate
                .properties
                .iter()
                .filter(|(key, value)| has_property(key, value))
                .count();
            let preferred = !DISCOURAGED_LEGACY_IDS.contains(&(candidate.report_id >> 4));
            // Ties are broken by the lowest legacy value, candidates being sorted
            (matching, preferred, std::cmp::Reverse(candidate.report_id))
        })
        .max()
        .map(|(_, _, std::cmp::Reverse(report_id))| report_id)
}

/// Generates `LEGACY_BLOCK_STATES`, every legacy value (`id << 4 | meta`) with the complete block
/// state it became after the flattening, sorted by legacy value. Used to load MCEdit `.schematic`
/// files.
pub fn generate_legacy_block_states(
    data_dir: &Path,
    out_path: &Path,
    internal_mapping: &InternalMapping,
) -> anyhow::Result<()> {
    let legacy_path = data_dir.join("legacy_blocks.json");
    let raw: HashMap<String, String> = serde_json::from_str(&fs::read_to_string(&legacy_path)?)?;

    let mut entries = Vec::with_capacity(raw.len());
    for (legacy_key, state) in &raw {
        let (id, meta) = legacy_key
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("Invalid legacy key {legacy_key}"))?;
        let value: u16 = (id.parse::<u16>()? << 4) | meta.parse::<u16>()?;
        let state = complete_state(internal_mapping, state)
            .ok_or_else(|| anyhow::anyhow!("No block state matches {state} ({legacy_key})"))?;
        entries.push((value, state));
    }
    entries.sort_by_key(|(value, _)| *value);

    let values = entries.iter().map(|(value, _)| value);
    let states = entries.iter().map(|(_, state)| state);
    let code = quote! {
        /// Every legacy block value (`id << 4 | meta`, before 1.13) with the block state it
        /// became after the flattening, sorted by legacy value.
        pub static LEGACY_BLOCK_STATES: &[(u16, &str)] = &[#((#values, #states)),*];
    };
    fs::write(out_path.join("legacy_block_states.rs"), code.to_string())?;
    Ok(())
}

/// The flattening table omits some properties (`waterlogged`...). Finds the full state having
/// all the given properties, taking the default value for the others, and prefers the states
/// with the fewest properties, which are the oldest ones.
fn complete_state(internal_mapping: &InternalMapping, state: &str) -> Option<String> {
    let (name, properties) = parse_state_string(state);
    let block = internal_mapping
        .mapping
        .inner()
        .iter()
        .find(|block| block.name == name)?;
    let default_state = block.states.inner().iter().find(|candidate| {
        candidate.state_data.internal_id() == block.default_state_data.internal_id()
    })?;
    let default_properties = default_state.properties.inner();

    let best = block
        .states
        .inner()
        .iter()
        .filter(|candidate| {
            properties.iter().all(|(key, value)| {
                candidate
                    .properties
                    .inner()
                    .iter()
                    .any(|p| &p.name == key && &p.value == value)
            })
        })
        .min_by_key(|candidate| {
            let differing_defaults = candidate
                .properties
                .inner()
                .iter()
                .filter(|p| !default_properties.contains(p))
                .count();
            (
                candidate.properties.inner().len(),
                differing_defaults,
                candidate.state_data.internal_id(),
            )
        })?;

    let properties = best.properties.inner();
    if properties.is_empty() {
        return Some(name);
    }
    let properties = properties
        .iter()
        .map(|p| format!("{}={}", p.name, p.value))
        .collect::<Vec<_>>()
        .join(",");
    Some(format!("{name}[{properties}]"))
}
