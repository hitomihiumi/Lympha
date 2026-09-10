use crossbeam_channel::{Receiver, Sender};
use glam::Vec3;
use lympha_mesh::{
    ATLAS_TILES, BLOCK_LIGHT_RADIUS, BLOCK_LIGHT_VOLUME, BlockLightField, MAX_LIGHT, PADDED_AREA,
    PADDED_SIZE, PaddedBlocks, SectionLight, BlockVertex, block_light_index, column_index,
    mesh_section,
};
use lympha_protocol::ClientMessage;
use lympha_render::camera::Camera;
use lympha_world::block::{
    BlockId, BlockRegistry, Face, TileId, TILE_BASALT, TILE_COBBLESTONE,
    TILE_GRASS_TOP, TILE_LEAVES,
};
use lympha_world::chunk::{Chunk, World};
use lympha_world::{BlockPos, ChunkPos, SECTION_SIZE, SectionPos, WorldHeight};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use crate::entities::{DroppedItems, DROP_SIZE, MobKind, Mobs};

/// Unit-cube corners per face, counter-clockwise seen from outside, matching
/// the terrain pipeline's backface culling. Order within a face is
/// bottom-left, bottom-right, top-right, top-left.
const DROP_FACES: [(Face, [[f32; 3]; 4]); 6] = [
    (Face::PosX, [[1.0, 0.0, 1.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0, 1.0]]),
    (Face::NegX, [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 1.0], [0.0, 1.0, 0.0]]),
    (Face::PosY, [[0.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]]),
    (Face::NegY, [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]]),
    (Face::PosZ, [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 1.0, 1.0], [0.0, 1.0, 1.0]]),
    (Face::NegZ, [[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]]),
];
/// Atlas corner for each face corner, v flipped so tile tops stay on top.
const DROP_UVS: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];

/// Append one face of an entity box: local corners scaled to `half`, spun
/// around Y by (sin, cos), moved to `center`. Rebuilt every frame; the vertex
/// layout matches the section meshes, so the terrain pipeline draws it as-is.
fn push_face(
    vertices: &mut Vec<BlockVertex>,
    indices: &mut Vec<u32>,
    center: Vec3,
    half: Vec3,
    sin: f32,
    cos: f32,
    face: Face,
    corners: [[f32; 3]; 4],
    tile: TileId,
    emissive: f32,
) {
    let tile_u = (tile % ATLAS_TILES as u8) as f32;
    let tile_v = (tile / ATLAS_TILES as u8) as f32;
    let inv = 1.0 / ATLAS_TILES as f32;
    // Half a texel inward, so mip blending never bleeds a neighbour material
    // onto the entity.
    let pad = inv / 64.0;
    let base = vertices.len() as u32;
    for (corner, uv) in corners.iter().zip(DROP_UVS) {
        let local = Vec3::new(
            (corner[0] * 2.0 - 1.0) * half.x,
            (corner[1] * 2.0 - 1.0) * half.y,
            (corner[2] * 2.0 - 1.0) * half.z,
        );
        let spun = Vec3::new(
            local.x * cos - local.z * sin,
            local.y,
            local.x * sin + local.z * cos,
        );
        let p = center + spun;
        let u = tile_u * inv + pad + uv[0] * (inv - 2.0 * pad);
        let v = tile_v * inv + pad + uv[1] * (inv - 2.0 * pad);
        vertices.push(BlockVertex::new(
            [p.x, p.y, p.z],
            [u, v],
            1.0,
            1.0,
            0.0,
            face as u32,
            emissive,
        ));
    }
    indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
}


/// How many chunk columns are uploaded into the GPU opacity window per frame.
///
/// A column is now the full 16x16 footprint rather than a single slice, so the
/// same budget would move sixteen times the bytes. Kept low deliberately: a
/// refill only happens when the window recenters, and spreading it over a few
/// more frames is invisible next to a hitch.
const RT_UPLOAD_BUDGET: usize = 6;
/// Extra chunks added on every side of the view radius so the sun rays of
/// edge-of-view geometry still have voxels to traverse.
const RT_MARGIN_CHUNKS: i32 = 2;

/// Top-most opaque Y for each of the 16x16 columns of a chunk (index `lz * 16 + lx`).
type ColumnTops = Arc<[i32; 256]>;
/// World position of a light source and its level, 1..=15.
type Emitter = (BlockPos, u8);

fn emitter_level(registry: &BlockRegistry, block: u16) -> Option<u8> {
    if block == 0 {
        return None;
    }
    let emissive = registry.def(BlockId(block)).emissive;
    if emissive <= 0.0 {
        return None;
    }
    let level = (emissive.clamp(0.0, 1.0) * MAX_LIGHT as f32).round() as i32;
    (level > 0).then_some(level as u8)
}

fn scan_column_tops(chunk: &Chunk, registry: &BlockRegistry) -> ColumnTops {
    let mut tops = [-1i32; 256];
    for lz in 0..16usize {
        for lx in 0..16usize {
            tops[lz * 16 + lx] = chunk.top_opaque_y(lx, lz, |id| registry.is_opaque(id));
        }
    }
    Arc::new(tops)
}

fn scan_emitters(pos: ChunkPos, chunk: &Chunk, registry: &BlockRegistry) -> Vec<Emitter> {
    let origin = pos.block_origin();
    let mut found = Vec::new();
    for (section_y, section) in chunk.sections.iter().enumerate() {
        if section.is_empty() {
            continue;
        }
        for ly in 0..16usize {
            for lz in 0..16usize {
                for lx in 0..16usize {
                    let cell = section.get(lx, ly, lz);
                    let Some(level) = emitter_level(registry, lympha_world::chunk::cell_id(cell))
                    else {
                        continue;
                    };
                    found.push((
                        BlockPos::new(
                            origin.x + lx as i32,
                            (section_y * 16 + ly) as i32,
                            origin.z + lz as i32,
                        ),
                        level,
                    ));
                }
            }
        }
    }
    found
}

pub struct Neighborhood {
    center: ChunkPos,
    columns: [Option<Arc<Chunk>>; 9],
    tops: [Option<ColumnTops>; 9],
    emitters: Vec<Emitter>,
}

impl Neighborhood {
    /// Slot of a column in the 3x3 grid around the center, if it is in the grid at all.
    #[inline]
    fn slot(&self, pos: ChunkPos) -> Option<usize> {
        let dx = pos.x - self.center.x;
        let dz = pos.z - self.center.z;
        if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
            return None;
        }
        Some(((dz + 1) * 3 + (dx + 1)) as usize)
    }

    #[inline]
    fn block_at(&self, pos: BlockPos) -> u16 {
        match self
            .slot(pos.chunk())
            .and_then(|slot| self.columns[slot].as_ref())
        {
            Some(chunk) => chunk.get_block(pos),
            None => 0,
        }
    }

    /// The stored cell (packed id<<4|state) at `pos`, `0` outside the snapshot.
    #[inline]
    fn cell_at(&self, pos: BlockPos) -> u16 {
        match self
            .slot(pos.chunk())
            .and_then(|slot| self.columns[slot].as_ref())
        {
            Some(chunk) => chunk.get_cell(pos),
            None => 0,
        }
    }

    /// Padded neighbourhood snapshot in the stored (packed id<<4|state)
    /// layout: the mesher reads levels for fluid surfaces out of the same
    /// array it reads ids from.
    pub fn build_padded(&self, pos: SectionPos) -> PaddedBlocks {
        let origin = pos.block_origin();
        let mut padded: PaddedBlocks = Box::new([0u16; PADDED_SIZE]);
        for y in -1..=16i32 {
            for z in -1..=16i32 {
                for x in -1..=16i32 {
                    padded[lympha_mesh::padded_index(x, y, z)] =
                        self.cell_at(BlockPos::new(origin.x + x, origin.y + y, origin.z + z));
                }
            }
        }
        padded
    }

    pub fn build_light(&self, pos: SectionPos, registry: &BlockRegistry) -> SectionLight {
        SectionLight {
            column_tops: self.build_column_tops(pos),
            block: self.build_block_light(pos, registry),
        }
    }

    /// Column tops for the 18x18 padded footprint. The value depends only on the column
    /// itself, so neighbouring sections agree on it and skylight has no seams.
    fn build_column_tops(&self, pos: SectionPos) -> [i32; PADDED_AREA] {
        let origin = pos.block_origin();
        // An unknown column counts as open sky: briefly too bright beats a black wall
        // at the edge of the loaded area.
        let mut tops = [-1i32; PADDED_AREA];
        for z in -1..=16i32 {
            for x in -1..=16i32 {
                let world = BlockPos::new(origin.x + x, 0, origin.z + z);
                let Some(slot) = self.slot(world.chunk()) else {
                    continue;
                };
                let Some(column) = self.tops[slot].as_ref() else {
                    continue;
                };
                let lx = world.x.rem_euclid(SECTION_SIZE) as usize;
                let lz = world.z.rem_euclid(SECTION_SIZE) as usize;
                tops[column_index(x, z)] = column[lz * 16 + lx];
            }
        }
        tops
    }

    /// Block light flood fill over the section volume padded by `BLOCK_LIGHT_RADIUS`,
    /// so a source lights across section borders. Only run when emitters are nearby.
    fn build_block_light(
        &self,
        pos: SectionPos,
        registry: &BlockRegistry,
    ) -> Option<BlockLightField> {
        if self.emitters.is_empty() {
            return None;
        }
        let origin = pos.block_origin();
        let r = BLOCK_LIGHT_RADIUS;
        let range = -r..=(15 + r);

        let mut field: BlockLightField = vec![0u8; BLOCK_LIGHT_VOLUME]
            .into_boxed_slice()
            .try_into()
            .expect("block light field size");
        let mut queue: Vec<(i32, i32, i32, u8)> = Vec::new();
        for (emitter, level) in &self.emitters {
            let (x, y, z) = (
                emitter.x - origin.x,
                emitter.y - origin.y,
                emitter.z - origin.z,
            );
            if !range.contains(&x) || !range.contains(&y) || !range.contains(&z) {
                continue;
            }
            let index = block_light_index(x, y, z);
            if field[index] < *level {
                field[index] = *level;
                queue.push((x, y, z, *level));
            }
        }
        if queue.is_empty() {
            return None;
        }

        let mut head = 0usize;
        while head < queue.len() {
            let (x, y, z, level) = queue[head];
            head += 1;
            if level <= 1 || field[block_light_index(x, y, z)] > level {
                continue;
            }
            let next = level - 1;
            for (dx, dy, dz) in [
                (1, 0, 0),
                (-1, 0, 0),
                (0, 1, 0),
                (0, -1, 0),
                (0, 0, 1),
                (0, 0, -1),
            ] {
                let (nx, ny, nz) = (x + dx, y + dy, z + dz);
                if !range.contains(&nx) || !range.contains(&ny) || !range.contains(&nz) {
                    continue;
                }
                let index = block_light_index(nx, ny, nz);
                if field[index] >= next {
                    continue;
                }
                let world = BlockPos::new(origin.x + nx, origin.y + ny, origin.z + nz);
                if registry.is_opaque(BlockId(self.block_at(world))) {
                    continue;
                }
                field[index] = next;
                queue.push((nx, ny, nz, next));
            }
        }
        Some(field)
    }
}

pub struct RenderWorld {
    world: World,
    registry: Arc<BlockRegistry>,
    height: WorldHeight,
    dirty: HashSet<SectionPos>,
    meshing: HashSet<SectionPos>,
    pending_chunks: HashSet<ChunkPos>,
    tops: HashMap<ChunkPos, ColumnTops>,
    emitters: HashMap<ChunkPos, Vec<Emitter>>,
    /// Shadow opacity per block id, so the voxel upload never touches the registry.
    shadow_opacity: Vec<u8>,
    rt_origin: [i32; 3],
    rt_size: [u32; 3],
    rt_pending: BTreeSet<ChunkPos>,
    /// Columns whose opacity is already sitting in the GPU window.
    ///
    /// The window scrolls instead of being rebuilt, so what was uploaded stays
    /// valid as the camera moves and only the strip that just came into view has
    /// to be sent. Without this the whole window was re-uploaded every time the
    /// camera crossed a chunk line, and the shadows blinked out while it refilled.
    rt_loaded: HashSet<ChunkPos>,
    results_tx: Sender<(SectionPos, lympha_mesh::SectionMesh)>,
    results_rx: Receiver<(SectionPos, lympha_mesh::SectionMesh)>,
}

impl RenderWorld {
    pub fn new(height: WorldHeight, registry: Arc<BlockRegistry>) -> Self {
        let (results_tx, results_rx) = crossbeam_channel::unbounded();
        Self {
            world: World::new(height),
            shadow_opacity: registry.shadow_opacity_table(),
            registry,
            height,
            dirty: HashSet::new(),
            meshing: HashSet::new(),
            pending_chunks: HashSet::new(),
            tops: HashMap::new(),
            emitters: HashMap::new(),
            rt_origin: [0, 0, 0],
            rt_size: [1, 1, 1],
            rt_pending: BTreeSet::new(),
            rt_loaded: HashSet::new(),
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
        self.set_block_state(pos, block, 0);
    }

    /// The stored state at `pos` (fluid levels), for tests and HUD queries.
    pub fn state_at(&self, pos: BlockPos) -> u8 {
        self.world.get_state(pos)
    }

    /// Place a block with an explicit fluid level (plan B1): the client's
    /// copy mirrors the server's states so surfaces render at their levels.
    pub fn set_block_state(&mut self, pos: BlockPos, block: u16, state: u8) {
        let old = self.world.get_block(pos);
        self.world.set_block_state(pos, block, state);
        self.refresh_column_top(pos);
        let was_emitter = emitter_level(&self.registry, old);
        let is_emitter = emitter_level(&self.registry, block);
        if was_emitter != is_emitter {
            self.refresh_emitters(pos.chunk());
            self.mark_light_dirty(pos);
        }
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

    /// Recompute the top-most opaque Y of the single column touched by an edit.
    fn refresh_column_top(&mut self, pos: BlockPos) {
        let chunk_pos = pos.chunk();
        let Some(chunk) = self.world.column(chunk_pos) else {
            return;
        };
        let lx = pos.x.rem_euclid(SECTION_SIZE) as usize;
        let lz = pos.z.rem_euclid(SECTION_SIZE) as usize;
        let top = chunk.top_opaque_y(lx, lz, |id| self.registry.is_opaque(id));
        let entry = self
            .tops
            .entry(chunk_pos)
            .or_insert_with(|| Arc::new([-1i32; 256]));
        let previous = entry[lz * 16 + lx];
        if previous == top {
            return;
        }
        let mut updated = **entry;
        updated[lz * 16 + lx] = top;
        *entry = Arc::new(updated);
        // Skylight changed for every block below the higher of the two tops;
        // above it the column was, and stays, open sky.
        let highest = previous.max(top);
        let last = (highest.max(0) / SECTION_SIZE).min(self.height.sections() as i32 - 1);
        for section_y in 0..=last {
            self.dirty
                .insert(SectionPos::new(chunk_pos.x, section_y, chunk_pos.z));
        }
    }

    fn refresh_emitters(&mut self, pos: ChunkPos) {
        let Some(chunk) = self.world.column(pos) else {
            self.emitters.remove(&pos);
            return;
        };
        let found = scan_emitters(pos, &chunk, &self.registry);
        if found.is_empty() {
            self.emitters.remove(&pos);
        } else {
            self.emitters.insert(pos, found);
        }
    }

    /// Every section whose block light could have changed around `pos`.
    fn mark_light_dirty(&mut self, pos: BlockPos) {
        let sections = self.height.sections() as i32;
        let r = BLOCK_LIGHT_RADIUS;
        let min = BlockPos::new(pos.x - r, pos.y - r, pos.z - r).section();
        let max = BlockPos::new(pos.x + r, pos.y + r, pos.z + r).section();
        for sy in min.y.max(0)..=max.y.min(sections - 1) {
            for sz in min.z..=max.z {
                for sx in min.x..=max.x {
                    self.dirty.insert(SectionPos::new(sx, sy, sz));
                }
            }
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
        self.tops
            .insert(pos, scan_column_tops(&chunk, &self.registry));
        let emitters = scan_emitters(pos, &chunk, &self.registry);
        self.world.insert_column(pos, chunk);
        for section in dirty {
            self.dirty.insert(section);
        }
        if !emitters.is_empty() {
            let positions: Vec<BlockPos> = emitters.iter().map(|(at, _)| *at).collect();
            self.emitters.insert(pos, emitters);
            for at in positions {
                self.mark_light_dirty(at);
            }
        } else {
            self.emitters.remove(&pos);
        }
    }

    pub fn unload_column(&mut self, pos: ChunkPos) {
        self.world.remove_column(pos);
        self.pending_chunks.remove(&pos);
        self.tops.remove(&pos);
        self.emitters.remove(&pos);
        self.rt_pending.remove(&pos);
    }

    pub fn is_opaque_voxel(&self, pos: BlockPos) -> bool {
        self.registry.is_opaque(BlockId(self.world.get_block(pos)))
    }

    /// Shadow opacity of a single block, for the one-voxel GPU update that
    /// follows a placement or a break.
    pub fn shadow_opacity_at(&self, pos: BlockPos) -> u8 {
        let block = self.world.get_block(pos) as usize;
        self.shadow_opacity.get(block).copied().unwrap_or(255)
    }

    /// World-space mesh for the item drops: one small spinning cube each,
    /// textured from the block it is made of.
    ///
    /// Rebuilt every frame on the CPU - a handful of drops is a few hundred
    /// vertices, far below what the mesh jobs push for a single section. Full
    /// sky light on every face: sampling the real light field per drop is not
    /// worth it for a quarter-block cube that is usually in the open; emissive
    /// blocks still glow, and the sun shadow term comes from the shader.
    pub fn drop_mesh(&self, drops: &DroppedItems) -> (Vec<BlockVertex>, Vec<u32>) {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for drop in drops.iter() {
            let def = self.registry.def(BlockId(drop.block));
            let (sin, cos) = drop.spin.sin_cos();
            // A gentle hover so resting cubes do not look nailed to the floor.
            let bob = (drop.age * 2.5).sin() * 0.03 + 0.06;
            let center = drop.center() + Vec3::new(0.0, bob, 0.0);
            for (face, corners) in DROP_FACES {
                push_face(
                    &mut vertices,
                    &mut indices,
                    center,
                    Vec3::splat(DROP_SIZE * 0.5),
                    sin,
                    cos,
                    face,
                    corners,
                    def.textures[face as usize],
                    def.emissive,
                );
            }
        }
        (vertices, indices)
    }

    /// World-space mesh for the mobs: two boxes each (body and head),
    /// textured from placeholder atlas tiles until real models arrive.
    /// Turned to face their movement, exactly like the AI that drives it.
    pub fn mob_mesh(&self, mobs: &Mobs) -> (Vec<BlockVertex>, Vec<u32>) {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for mob in mobs.iter() {
            let feet = mob.body.position;
            let (sin, cos) = mob.yaw.sin_cos();
            match mob.kind {
                MobKind::Passive => {
                    // A green critter: leafy body, head out front.
                    for (face, corners) in DROP_FACES {
                        push_face(
                            &mut vertices,
                            &mut indices,
                            feet + Vec3::new(0.0, 0.2, 0.0),
                            Vec3::new(0.19, 0.13, 0.26),
                            sin,
                            cos,
                            face,
                            corners,
                            TILE_LEAVES,
                            0.0,
                        );
                    }
                    let head = feet + Vec3::new(0.16 * sin, 0.44, 0.16 * cos);
                    for (face, corners) in DROP_FACES {
                        push_face(
                            &mut vertices,
                            &mut indices,
                            head,
                            Vec3::splat(0.12),
                            sin,
                            cos,
                            face,
                            corners,
                            TILE_GRASS_TOP,
                            0.0,
                        );
                    }
                }
                MobKind::Hostile => {
                    // A shambling husk: cobble slab body, dark basalt head.
                    for (face, corners) in DROP_FACES {
                        push_face(
                            &mut vertices,
                            &mut indices,
                            feet + Vec3::new(0.0, 0.38, 0.0),
                            Vec3::new(0.21, 0.24, 0.15),
                            sin,
                            cos,
                            face,
                            corners,
                            TILE_COBBLESTONE,
                            0.0,
                        );
                    }
                    let head = feet + Vec3::new(0.05 * sin, 0.76, 0.05 * cos);
                    for (face, corners) in DROP_FACES {
                        push_face(
                            &mut vertices,
                            &mut indices,
                            head,
                            Vec3::splat(0.15),
                            sin,
                            cos,
                            face,
                            corners,
                            TILE_BASALT,
                            0.0,
                        );
                    }
                }
            }
        }
        (vertices, indices)
    }

    /// Shadow opacity for a whole chunk column, in the `y + height * (x + 16 * z)`
    /// layout `Renderer::write_voxels` expects for a `[16, height, 16]` region.
    ///
    /// Y runs fastest because that is the axis the GPU texture stores as rows:
    /// each column of blocks is one contiguous, already aligned row.
    fn rt_pack_column(&self, pos: ChunkPos) -> Option<Vec<u8>> {
        let chunk = self.world.column(pos)?;
        let height = self.height.blocks() as usize;
        let side = SECTION_SIZE as usize;
        let mut packed = vec![0u8; side * height * side];
        // Sections are walked directly rather than through `get_block`: this runs
        // over every block of the column, and an all-air section is most of them.
        for (sy, section) in chunk.sections.iter().enumerate() {
            if section.is_empty() {
                continue;
            }
            let blocks = section.blocks();
            for ly in 0..side {
                let y = sy * side + ly;
                if y >= height {
                    break;
                }
                for z in 0..side {
                    for x in 0..side {
                        let cell = blocks[(ly << 8) | (z << 4) | x];
                        if cell == 0 {
                            continue;
                        }
                        let opacity = self
                            .shadow_opacity
                            .get(lympha_world::chunk::cell_id(cell) as usize)
                            .copied()
                            .unwrap_or(255);
                        packed[y + height * (x + side * z)] = opacity;
                    }
                }
            }
        }
        Some(packed)
    }

    /// Keep the GPU voxel opacity window centered on the camera and stream the
    /// chunk columns inside it to the renderer.
    pub fn rt_update(
        &mut self,
        camera: &Camera,
        radius_chunks: i32,
        renderer: &mut lympha_render::Renderer,
    ) {
        let span_chunks = radius_chunks * 2 + 2 * RT_MARGIN_CHUNKS;
        let size = [
            (span_chunks * SECTION_SIZE as i32) as u32,
            self.height.blocks() as u32,
            (span_chunks * SECTION_SIZE as i32) as u32,
        ];
        let origin = [
            (camera.position.x as i32 - size[0] as i32 / 2) & !15,
            0,
            (camera.position.z as i32 - size[2] as i32 / 2) & !15,
        ];
        // Only a size change throws the window away; a move is free.
        if renderer.ensure_world_window(origin, size) {
            self.rt_loaded.clear();
            self.rt_pending.clear();
        }
        if self.rt_origin != origin || self.rt_size != size {
            self.rt_origin = origin;
            self.rt_size = size;
            let min = ChunkPos::new(
                origin[0].div_euclid(SECTION_SIZE as i32),
                origin[2].div_euclid(SECTION_SIZE as i32),
            );
            // A column that left the window keeps its texels until the column
            // that scrolled in over them is uploaded, so forget it here.
            self.rt_loaded.retain(|pos| Self::window_holds(*pos, origin, size));
            self.rt_pending.retain(|pos| Self::window_holds(*pos, origin, size));
            for dz in 0..span_chunks {
                for dx in 0..span_chunks {
                    let pos = ChunkPos::new(min.x + dx, min.z + dz);
                    if !self.rt_loaded.contains(&pos) && self.world.contains_column(pos) {
                        self.rt_pending.insert(pos);
                    }
                }
            }
        }
        let mut uploaded = 0usize;
        while uploaded < RT_UPLOAD_BUDGET {
            let Some(pos) = self.rt_pending.pop_first() else {
                break;
            };
            if !Self::window_holds(pos, self.rt_origin, self.rt_size) {
                continue;
            }
            let origin = pos.block_origin();
            let Some(packed) = self.rt_pack_column(pos) else {
                continue;
            };
            renderer.write_voxels(
                [origin.x, 0, origin.z],
                [SECTION_SIZE as u32, self.rt_size[1], SECTION_SIZE as u32],
                &packed,
            );
            self.rt_loaded.insert(pos);
            uploaded += 1;
        }
    }

    /// Whether a chunk column sits fully inside the GPU opacity window.
    fn window_holds(pos: ChunkPos, origin: [i32; 3], size: [u32; 3]) -> bool {
        let block = pos.block_origin();
        let side = SECTION_SIZE as i32;
        block.x >= origin[0]
            && block.z >= origin[2]
            && block.x + side <= origin[0] + size[0] as i32
            && block.z + side <= origin[2] + size[2] as i32
    }

    /// Push a freshly loaded column into the GPU opacity upload queue.
    pub fn rt_on_column_loaded(&mut self, pos: ChunkPos) {
        self.rt_loaded.remove(&pos);
        self.rt_pending.insert(pos);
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
            if to_server.send(ClientMessage::RequestChunk { pos }).is_err() {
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
                let light = neighborhood.build_light(pos, &registry);
                let mesh = mesh_section(pos.block_origin(), &padded, &registry, &light);
                let _ = results_tx.send((pos, mesh));
            });
        }
        for pos in deferred {
            self.dirty.insert(pos);
        }
    }

    fn snapshot_neighborhood(&self, pos: SectionPos) -> Option<Neighborhood> {
        let center = pos.to_chunk();
        let mut columns: [Option<Arc<Chunk>>; 9] = std::array::from_fn(|_| None);
        let mut tops: [Option<ColumnTops>; 9] = std::array::from_fn(|_| None);
        let mut emitters: Vec<Emitter> = Vec::new();
        let origin = pos.block_origin();
        let r = BLOCK_LIGHT_RADIUS;
        let mut present = false;
        for dz in -1..=1i32 {
            for dx in -1..=1i32 {
                let slot = ((dz + 1) * 3 + (dx + 1)) as usize;
                let neighbor = ChunkPos::new(center.x + dx, center.z + dz);
                let Some(chunk) = self.world.column(neighbor) else {
                    continue;
                };
                present = true;
                columns[slot] = Some(chunk);
                tops[slot] = self.tops.get(&neighbor).cloned();
                if let Some(found) = self.emitters.get(&neighbor) {
                    // Only sources that can still reach this section.
                    emitters.extend(found.iter().copied().filter(|(at, _)| {
                        at.x >= origin.x - r
                            && at.x <= origin.x + 15 + r
                            && at.y >= origin.y - r
                            && at.y <= origin.y + 15 + r
                            && at.z >= origin.z - r
                            && at.z <= origin.z + 15 + r
                    }));
                }
            }
        }
        if !present {
            return None;
        }
        Some(Neighborhood {
            center,
            columns,
            tops,
            emitters,
        })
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
                    // The flat format stores packed cells.
                    column[y * 4096 + z * 256 + x] =
                        lympha_world::chunk::pack_cell(blocks.stone, 0);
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

    fn glowstone() -> u16 {
        BlockRegistry::builtin()
            .by_name("glowstone")
            .expect("builtin glowstone")
            .0
    }

    #[test]
    fn placing_a_light_source_dirties_the_whole_light_radius() {
        let mut world = render_world();
        world.set_column(ChunkPos::new(0, 0), sample_column());
        world.dirty.clear();
        world.set_block(BlockPos::new(8, 40, 8), glowstone());

        // The source itself and a section a full radius away, in another column.
        assert!(world.dirty.contains(&SectionPos::new(0, 2, 0)));
        assert!(world.dirty.contains(&SectionPos::new(1, 3, 1)));
        assert!(!world.dirty.contains(&SectionPos::new(2, 2, 0)));
        assert_eq!(
            world.emitters.get(&ChunkPos::new(0, 0)).map(Vec::len),
            Some(1)
        );

        world.set_block(BlockPos::new(8, 40, 8), 0);
        assert!(!world.emitters.contains_key(&ChunkPos::new(0, 0)));
    }

    #[test]
    fn block_light_propagates_into_the_mesh() {
        let mut world = render_world();
        world.set_column(ChunkPos::new(0, 0), sample_column());
        world.set_block(BlockPos::new(8, 6, 8), glowstone());
        world.schedule_meshes(glam::Vec3::new(8.0, 8.0, 8.0), 64);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut lit = false;
        while std::time::Instant::now() < deadline && !lit {
            for (_, mesh) in world.drain_mesh_results() {
                lit |= mesh.opaque.vertices.iter().any(|v| v.block_light() > 0.0);
            }
            if !lit {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        assert!(lit, "glowstone must light nearby geometry");
    }

    #[test]
    fn drop_mesh_builds_one_small_cube_per_drop() {
        let world = render_world();
        let mut drops = crate::entities::DroppedItems::new();
        drops.spawn(1, 1, glam::Vec3::new(10.0, 60.0, 10.0), glam::Vec3::ZERO);
        drops.spawn(3, 1, glam::Vec3::new(12.0, 60.0, 10.0), glam::Vec3::ZERO);
        let (vertices, indices) = world.drop_mesh(&drops);
        assert_eq!(vertices.len(), 48, "24 vertices per cube");
        assert_eq!(indices.len(), 72, "36 indices per cube");
        let centers = [
            drops.iter().next().unwrap().center(),
            drops.iter().nth(1).unwrap().center(),
        ];
        for vertex in &vertices {
            let p = glam::Vec3::from(vertex.position);
            assert!(
                centers
                    .iter()
                    .any(|c| p.distance(*c) < crate::entities::DROP_SIZE * 0.87 + 0.1),
                "vertex {p:?} sits inside one of the cubes"
            );
            let (u, v) = (vertex.uv[0], vertex.uv[1]);
            assert!((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v));
            assert!(vertex.normal() <= 5, "a cube face, not foliage");
        }
        let empty = world.drop_mesh(&crate::entities::DroppedItems::new());
        assert!(empty.0.is_empty() && empty.1.is_empty());
    }

    #[test]
    fn applied_updates_keep_their_fluid_level() {
        let mut world = render_world();
        world.set_column(ChunkPos::new(0, 0), sample_column());
        let pos = BlockPos::new(5, 80, 5);
        world.set_block_state(pos, 7, 3);
        assert_eq!(world.block_at(pos), 7);
        assert_eq!(world.state_at(pos), 3, "the client copy mirrors the level");
        world.set_block(pos, 1);
        assert_eq!(world.state_at(pos), 0, "plain blocks are state-zero");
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
