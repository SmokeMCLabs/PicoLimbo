use crate::play::data::chunk_context::WorldContext;
use blocks_report::{BlocksReportId, get_block_id};
use minecraft_protocol::prelude::*;
use pico_structures::prelude::Palette;

const SECTION_COUNT: i32 = 16;
const SECTION_VOLUME: usize = Palette::SECTION_VOLUME;
const NIBBLE_ARRAY_SIZE: usize = SECTION_VOLUME / 2;
const BIOME_ARRAY_SIZE: usize = 256;

/// Chunk Data packet for 1.8 (protocol 47).
///
/// Unlike later versions, 1.8 has no palette: each block is sent as a little-endian `u16`
/// holding `id << 4 | meta`. The data contains, in order, the blocks of every sent section,
/// then the block light of every sent section, then the sky light of every sent section
/// (only in dimensions with sky light), then the biomes of the column.
pub struct LegacyChunkDataPacket {
    chunk_x: i32,
    chunk_z: i32,
    /// Sending a full chunk with an empty bit mask unloads it, so at least one section is sent.
    primary_bit_mask: u16,
    data: Vec<u8>,
}

impl LegacyChunkDataPacket {
    pub fn from_world(
        chunk_x: i32,
        chunk_z: i32,
        context: &WorldContext,
        biome_id: u8,
        has_sky_light: bool,
    ) -> Self {
        let sections = (0..SECTION_COUNT).map(|section_y| {
            let coordinates = Coordinates::new(chunk_x, section_y, chunk_z);
            context
                .world
                .get_section(&coordinates)
                .map(|palette| to_legacy_ids(palette, &context.report_id_mapping))
        });
        Self::from_sections(chunk_x, chunk_z, sections, biome_id, has_sky_light)
    }

    /// Builds the packet from the legacy ids (`id << 4 | meta`) of each section, from the bottom up.
    fn from_sections(
        chunk_x: i32,
        chunk_z: i32,
        sections: impl Iterator<Item = Option<Vec<BlocksReportId>>>,
        biome_id: u8,
        has_sky_light: bool,
    ) -> Self {
        let mut primary_bit_mask = 0u16;
        let mut blocks = Vec::new();

        for (section_y, legacy_ids) in sections.enumerate().take(SECTION_COUNT as usize) {
            let Some(legacy_ids) = legacy_ids else {
                continue;
            };
            if legacy_ids.iter().all(|&id| id == 0) {
                continue;
            }

            primary_bit_mask |= 1 << section_y;
            blocks.extend(legacy_ids.iter().flat_map(|id| id.to_le_bytes()));
        }

        if primary_bit_mask == 0 {
            // Send a single empty section so that the client considers the chunk loaded
            primary_bit_mask = 1;
            blocks.resize(SECTION_VOLUME * 2, 0);
        }

        let section_count = primary_bit_mask.count_ones() as usize;
        let mut data = blocks;
        // Block light
        data.resize(data.len() + section_count * NIBBLE_ARRAY_SIZE, 0x00);
        if has_sky_light {
            data.resize(data.len() + section_count * NIBBLE_ARRAY_SIZE, 0xFF);
        }
        data.resize(data.len() + BIOME_ARRAY_SIZE, biome_id);

        Self {
            chunk_x,
            chunk_z,
            primary_bit_mask,
            data,
        }
    }
}

fn to_legacy_ids(palette: &Palette, report_id_mapping: &[BlocksReportId]) -> Vec<BlocksReportId> {
    const LEGACY_AIR: BlocksReportId = 0;
    palette
        .internal_ids()
        .into_iter()
        .map(|internal_id| get_block_id(report_id_mapping, internal_id).unwrap_or(LEGACY_AIR))
        .collect()
}

impl EncodePacket for LegacyChunkDataPacket {
    fn encode(
        &self,
        writer: &mut BinaryWriter,
        protocol_version: ProtocolVersion,
    ) -> Result<(), BinaryWriterError> {
        self.chunk_x.encode(writer, protocol_version)?;
        self.chunk_z.encode(writer, protocol_version)?;
        // Ground-up continuous
        true.encode(writer, protocol_version)?;
        self.primary_bit_mask.encode(writer, protocol_version)?;
        VarInt::new(self.data.len() as i32).encode(writer, protocol_version)?;
        writer.write_bytes(&self.data)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER_SIZE: usize = 4 + 4 + 1 + 2;

    fn encode(packet: &LegacyChunkDataPacket) -> Vec<u8> {
        let mut writer = BinaryWriter::default();
        packet.encode(&mut writer, ProtocolVersion::V1_8).unwrap();
        writer.into_inner()
    }

    fn data_of(bytes: &[u8]) -> &[u8] {
        let mut reader = BinaryReader::new(&bytes[HEADER_SIZE..]);
        let length = VarInt::decode(&mut reader, ProtocolVersion::V1_8)
            .unwrap()
            .inner() as usize;
        let data = &bytes[bytes.len() - length..];
        assert_eq!(data.len(), length);
        data
    }

    #[test]
    fn empty_chunk_sends_one_air_section() {
        let packet = LegacyChunkDataPacket::from_sections(3, -2, std::iter::empty(), 1, true);
        let bytes = encode(&packet);

        assert_eq!(
            &bytes[..HEADER_SIZE],
            &[0, 0, 0, 3, 0xFF, 0xFF, 0xFF, 0xFE, 1, 0, 1]
        );
        let data = data_of(&bytes);
        assert_eq!(
            data.len(),
            SECTION_VOLUME * 2 + NIBBLE_ARRAY_SIZE * 2 + BIOME_ARRAY_SIZE
        );
        assert!(data[..SECTION_VOLUME * 2].iter().all(|&b| b == 0));
        assert!(
            data[data.len() - BIOME_ARRAY_SIZE..]
                .iter()
                .all(|&b| b == 1)
        );
    }

    #[test]
    fn non_empty_sections_are_little_endian_and_masked() {
        let stone = 1 << 4;
        let granite = (1 << 4) | 1;
        let mut section = vec![0; SECTION_VOLUME];
        section[0] = stone;
        section[1] = granite;
        let sections = vec![Some(vec![0; SECTION_VOLUME]), None, Some(section)];

        let packet = LegacyChunkDataPacket::from_sections(0, 0, sections.into_iter(), 1, false);
        let bytes = encode(&packet);

        // Only the third section (y = 2) is sent
        assert_eq!(&bytes[9..HEADER_SIZE], &[0, 0b100]);
        let data = data_of(&bytes);
        assert_eq!(
            data.len(),
            SECTION_VOLUME * 2 + NIBBLE_ARRAY_SIZE + BIOME_ARRAY_SIZE
        );
        assert_eq!(&data[..4], &[0x10, 0x00, 0x11, 0x00]);
    }
}
