use crossbeam_channel::{Receiver, Sender};
use lympha_mesh::{mesh_section, PaddedBlocks, PADDED_SIZE};
use lympha_protocol::ClientMessage;
use lympha_render::camera::Camera;
use lympha_world::block::{BlockId, BlockRegistry};
use lympha_world::chunk::{Chunk, World};
use lympha_world::{BlockPos, ChunkPos, SectionPos, WorldHeight, SECTION_SIZE};
use std::collections::HashSet;
use std::sync::Arc;

pub struct Neighborhood {
    pub columns: Vec<(ChunkPos, Arc<Chunk>)>,
}

impl Neighborhood {
    pub fn build_padded(&self, pos: SectionPos) -> PaddedBlocks {
        let origin = pos.block_origin();
        let mut padded: PaddedBlocks = Box::new([0u16; PADDED_SIZE]);
        for y in -1..=16i32 {
            for z in -1..=16i32 {
                for x in -1..=16i32 {
                    let world_pos = BlockPos::new(origin.x + x, origin.y + y, origin.z + z);
                    padded[lympha_mesh::padded_index(x, y, z)] =
                        self.block_at(world_pos, world_pos.chunk());
                }
            }
        }
        padded
    }

    fn block_at(&self, pos: BlockPos, chunk: ChunkPos) -> u16 {
        self.columns
            .iter()
            .find(|(column_pos, _)| *column_pos == chunk)
            .map(|(_, chunk)| chunk.get_block(pos))
            .unwrap_or(0)
    }
}

pub struct RenderWorld {
    world: World,
    registry: Arc<BlockRegistry>,
    height: WorldHeight,
    dirty: HashSet<SectionPos>,
    meshing: HashSet<SectionPos>,
    pending_chunks: HashSet<ChunkPos>,
    results_tx: Sender<(SectionPos, lympha_mesh::SectionMesh)>,
    results_rx: Receiver<(SectionPos, lympha_mesh::SectionMesh)>,
}

impl RenderWorld {
    pub fn new(height: WorldHeight, registry: Arc<BlockRegistry>) -> Self {
        let (results_tx, results_rx) = crossbeam_channel::unbounded();
        Self {
            world: World::new(height),
            registry,
            height,
            dirty: HashSet::new(),
            meshing: HashSet::new(),
            pending_chunks: HashSet::new(),
            results_tx,
            results_rx,
        }
    }

    pub fn column_count(&self) -> usize {
        self.world.column_count()
    }

    pub fn pending_count(&self) -> usize {
        self.pending_chunks.len()
    }

    pub fn dirty_count(&self) -> usize {
        self.dirty.len()
    }

    pub fn block_at(&self, pos: BlockPos) -> u16 {
        self.world.get_block(pos)
    }

    pub fn is_solid(&self, pos: BlockPos) -> bool {
        self.registry.def(BlockId(self.world.get_block(pos))).solid
    }

    pub fn set_block(&mut self, pos: BlockPos, block: u16) {
        self.world.set_block(pos, block);
        let section = pos.section();
        let sections = self.height.sections() as i32;
        let insert = |dirty: &mut HashSet<SectionPos>, sp: SectionPos| {
            if sp.y >= 0 && sp.y < sections {
                dirty.insert(sp);
            }
        };
        insert(&mut self.dirty, section);
        let lx = pos.x.rem_euclid(SECTION_SIZE);
        let ly = pos.y.rem_euclid(SECTION_SIZE);
        let lz = pos.z.rem_euclid(SECTION_SIZE);
        let (sx, sy, sz) = (section.x, section.y, section.z);
        if lx == 0 {
            insert(&mut self.dirty, SectionPos::new(sx - 1, sy, sz));
        }
        if lx == SECTION_SIZE - 1 {
            insert(&mut self.dirty, SectionPos::new(sx + 1, sy, sz));
        }
        if ly == 0 {
            insert(&mut self.dirty, SectionPos::new(sx, sy - 1, sz));
        }
        if ly == SECTION_SIZE - 1 {
            insert(&mut self.dirty, SectionPos::new(sx, sy + 1, sz));
        }
        if lz == 0 {
            insert(&mut self.dirty, SectionPos::new(sx, sy, sz - 1));
        }
        if lz == SECTION_SIZE - 1 {
            insert(&mut self.dirty, SectionPos::new(sx, sy, sz + 1));
        }
    }

    pub fn set_column(&mut self, pos: ChunkPos, blocks: Vec<u16>) {
        self.pending_chunks.remove(&pos);
        let Some(chunk) = Chunk::from_flat(self.height.sections(), &blocks) else {
            tracing::warn!(?pos, len = blocks.len(), "rejected chunk with wrong size");
            return;
        };
        let mut dirty: Vec<SectionPos> = Vec::new();
        for (section_y, section) in chunk.sections.iter().enumerate() {
            if !section.is_empty() {
                dirty.push(pos.to_section(section_y as i32));
            }
        }
        for neighbor in horizontal_neighbors(pos) {
            if let Some(neighbor_chunk) = self.world.column(neighbor) {
                for (section_y, section) in neighbor_chunk.sections.iter().enumerate() {
                    if !section.is_empty() {
                        dirty.push(neighbor.to_section(section_y as i32));
                    }
                }
            }
        }
        self.world.insert_column(pos, chunk);
        for section in dirty {
            self.dirty.insert(section);
        }
    }

    pub fn unload_column(&mut self, pos: ChunkPos) {
        self.world.remove_column(pos);
        self.pending_chunks.remove(&pos);
    }

    pub fn request_missing_chunks(
        &mut self,
        camera: &Camera,
        radius: i32,
        budget: usize,
        to_server: &Sender<ClientMessage>,
    ) {
        let center = camera.chunk();
        let mut missing: Vec<(i64, ChunkPos)> = Vec::new();
        for dz in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dz * dz > radius * radius {
                    continue;
                }
                let pos = ChunkPos::new(center.x + dx, center.z + dz);
                if self.world.contains_column(pos) || self.pending_chunks.contains(&pos) {
                    continue;
                }
                missing.push(((dx * dx + dz * dz) as i64, pos));
            }
        }
        missing.sort_unstable_by_key(|entry| entry.0);
        for (_, pos) in missing.into_iter().take(budget) {
            if to_server
                .send(ClientMessage::RequestChunk { pos })
                .is_err()
            {
                return;
            }
            self.pending_chunks.insert(pos);
        }
    }

    pub fn unload_distant(&mut self, camera: &Camera, radius: i32) -> Vec<ChunkPos> {
        let center = camera.chunk();
        let limit = (radius + 2) * (radius + 2);
        let distant: Vec<ChunkPos> = self
            .world
            .columns()
            .map(|(pos, _)| pos)
            .filter(|pos| {
                let dx = pos.x - center.x;
                let dz = pos.z - center.z;
                dx * dx + dz * dz > limit
            })
            .collect();
        for pos in &distant {
            self.unload_column(*pos);
        }
        distant
    }

    pub fn schedule_meshes(&mut self, camera_position: glam::Vec3, max_jobs: usize) {
        if self.dirty.is_empty() {
            return;
        }
        let mut sections: Vec<SectionPos> = self.dirty.drain().collect();
        sections.sort_unstable_by_key(|pos| {
            let origin = pos.block_origin();
            let dx = origin.x as f32 + 8.0 - camera_position.x;
            let dy = origin.y as f32 + 8.0 - camera_position.y;
            let dz = origin.z as f32 + 8.0 - camera_position.z;
            (dx * dx + dy * dy + dz * dz) as i64
        });
        let mut deferred = Vec::new();
        let mut scheduled = 0usize;
        for pos in sections.into_iter() {
            if scheduled >= max_jobs {
                deferred.push(pos);
                continue;
            }
            if self.meshing.contains(&pos) {
                deferred.push(pos);
                continue;
            }
            let Some(neighborhood) = self.snapshot_neighborhood(pos) else {
                continue;
            };
            self.meshing.insert(pos);
            scheduled += 1;
            let registry = self.registry.clone();
            let results_tx = self.results_tx.clone();
            rayon::spawn(move || {
                let padded = neighborhood.build_padded(pos);
                let mesh = mesh_section(pos.block_origin(), &padded, &registry);
                let _ = results_tx.send((pos, mesh));
            });
        }
        for pos in deferred {
            self.dirty.insert(pos);
        }
    }

    fn snapshot_neighborhood(&self, pos: SectionPos) -> Option<Neighborhood> {
        let center = pos.to_chunk();
        let mut columns = Vec::with_capacity(9);
        for dz in -1..=1i32 {
            for dx in -1..=1i32 {
                if let Some(chunk) = self.world.column(ChunkPos::new(center.x + dx, center.z + dz))
                {
                    columns.push((ChunkPos::new(center.x + dx, center.z + dz), chunk));
                }
            }
        }
        if columns.is_empty() {
            return None;
        }
        Some(Neighborhood { columns })
    }

    pub fn drain_mesh_results(&mut self) -> Vec<(SectionPos, lympha_mesh::SectionMesh)> {
        let mut results = Vec::new();
        while let Ok((pos, mesh)) = self.results_rx.try_recv() {
            self.meshing.remove(&pos);
            results.push((pos, mesh));
        }
        results
    }

}

fn horizontal_neighbors(pos: ChunkPos) -> [ChunkPos; 4] {
    [
        ChunkPos::new(pos.x + 1, pos.z),
        ChunkPos::new(pos.x - 1, pos.z),
        ChunkPos::new(pos.x, pos.z + 1),
        ChunkPos::new(pos.x, pos.z - 1),
    ]
}

impl lympha_phys::SolidAt for RenderWorld {
    fn solid_at(&self, pos: BlockPos) -> bool {
        self.is_solid(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render_world() -> RenderWorld {
        RenderWorld::new(
            WorldHeight::new(256).unwrap(),
            Arc::new(BlockRegistry::builtin()),
        )
    }

    fn sample_column() -> Vec<u16> {
        let registry = BlockRegistry::builtin();
        let blocks = TerrainBlocksLite {
            stone: registry.by_name("stone").unwrap().0,
        };
        let mut column = vec![0u16; 16 * 4096];
        for y in 0..4 {
            for z in 0..16usize {
                for x in 0..16usize {
                    column[y * 4096 + z * 256 + x] = blocks.stone;
                }
            }
        }
        column
    }

    struct TerrainBlocksLite {
        stone: u16,
    }

    #[test]
    fn chunk_ingestion_marks_sections_dirty() {
        let mut world = render_world();
        world.set_column(ChunkPos::new(0, 0), sample_column());
        assert_eq!(world.column_count(), 1);
        assert!(world.dirty.contains(&ChunkPos::new(0, 0).to_section(0)));
        assert!(world.dirty.contains(&ChunkPos::new(0, 0).to_section(3)));
        assert!(!world.dirty.contains(&ChunkPos::new(0, 0).to_section(4)));
    }

    #[test]
    fn wrong_sized_column_is_rejected() {
        let mut world = render_world();
        world.set_column(ChunkPos::new(0, 0), vec![0u16; 123]);
        assert_eq!(world.column_count(), 0);
    }

    #[test]
    fn mesh_pipeline_produces_results() {
        let mut world = render_world();
        world.set_column(ChunkPos::new(0, 0), sample_column());
        world.schedule_meshes(glam::Vec3::new(8.0, 40.0, 8.0), 16);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut results = Vec::new();
        while std::time::Instant::now() < deadline {
            results = world.drain_mesh_results();
            if !results.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!results.is_empty());
        for (pos, mesh) in &results {
            assert_eq!(pos.to_chunk(), ChunkPos::new(0, 0));
            assert!(!mesh.is_empty());
        }
    }
}
