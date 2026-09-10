pub mod block;
pub mod chunk;
pub mod gltf_import;
pub mod daylight;
pub mod terrain;

pub const SECTION_SIZE: i32 = 16;
pub const SECTION_VOLUME: usize = (SECTION_SIZE as usize).pow(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    pub fn chunk(self) -> ChunkPos {
        ChunkPos {
            x: self.x.div_euclid(SECTION_SIZE),
            z: self.z.div_euclid(SECTION_SIZE),
        }
    }

    pub fn section(self) -> SectionPos {
        SectionPos {
            x: self.x.div_euclid(SECTION_SIZE),
            y: self.y.div_euclid(SECTION_SIZE),
            z: self.z.div_euclid(SECTION_SIZE),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    pub const fn block_origin(self) -> BlockPos {
        BlockPos {
            x: self.x * SECTION_SIZE,
            y: 0,
            z: self.z * SECTION_SIZE,
        }
    }

    pub const fn to_section(self, section_y: i32) -> SectionPos {
        SectionPos {
            x: self.x,
            y: section_y,
            z: self.z,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SectionPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl SectionPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    pub const fn to_chunk(self) -> ChunkPos {
        ChunkPos {
            x: self.x,
            z: self.z,
        }
    }

    pub const fn block_origin(self) -> BlockPos {
        BlockPos {
            x: self.x * SECTION_SIZE,
            y: self.y * SECTION_SIZE,
            z: self.z * SECTION_SIZE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldHeight {
    blocks: u32,
}

impl WorldHeight {
    pub const fn new(blocks: u32) -> Option<Self> {
        if blocks > 0 && blocks % SECTION_SIZE as u32 == 0 {
            Some(Self { blocks })
        } else {
            None
        }
    }

    pub const fn blocks(self) -> u32 {
        self.blocks
    }

    pub const fn sections(self) -> usize {
        (self.blocks / SECTION_SIZE as u32) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_block_coords_map_to_negative_chunks() {
        assert_eq!(BlockPos::new(-1, 5, -16).chunk(), ChunkPos::new(-1, -1));
        assert_eq!(BlockPos::new(-16, 5, -1).chunk(), ChunkPos::new(-1, -1));
        assert_eq!(BlockPos::new(15, 5, 15).chunk(), ChunkPos::new(0, 0));
        assert_eq!(BlockPos::new(16, 5, 16).chunk(), ChunkPos::new(1, 1));
    }

    #[test]
    fn section_positions_floor_negative_coordinates() {
        assert_eq!(BlockPos::new(-1, -17, -1).section(), SectionPos::new(-1, -2, -1));
        assert_eq!(BlockPos::new(0, 16, 0).section(), SectionPos::new(0, 1, 0));
    }

    #[test]
    fn chunk_origin_is_block_aligned() {
        assert_eq!(ChunkPos::new(-2, 3).block_origin(), BlockPos::new(-32, 0, 48));
        assert_eq!(
            SectionPos::new(-2, 3, 1).block_origin(),
            BlockPos::new(-32, 48, 16)
        );
    }

    #[test]
    fn world_height_must_be_positive_multiple_of_section() {
        assert!(WorldHeight::new(256).is_some());
        assert!(WorldHeight::new(0).is_none());
        assert!(WorldHeight::new(100).is_none());
        assert_eq!(WorldHeight::new(384).unwrap().sections(), 24);
    }
}
