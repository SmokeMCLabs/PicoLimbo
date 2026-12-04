use blocks_report::{get_block_id, get_block_report_id_mapping, load_internal_mapping};
use minecraft_protocol::prelude::ProtocolVersion;

/// Returns the 1.8 `(id, meta)` of the first internal state of `name` having all `properties`.
fn legacy_of(name: &str, properties: &[(&str, &str)]) -> (u16, u16) {
    let internal_mapping = load_internal_mapping().unwrap();
    let report_mapping = get_block_report_id_mapping(ProtocolVersion::V1_8).unwrap();

    let block = internal_mapping
        .mapping
        .inner()
        .iter()
        .find(|block| block.name == name)
        .unwrap_or_else(|| panic!("{name} not found"));
    let state = block
        .states
        .inner()
        .iter()
        .find(|state| {
            properties.iter().all(|(key, value)| {
                state
                    .properties
                    .inner()
                    .iter()
                    .any(|p| p.name == *key && p.value == *value)
            })
        })
        .unwrap_or_else(|| panic!("{name}{properties:?} not found"));

    let id = get_block_id(&report_mapping, state.state_data.internal_id()).unwrap();
    (id >> 4, id & 0xF)
}

#[test]
fn simple_blocks() {
    assert_eq!(legacy_of("minecraft:air", &[]), (0, 0));
    assert_eq!(legacy_of("minecraft:stone", &[]), (1, 0));
    assert_eq!(legacy_of("minecraft:polished_andesite", &[]), (1, 6));
    assert_eq!(legacy_of("minecraft:red_wool", &[]), (35, 14));
}

#[test]
fn derived_properties_use_closest_state() {
    // Shape and connections are computed by legacy clients
    assert_eq!(
        legacy_of(
            "minecraft:oak_stairs",
            &[
                ("facing", "north"),
                ("half", "top"),
                ("shape", "inner_left")
            ]
        ),
        (53, 7)
    );
    assert_eq!(
        legacy_of("minecraft:oak_fence", &[("east", "true")]),
        (85, 0)
    );
    assert_eq!(
        legacy_of("minecraft:grass_block", &[("snowy", "true")]),
        (2, 0)
    );
}

#[test]
fn fluids_are_stationary() {
    assert_eq!(legacy_of("minecraft:water", &[("level", "0")]), (9, 0));
    assert_eq!(legacy_of("minecraft:lava", &[("level", "0")]), (11, 0));
}

#[test]
fn renamed_and_unknown_blocks() {
    assert_eq!(legacy_of("minecraft:short_grass", &[]), (31, 1));
    assert_eq!(legacy_of("minecraft:cave_air", &[]), (0, 0));
    // Added in 1.9, does not exist in 1.8
    assert_eq!(legacy_of("minecraft:end_rod", &[]), (1, 0));
}
