use blocks_report::InternalId;

pub enum Palette {
    Single {
        internal_id: InternalId, // Must be remapped before sending
    },
    Paletted {
        bits_per_entry: u8,
        internal_palette: Vec<InternalId>, // Only the internal palette must be remapped before sending
        packed_data_modern: Vec<u64>,
        packed_data_legacy: Vec<u64>,
    },
    Direct {
        internal_data: Vec<InternalId>, // Data must be remapped and packet before sending
    },
}

impl Palette {
    pub fn single(internal_id: InternalId) -> Self {
        Self::Single { internal_id }
    }

    pub fn paletted(
        bits_per_entry: u8,
        internal_palette: Vec<InternalId>,
        packed_data_modern: Vec<u64>,
        packed_data_legacy: Vec<u64>,
    ) -> Self {
        Self::Paletted {
            bits_per_entry,
            internal_palette,
            packed_data_modern,
            packed_data_legacy,
        }
    }

    pub fn direct(internal_data: Vec<InternalId>) -> Self {
        Self::Direct { internal_data }
    }
}

impl Palette {
    pub const SECTION_VOLUME: usize = 4096;

    /// Returns the internal id of every block of the section, indexed by `(y * 16 + z) * 16 + x`.
    pub fn internal_ids(&self) -> Vec<InternalId> {
        match self {
            Self::Single { internal_id } => vec![*internal_id; Self::SECTION_VOLUME],
            Self::Paletted {
                bits_per_entry,
                internal_palette,
                packed_data_modern,
                ..
            } => {
                // The modern format never lets an entry cross a long boundary
                let bits_per_entry = usize::from(*bits_per_entry);
                let entries_per_long = 64 / bits_per_entry;
                let mask = (1u64 << bits_per_entry) - 1;
                (0..Self::SECTION_VOLUME)
                    .map(|index| {
                        let long = packed_data_modern[index / entries_per_long];
                        let shift = (index % entries_per_long) * bits_per_entry;
                        let palette_index = ((long >> shift) & mask) as usize;
                        internal_palette[palette_index]
                    })
                    .collect()
            }
            Self::Direct { internal_data } => internal_data.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack_direct::{pack_compact, pack_direct};

    #[test]
    fn internal_ids_unpacks_paletted_sections() {
        let palette_indices: Vec<u32> = (0..4096).map(|i| (i * 7 % 5) as u32).collect();
        let internal_palette = vec![10, 20, 30, 40, 50];
        let palette = Palette::paletted(
            5,
            internal_palette.clone(),
            pack_direct(palette_indices.iter().copied(), 5),
            pack_compact(palette_indices.iter().copied(), 5),
        );

        let expected: Vec<InternalId> = palette_indices
            .iter()
            .map(|&i| internal_palette[i as usize])
            .collect();
        assert_eq!(palette.internal_ids(), expected);
    }

    #[test]
    fn internal_ids_single() {
        assert_eq!(Palette::single(3).internal_ids(), vec![3; 4096]);
    }
}
