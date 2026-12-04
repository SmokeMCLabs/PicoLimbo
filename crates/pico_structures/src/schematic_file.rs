use blocks_report::get_legacy_block_state;
use minecraft_protocol::prelude::{Coordinates, InvalidCoordinateVec};
use pico_nbt::{NbtOptions, Value, from_path_with_options, from_value};
use serde::de::Error;
use serde::{Deserialize, Deserializer};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use tracing::{debug, warn};

#[derive(Deserialize, Debug)]
#[serde(untagged)]
pub enum SchematicFile {
    V3(SchematicV3Wrapper),
    V2(SchematicV2),
    /// MCEdit / WorldEdit `.schematic` file, from before 1.13. Never deserialized directly,
    /// see [`McEditSchematic::from_nbt`].
    #[serde(skip)]
    McEdit(McEditSchematic),
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
pub struct SchematicV3Wrapper {
    schematic: SchematicV3,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
#[allow(dead_code)]
pub struct SchematicV3 {
    version: i32,
    data_version: i32,
    #[serde(default)]
    metadata: Option<Metadata>,
    width: u16,
    height: u16,
    length: u16,
    #[serde(default)]
    offset: Option<[i32; 3]>,
    blocks: BlockContainer,
    #[serde(default)]
    biomes: Option<BiomeContainer>,
    #[serde(default)]
    entities: Option<Vec<Value>>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
struct BlockContainer {
    palette: HashMap<String, i32>,
    #[serde(deserialize_with = "deserialize_var_int_array")]
    data: Vec<i32>,
    #[serde(skip)]
    block_entities: Option<Vec<BlockEntity>>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
#[allow(dead_code)]
struct BiomeContainer {
    palette: HashMap<String, i32>,
    #[serde(deserialize_with = "deserialize_var_int_array")]
    data: Vec<i32>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
#[allow(dead_code)]
pub struct SchematicV2 {
    version: i32,
    #[serde(default)]
    data_version: Option<i32>,
    #[serde(default)]
    metadata: Option<Metadata>,
    width: u16,
    height: u16,
    length: u16,
    #[serde(default)]
    offset: Option<[i32; 3]>,
    #[serde(default)]
    palette_max: i32,
    palette: HashMap<String, i32>,
    #[serde(alias = "BlockData", deserialize_with = "deserialize_var_int_array")]
    block_data: Vec<i32>,
    #[serde(skip)]
    block_entities: Option<Vec<BlockEntity>>,
    #[serde(default)]
    entities: Option<Vec<Value>>,
    #[serde(default)]
    biome_palette_max: Option<i32>,
    #[serde(default)]
    biome_palette: Option<HashMap<String, i32>>,
    #[serde(
        alias = "BiomeData",
        deserialize_with = "deserialize_opt_var_int_array",
        default
    )]
    biome_data: Option<Vec<i32>>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
#[allow(dead_code)]
struct Metadata {
    name: Option<String>,
    author: Option<String>,
    date: Option<i64>,
    required_mods: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct BlockEntity {
    position: Vec<i32>,
    identifier: String,
    data: Value,
}

impl BlockEntity {
    pub fn position(&self) -> Result<Coordinates, InvalidCoordinateVec> {
        Coordinates::try_from(self.position.clone())
    }

    pub fn identifier(&self) -> &str {
        self.identifier.as_str()
    }

    pub fn data(&self) -> &Value {
        &self.data
    }
}

/// MCEdit / WorldEdit `.schematic` file (before 1.13).
///
/// Blocks are stored as numeric ids and metadata. They are converted on load to the same
/// palette representation as Sponge schematics, using the 1.13 flattening table.
#[derive(Debug)]
pub struct McEditSchematic {
    /// Width, height and length
    dimensions: [i32; 3],
    /// 1.13 block state string -> palette index
    palette: HashMap<String, i32>,
    /// Palette indices, indexed by `(y * length + z) * width + x`
    block_data: Vec<i32>,
    block_entities: Vec<BlockEntity>,
}

impl McEditSchematic {
    fn from_nbt(root: &mut pico_nbt::IndexMap<String, Value>) -> pico_nbt::Result<Self> {
        fn missing(tag: &str) -> pico_nbt::Error {
            pico_nbt::Error::Message(format!("Missing or invalid {tag} tag"))
        }
        fn dimension(
            root: &pico_nbt::IndexMap<String, Value>,
            tag: &str,
        ) -> pico_nbt::Result<usize> {
            match root.get(tag) {
                // Stored as a signed short, but sizes up to 65535 are valid
                Some(Value::Short(size)) => Ok(usize::from(*size as u16)),
                _ => Err(missing(tag)),
            }
        }
        fn byte_array(root: &mut pico_nbt::IndexMap<String, Value>, tag: &str) -> Option<Vec<u8>> {
            match root.swap_remove(tag) {
                Some(Value::ByteArray(bytes)) => Some(bytes),
                _ => None,
            }
        }

        let width = dimension(root, "Width")?;
        let height = dimension(root, "Height")?;
        let length = dimension(root, "Length")?;
        let volume = width * height * length;

        let blocks = byte_array(root, "Blocks").ok_or_else(|| missing("Blocks"))?;
        let data = byte_array(root, "Data").ok_or_else(|| missing("Data"))?;
        // Upper 4 bits of block ids above 255, two blocks per byte
        let add_blocks = byte_array(root, "AddBlocks").unwrap_or_default();
        if blocks.len() < volume || data.len() < volume {
            return Err(pico_nbt::Error::Message(
                "Blocks or Data is smaller than the schematic volume".into(),
            ));
        }

        let mut palette: HashMap<String, i32> = HashMap::new();
        let mut legacy_to_palette: HashMap<u16, i32> = HashMap::new();
        let mut unknown_blocks = BTreeSet::new();
        let block_data = (0..volume)
            .map(|index| {
                let add = add_blocks.get(index >> 1).map_or(0, |&byte| {
                    if index & 1 == 0 {
                        byte & 0x0F
                    } else {
                        byte >> 4
                    }
                });
                let id = (u16::from(add) << 8) | u16::from(blocks[index]);
                let legacy_value = (id << 4) | u16::from(data[index] & 0x0F);

                *legacy_to_palette.entry(legacy_value).or_insert_with(|| {
                    let state = get_legacy_block_state(legacy_value).unwrap_or_else(|| {
                        unknown_blocks.insert(id);
                        "minecraft:air"
                    });
                    let next_index = palette.len() as i32;
                    *palette.entry(state.to_string()).or_insert(next_index)
                })
            })
            .collect();

        if !unknown_blocks.is_empty() {
            warn!("Unknown legacy block ids replaced by air: {unknown_blocks:?}");
        }

        let block_entities = match root.swap_remove("TileEntities") {
            Some(Value::List(entities)) => entities
                .into_iter()
                .filter_map(Self::block_entity_from_nbt)
                .collect(),
            _ => Vec::new(),
        };

        Ok(Self {
            dimensions: [width as i32, height as i32, length as i32],
            palette,
            block_data,
            block_entities,
        })
    }

    fn block_entity_from_nbt(entity: Value) -> Option<BlockEntity> {
        let fields = entity.get_compound()?;
        let coordinate = |key: &str| match fields.get(key) {
            Some(Value::Int(value)) => Some(*value),
            _ => None,
        };
        let (Some(x), Some(y), Some(z)) = (coordinate("x"), coordinate("y"), coordinate("z"))
        else {
            debug!("Skipping block entity without position");
            return None;
        };
        let Some(Value::String(id)) = fields.get("id") else {
            debug!("Skipping block entity without id");
            return None;
        };
        let identifier = legacy_block_entity_id(id);
        Some(BlockEntity {
            position: vec![x, y, z],
            identifier,
            data: entity,
        })
    }
}

/// Converts block entity ids used before 1.11 (`Sign`, `MobSpawner`...) to namespaced ids.
fn legacy_block_entity_id(id: &str) -> String {
    let modern = match id {
        "Airportal" => "end_portal",
        "Banner" => "banner",
        "Beacon" => "beacon",
        "Cauldron" => "brewing_stand",
        "Chest" => "chest",
        "Comparator" => "comparator",
        "Control" => "command_block",
        "DLDetector" => "daylight_detector",
        "Dropper" => "dropper",
        "EnchantTable" => "enchanting_table",
        "EnderChest" => "ender_chest",
        "FlowerPot" => "flower_pot",
        "Furnace" => "furnace",
        "Hopper" => "hopper",
        "MobSpawner" => "mob_spawner",
        "Music" => "noteblock",
        "Piston" => "piston",
        "RecordPlayer" => "jukebox",
        "Sign" => "sign",
        "Skull" => "skull",
        "Trap" => "dispenser",
        other if other.contains(':') => return other.to_string(),
        other => return format!("minecraft:{}", other.to_lowercase()),
    };
    format!("minecraft:{modern}")
}

fn deserialize_opt_var_int_array<'de, D>(deserializer: D) -> Result<Option<Vec<i32>>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    struct Wrapper(#[serde(deserialize_with = "deserialize_var_int_array")] Vec<i32>);

    let v = Option::<Wrapper>::deserialize(deserializer)?;
    Ok(v.map(|Wrapper(k)| k))
}

fn deserialize_var_int_array<'de, D>(deserializer: D) -> Result<Vec<i32>, D::Error>
where
    D: Deserializer<'de>,
{
    let bytes: Vec<u8> = serde_bytes::deserialize(deserializer)?;
    let mut integers = Vec::new();
    let mut iter = bytes.into_iter();

    while iter.len() > 0 {
        let (mut value, mut shift) = (0, 0);
        loop {
            let byte = iter
                .next()
                .ok_or_else(|| Error::custom("var int truncated"))?;
            value |= i32::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift >= 32 {
                return Err(Error::custom("var int too large"));
            }
        }
        integers.push(value);
    }
    Ok(integers)
}

impl SchematicFile {
    pub fn from_path(path: &Path) -> pico_nbt::Result<Self> {
        let (_, value) = from_path_with_options(path, NbtOptions::new().dynamic_lists(true))?;
        Self::from_nbt(value)
    }

    pub fn from_nbt(mut value: Value) -> pico_nbt::Result<Self> {
        fn compound(value: &mut Value) -> pico_nbt::Result<&mut pico_nbt::IndexMap<String, Value>> {
            match value {
                Value::Compound(map) => Ok(map),
                _ => Err(pico_nbt::Error::Message(
                    "Expected schematic compound".into(),
                )),
            }
        }

        let root = compound(&mut value)?;
        if matches!(root.get("Blocks"), Some(Value::ByteArray(_))) {
            return McEditSchematic::from_nbt(root).map(Self::McEdit);
        }
        let (container, is_v3) = match root.get_mut("Schematic") {
            Some(schematic) => {
                let blocks = compound(schematic)?
                    .get_mut("Blocks")
                    .ok_or_else(|| pico_nbt::Error::Message("Missing Blocks compound".into()))?;
                (compound(blocks)?, true)
            }
            None => (root, false),
        };
        let block_entities = container
            .swap_remove("BlockEntities")
            .or_else(|| container.swap_remove("TileEntities"));
        let block_entities = match block_entities {
            None => None,
            Some(Value::List(block_entities)) => Some(
                block_entities
                    .into_iter()
                    .map(|mut entity| {
                        let fields = compound(&mut entity)?;
                        let position = from_value(fields.swap_remove("Pos").ok_or_else(|| {
                            pico_nbt::Error::Message("Missing block entity Pos".into())
                        })?)?;
                        let identifier =
                            from_value(fields.swap_remove("Id").ok_or_else(|| {
                                pico_nbt::Error::Message("Missing block entity Id".into())
                            })?)?;
                        // Keep raw NBT types, including UUID int arrays and item counts.
                        let data = if is_v3 {
                            fields
                                .swap_remove("Data")
                                .unwrap_or_else(|| Value::Compound(Default::default()))
                        } else {
                            entity
                        };
                        if data.get_compound().is_none() {
                            return Err(pico_nbt::Error::Message(
                                "Expected block entity Data compound".into(),
                            ));
                        }
                        Ok(BlockEntity {
                            position,
                            identifier,
                            data,
                        })
                    })
                    .collect::<pico_nbt::Result<Vec<_>>>()?,
            ),
            Some(_) => {
                return Err(pico_nbt::Error::Message(
                    "Expected BlockEntities list".into(),
                ));
            }
        };
        let mut schematic = from_value::<Self>(value)?;
        match &mut schematic {
            Self::V3(wrapper) => wrapper.schematic.blocks.block_entities = block_entities,
            Self::V2(schematic) => schematic.block_entities = block_entities,
            Self::McEdit(_) => unreachable!("MCEdit schematics are never deserialized"),
        }
        Ok(schematic)
    }

    pub fn get_data_version(&self) -> Option<i32> {
        match self {
            Self::V3(wrapper) => Some(wrapper.schematic.data_version),
            Self::V2(schematic) => schematic.data_version,
            Self::McEdit(_) => None,
        }
    }

    pub fn get_version(&self) -> u8 {
        match self {
            SchematicFile::V3(_) => 3,
            SchematicFile::V2(_) => 2,
            SchematicFile::McEdit(_) => 1,
        }
    }

    pub fn get_dimensions(&self) -> Coordinates {
        match self {
            SchematicFile::V3(SchematicV3Wrapper { schematic }) => Coordinates::new(
                i32::from(schematic.width),
                i32::from(schematic.height),
                i32::from(schematic.length),
            ),
            SchematicFile::V2(schematic) => Coordinates::new(
                i32::from(schematic.width),
                i32::from(schematic.height),
                i32::from(schematic.length),
            ),
            SchematicFile::McEdit(schematic) => {
                let [width, height, length] = schematic.dimensions;
                Coordinates::new(width, height, length)
            }
        }
    }

    pub fn get_block_palette_max(&self) -> usize {
        match self {
            SchematicFile::V3(SchematicV3Wrapper { schematic }) => schematic.blocks.palette.len(),
            SchematicFile::V2(schematic) => usize::try_from(schematic.palette_max).unwrap_or(0),
            SchematicFile::McEdit(schematic) => schematic.palette.len(),
        }
    }

    pub fn get_palette(&self) -> &HashMap<String, i32> {
        match self {
            SchematicFile::V3(SchematicV3Wrapper { schematic }) => &schematic.blocks.palette,
            SchematicFile::V2(schematic) => &schematic.palette,
            SchematicFile::McEdit(schematic) => &schematic.palette,
        }
    }

    pub fn get_block_data(&self) -> &Vec<i32> {
        match self {
            SchematicFile::V3(SchematicV3Wrapper { schematic }) => &schematic.blocks.data,
            SchematicFile::V2(schematic) => &schematic.block_data,
            SchematicFile::McEdit(schematic) => &schematic.block_data,
        }
    }

    pub fn get_block_entities(&self) -> Option<&Vec<BlockEntity>> {
        match self {
            SchematicFile::V3(SchematicV3Wrapper { schematic }) => {
                schematic.blocks.block_entities.as_ref()
            }
            SchematicFile::V2(schematic) => schematic.block_entities.as_ref(),
            SchematicFile::McEdit(schematic) => Some(&schematic.block_entities),
        }
    }
}

#[cfg(test)]
mod mcedit_tests {
    use super::*;
    use pico_nbt::IndexMap;

    /// 4x1x1 MCEdit schematic: granite, oak stairs (meta 3), a sign and an id above 255.
    fn mcedit_nbt() -> Value {
        let mut sign = IndexMap::new();
        sign.insert("id".to_string(), Value::String("Sign".into()));
        sign.insert("x".to_string(), Value::Int(2));
        sign.insert("y".to_string(), Value::Int(0));
        sign.insert("z".to_string(), Value::Int(0));
        sign.insert("Text1".to_string(), Value::String("\"Hello\"".into()));

        let mut root = IndexMap::new();
        root.insert("Width".to_string(), Value::Short(4));
        root.insert("Height".to_string(), Value::Short(1));
        root.insert("Length".to_string(), Value::Short(1));
        root.insert("Materials".to_string(), Value::String("Alpha".into()));
        // 251 + (0 << 8): white concrete; 1 + (1 << 8) = 257: unknown id
        root.insert("Blocks".to_string(), Value::ByteArray(vec![1, 53, 63, 1]));
        root.insert("Data".to_string(), Value::ByteArray(vec![1, 3, 4, 0]));
        // Index 3 is odd: its extra bits are the high nibble of the second byte
        root.insert("AddBlocks".to_string(), Value::ByteArray(vec![0x00, 0x10]));
        root.insert(
            "TileEntities".to_string(),
            Value::List(vec![Value::Compound(sign)]),
        );
        root.insert("Entities".to_string(), Value::List(vec![]));
        Value::Compound(root)
    }

    fn state_at(schematic: &SchematicFile, index: usize) -> &str {
        let palette_index = schematic.get_block_data()[index];
        schematic
            .get_palette()
            .iter()
            .find(|(_, i)| **i == palette_index)
            .map(|(state, _)| state.as_str())
            .unwrap()
    }

    #[test]
    fn loads_mcedit_schematic() {
        let schematic = SchematicFile::from_nbt(mcedit_nbt()).unwrap();

        assert_eq!(schematic.get_version(), 1);
        let dimensions = schematic.get_dimensions();
        assert_eq!((dimensions.x(), dimensions.y(), dimensions.z()), (4, 1, 1));
        assert_eq!(state_at(&schematic, 0), "minecraft:granite");
        assert_eq!(
            state_at(&schematic, 1),
            "minecraft:oak_stairs[facing=north,half=bottom,shape=outer_right,waterlogged=false]"
        );
        assert_eq!(
            state_at(&schematic, 2),
            "minecraft:sign[rotation=4,waterlogged=false]"
        );
        // Id 257 does not exist
        assert_eq!(state_at(&schematic, 3), "minecraft:air");

        let block_entities = schematic.get_block_entities().unwrap();
        assert_eq!(block_entities.len(), 1);
        assert_eq!(block_entities[0].identifier(), "minecraft:sign");
        let position = block_entities[0].position().unwrap();
        assert_eq!((position.x(), position.y(), position.z()), (2, 0, 0));
    }

    #[test]
    fn every_legacy_state_is_known() {
        let internal_mapping = blocks_report::load_internal_mapping().unwrap();
        let lookup = blocks_report::BlockStateLookup::new(&internal_mapping);
        for (value, state) in blocks_report::LEGACY_BLOCK_STATES {
            assert!(
                lookup.parse_state_string(state).is_ok(),
                "{}:{} -> {state}",
                value >> 4,
                value & 0xF
            );
        }
    }
}
