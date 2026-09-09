use crate::block::BlockId;
use crate::{BlockPos, ChunkPos, SECTION_SIZE, SECTION_VOLUME, WorldHeight};
use std::collections::HashMap;

/// A stored block cell: `id << 4 | state`, 12 bits of id and 4 of state.
///
/// The state carries whatever a block kind needs per instance - the water
/// level is what put it there (plan A4/B1). Plain `set_block` writes state 0,
/// which is why every pre-existing block keeps working unchanged.
#[inline]
pub fn pack_cell(id: u16, state: u8) -> u16 {
    debug_assert!(state < 16, "state {state} does not fit in 4 bits");
    (id << 4) | u16::from(state & 0xf)
}

/// The block id of a stored cell.
#[inline]
pub fn cell_id(cell: u16) -> u16 {
    cell >> 4
}

/// The per-instance state of a stored cell.
#[inline]
pub fn cell_state(cell: u16) -> u8 {
    (cell & 0xf) as u8
}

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
    pub fn set(&mut self, x: usize, y: usize, z: usize, cell: u16) {
        let index = (y << 8) | (z << 4) | x;
        let old = self.blocks[index];
        if old == 0 && cell != 0 {
            self.non_air += 1;
        } else if old != 0 && cell == 0 {
            self.non_air -= 1;
        }
        self.blocks[index] = cell;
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
                let cell = section.blocks[(ly << 8) | (lz << 4) | lx];
                if cell != 0 && is_opaque(BlockId(cell_id(cell))) {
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

    /// The block id at `pos`; `0` is air. Per-instance state is not included.
    pub fn get_block(&self, pos: BlockPos) -> u16 {
        cell_id(self.get_cell(pos))
    }

    /// The per-instance state at `pos`.
    pub fn get_state(&self, pos: BlockPos) -> u8 {
        cell_state(self.get_cell(pos))
    }

    /// The stored cell at `pos`: packed id and state.
    pub fn get_cell(&self, pos: BlockPos) -> u16 {
        if pos.y < 0 || pos.y as usize >= self.sections.len() * SECTION_SIZE as usize {
            return 0;
        }
        let local_x = pos.x.rem_euclid(SECTION_SIZE) as usize;
        let local_z = pos.z.rem_euclid(SECTION_SIZE) as usize;
        let section_y = (pos.y / SECTION_SIZE) as usize;
        self.sections[section_y].get(local_x, pos.y as usize & 15, local_z)
    }

    /// Place `block` with default state, replacing whatever was there.
    pub fn set_block(&mut self, pos: BlockPos, block: u16) {
        self.set_block_state(pos, block, 0);
    }

    /// Place `block` with an explicit per-instance state.
    pub fn set_block_state(&mut self, pos: BlockPos, block: u16, state: u8) {
        if pos.y < 0 || pos.y as usize >= self.sections.len() * SECTION_SIZE as usize {
            return;
        }
        let local_x = pos.x.rem_euclid(SECTION_SIZE) as usize;
        let local_z = pos.z.rem_euclid(SECTION_SIZE) as usize;
        let section_y = (pos.y / SECTION_SIZE) as usize;
        self.sections[section_y].set(
            local_x,
            pos.y as usize & 15,
            local_z,
            pack_cell(block, state),
        );
    }

    /// Every stored cell, packed, section by section. This is the save and
    /// network format.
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
        for (index, &cell) in data.iter().enumerate() {
            if cell != 0 {
                chunk.sections[index / SECTION_VOLUME].blocks[index % SECTION_VOLUME] = cell;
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

    pub fn get_state(&self, pos: BlockPos) -> u8 {
        if pos.y < 0 || pos.y >= self.height().blocks() as i32 {
            return 0;
        }
        match self.chunks.get(&pos.chunk()) {
            Some(chunk) => chunk.get_state(pos),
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

    pub fn set_block_state(&mut self, pos: BlockPos, block: u16, state: u8) {
        if pos.y < 0 || pos.y >= self.height().blocks() as i32 {
            return;
        }
        let pos_chunk = pos.chunk();
        if let Some(chunk) = self.chunks.get_mut(&pos_chunk) {
            if let Some(unique) = std::sync::Arc::get_mut(chunk) {
                unique.set_block_state(pos, block, state);
            } else {
                let mut clone = (**chunk).clone();
                clone.set_block_state(pos, block, state);
                *chunk = std::sync::Arc::new(clone);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_packing_roundtrips_id_and_state() {
        let cell = pack_cell(7, 5);
        assert_eq!(cell_id(cell), 7);
        assert_eq!(cell_state(cell), 5);
        assert_eq!(cell_id(pack_cell(44, 15)), 44);
        assert_eq!(cell_state(pack_cell(44, 15)), 15);
        assert_eq!(pack_cell(0, 0), 0, "air stays the zero cell");
    }

    #[test]
    fn section_set_tracks_emptiness() {
        let mut section = Section::filled_air();
        assert!(section.is_empty());
        section.set(0, 0, 0, 5);
        assert!(!section.is_empty());
        section.set(0, 0, 0, 0);
        assert!(section.is_empty());
        // A stateful block is as non-air as any other.
        section.set(1, 2, 3, pack_cell(7, 3));
        assert!(!section.is_empty());
    }

    #[test]
    fn states_survive_a_roundtrip_through_the_block_api() {
        let mut chunk = Chunk::filled_air(2);
        chunk.set_block_state(BlockPos::new(1, 20, 2), 7, 5);
        chunk.set_block(BlockPos::new(3, 21, 4), 9);
        assert_eq!(chunk.get_block(BlockPos::new(1, 20, 2)), 7);
        assert_eq!(chunk.get_state(BlockPos::new(1, 20, 2)), 5);
        assert_eq!(chunk.get_block(BlockPos::new(3, 21, 4)), 9);
        assert_eq!(chunk.get_state(BlockPos::new(3, 21, 4)), 0);

        // The flat format is the save/network format: states ride along.
        let flat = chunk.blocks_flat();
        let restored = Chunk::from_flat(2, &flat).unwrap();
        assert_eq!(restored.get_block(BlockPos::new(1, 20, 2)), 7);
        assert_eq!(restored.get_state(BlockPos::new(1, 20, 2)), 5);
    }

    #[test]
    fn plain_set_resets_the_state() {
        let mut chunk = Chunk::filled_air(1);
        chunk.set_block_state(BlockPos::new(0, 5, 0), 7, 6);
        chunk.set_block(BlockPos::new(0, 5, 0), 7);
        assert_eq!(chunk.get_state(BlockPos::new(0, 5, 0)), 0);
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
        // A stateful cell still resolves to its block id.
        chunk.set_block_state(BlockPos::new(4, 50, 5), 7, 2);
        assert_eq!(chunk.top_opaque_y(4, 5, |id| id.0 == 7), 50);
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
