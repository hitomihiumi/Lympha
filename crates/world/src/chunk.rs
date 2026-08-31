use crate::block::BlockId;
use crate::{BlockPos, ChunkPos, SECTION_SIZE, SECTION_VOLUME, WorldHeight};
use std::collections::HashMap;

#[derive(Clone)]
pub struct Section {
    blocks: Box<[u16; SECTION_VOLUME]>,
    non_air: u32,
}

impl Section {
    pub fn filled_air() -> Self {
        Self {
            blocks: Box::new([0u16; SECTION_VOLUME]),
            non_air: 0,
        }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize, z: usize) -> u16 {
        self.blocks[(y << 8) | (z << 4) | x]
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, z: usize, block: u16) {
        let index = (y << 8) | (z << 4) | x;
        let old = self.blocks[index];
        if old == 0 && block != 0 {
            self.non_air += 1;
        } else if old != 0 && block == 0 {
            self.non_air -= 1;
        }
        self.blocks[index] = block;
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.non_air == 0
    }

    pub fn blocks(&self) -> &[u16; SECTION_VOLUME] {
        &self.blocks
    }
}

#[derive(Clone)]
pub struct Chunk {
    pub sections: Vec<Section>,
}

impl Chunk {
    /// Top-most opaque block Y in column (lx, lz), or -1 when the column is empty.
    pub fn top_opaque_y(&self, lx: usize, lz: usize, is_opaque: impl Fn(BlockId) -> bool) -> i32 {
        for sy in (0..self.sections.len()).rev() {
            let section = &self.sections[sy];
            if section.is_empty() {
                continue;
            }
            for ly in (0..SECTION_SIZE as usize).rev() {
                let block = section.blocks[(ly << 8) | (lz << 4) | lx];
                if block != 0 && is_opaque(BlockId(block)) {
                    return (sy * SECTION_SIZE as usize + ly) as i32;
                }
            }
        }
        -1
    }

    pub fn filled_air(section_count: usize) -> Self {
        Self {
            sections: (0..section_count).map(|_| Section::filled_air()).collect(),
        }
    }

    pub fn get_block(&self, pos: BlockPos) -> u16 {
        if pos.y < 0 || pos.y as usize >= self.sections.len() * SECTION_SIZE as usize {
            return 0;
        }
        let local_x = pos.x.rem_euclid(SECTION_SIZE) as usize;
        let local_z = pos.z.rem_euclid(SECTION_SIZE) as usize;
        let section_y = (pos.y / SECTION_SIZE) as usize;
        self.sections[section_y].get(local_x, pos.y as usize & 15, local_z)
    }

    pub fn set_block(&mut self, pos: BlockPos, block: u16) {
        if pos.y < 0 || pos.y as usize >= self.sections.len() * SECTION_SIZE as usize {
            return;
        }
        let local_x = pos.x.rem_euclid(SECTION_SIZE) as usize;
        let local_z = pos.z.rem_euclid(SECTION_SIZE) as usize;
        let section_y = (pos.y / SECTION_SIZE) as usize;
        self.sections[section_y].set(local_x, pos.y as usize & 15, local_z, block);
    }

    pub fn blocks_flat(&self) -> Vec<u16> {
        let mut flat = Vec::with_capacity(self.sections.len() * SECTION_VOLUME);
        for section in &self.sections {
            flat.extend_from_slice(section.blocks());
        }
        flat
    }

    pub fn from_flat(section_count: usize, data: &[u16]) -> Option<Self> {
        if data.len() != section_count * SECTION_VOLUME {
            return None;
        }
        let mut chunk = Self::filled_air(section_count);
        for (index, &block) in data.iter().enumerate() {
            if block != 0 {
                chunk.sections[index / SECTION_VOLUME].blocks[index % SECTION_VOLUME] = block;
                chunk.sections[index / SECTION_VOLUME].non_air += 1;
            }
        }
        Some(chunk)
    }
}

#[derive(Clone, Default)]
pub struct World {
    height: Option<WorldHeight>,
    chunks: HashMap<ChunkPos, std::sync::Arc<Chunk>>,
}

impl World {
    pub fn new(height: WorldHeight) -> Self {
        Self {
            height: Some(height),
            chunks: HashMap::new(),
        }
    }

    pub fn height(&self) -> WorldHeight {
        self.height.unwrap_or(WorldHeight::new(256).unwrap())
    }

    pub fn column(&self, pos: ChunkPos) -> Option<std::sync::Arc<Chunk>> {
        self.chunks.get(&pos).cloned()
    }

    pub fn insert_column(&mut self, pos: ChunkPos, chunk: Chunk) {
        self.chunks.insert(pos, std::sync::Arc::new(chunk));
    }

    pub fn remove_column(&mut self, pos: ChunkPos) {
        self.chunks.remove(&pos);
    }

    pub fn contains_column(&self, pos: ChunkPos) -> bool {
        self.chunks.contains_key(&pos)
    }

    pub fn columns(&self) -> impl Iterator<Item = (ChunkPos, std::sync::Arc<Chunk>)> {
        self.chunks
            .iter()
            .map(|(pos, chunk)| (*pos, std::sync::Arc::clone(chunk)))
    }

    pub fn column_count(&self) -> usize {
        self.chunks.len()
    }

    pub fn get_block(&self, pos: BlockPos) -> u16 {
        if pos.y < 0 || pos.y >= self.height().blocks() as i32 {
            return 0;
        }
        match self.chunks.get(&pos.chunk()) {
            Some(chunk) => chunk.get_block(pos),
            None => 0,
        }
    }

    pub fn set_block(&mut self, pos: BlockPos, block: u16) {
        if pos.y < 0 || pos.y >= self.height().blocks() as i32 {
            return;
        }
        let pos_chunk = pos.chunk();
        if let Some(chunk) = self.chunks.get_mut(&pos_chunk) {
            if let Some(unique) = std::sync::Arc::get_mut(chunk) {
                unique.set_block(pos, block);
            } else {
                let mut clone = (**chunk).clone();
                clone.set_block(pos, block);
                *chunk = std::sync::Arc::new(clone);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_set_tracks_emptiness() {
        let mut section = Section::filled_air();
        assert!(section.is_empty());
        section.set(0, 0, 0, 5);
        assert!(!section.is_empty());
        section.set(0, 0, 0, 0);
        assert!(section.is_empty());
    }

    #[test]
    fn chunk_flat_roundtrip() {
        let height = WorldHeight::new(64).unwrap();
        let mut chunk = Chunk::filled_air(height.sections());
        chunk.set_block(BlockPos::new(3, 40, 5), 7);
        chunk.set_block(BlockPos::new(0, 63, 0), 1);
        let flat = chunk.blocks_flat();
        assert_eq!(flat.len(), 4 * SECTION_VOLUME);
        let restored = Chunk::from_flat(4, &flat).unwrap();
        assert_eq!(restored.get_block(BlockPos::new(3, 40, 5)), 7);
        assert_eq!(restored.get_block(BlockPos::new(0, 63, 0)), 1);
        assert_eq!(restored.get_block(BlockPos::new(1, 1, 1)), 0);
        assert!(!restored.sections[2].is_empty());
    }

    #[test]
    fn top_opaque_y_finds_the_highest_block_across_sections() {
        let mut chunk = Chunk::filled_air(4);
        assert_eq!(chunk.top_opaque_y(3, 5, |_| true), -1);
        chunk.set_block(BlockPos::new(3, 10, 5), 1);
        chunk.set_block(BlockPos::new(3, 47, 5), 1);
        assert_eq!(chunk.top_opaque_y(3, 5, |_| true), 47);
        // Transparent blocks do not cast a skylight shadow.
        assert_eq!(chunk.top_opaque_y(3, 5, |id| id.0 != 1), -1);
        assert_eq!(chunk.top_opaque_y(0, 0, |_| true), -1);
    }

    #[test]
    fn reads_at_the_world_ceiling_are_clamped_not_panics() {
        let chunk = Chunk::filled_air(4);
        assert_eq!(chunk.get_block(BlockPos::new(0, 64, 0)), 0);
        assert_eq!(chunk.get_block(BlockPos::new(0, 4095, 0)), 0);
    }

    #[test]
    fn world_get_block_crosses_columns() {
        let mut world = World::new(WorldHeight::new(64).unwrap());
        let mut chunk = Chunk::filled_air(4);
        chunk.set_block(BlockPos::new(15, 10, 15), 9);
        world.insert_column(ChunkPos::new(0, 0), chunk);
        assert_eq!(world.get_block(BlockPos::new(15, 10, 15)), 9);
        assert_eq!(world.get_block(BlockPos::new(0, 10, 0)), 0);
        assert_eq!(world.get_block(BlockPos::new(15, 64, 15)), 0);
        assert_eq!(world.get_block(BlockPos::new(15, -1, 15)), 0);
    }
}
