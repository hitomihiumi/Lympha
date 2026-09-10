use lympha_world::chunk::cell_id;
use lympha_world::block::{
    BlockBox, BlockId, BlockModel, BlockRegistry, FACE_COUNT, Face, RenderLayer,
};
use lympha_world::{BlockPos, SECTION_SIZE};

pub const ATLAS_TILES: u32 = 8;
pub const PADDED_SIZE: usize = 18 * 18 * 18;
pub const PADDED_AREA: usize = 18 * 18;

pub const MAX_LIGHT: i32 = 15;
pub const SKY_FALLOFF: i32 = 2;

pub const BLOCK_LIGHT_RADIUS: i32 = MAX_LIGHT;
pub const BLOCK_LIGHT_SIZE: usize = 16 + 2 * BLOCK_LIGHT_RADIUS as usize;
pub const BLOCK_LIGHT_VOLUME: usize = BLOCK_LIGHT_SIZE * BLOCK_LIGHT_SIZE * BLOCK_LIGHT_SIZE;

pub type PaddedBlocks = Box<[u16; PADDED_SIZE]>;
pub type BlockLightField = Box<[u8; BLOCK_LIGHT_VOLUME]>;

#[inline]
pub fn padded_index(x: i32, y: i32, z: i32) -> usize {
    ((y + 1) as usize) * 324 + ((z + 1) as usize) * 18 + (x + 1) as usize
}

#[inline]
pub fn column_index(x: i32, z: i32) -> usize {
    ((z + 1) as usize) * 18 + (x + 1) as usize
}

#[inline]
pub fn block_light_index(x: i32, y: i32, z: i32) -> usize {
    let r = BLOCK_LIGHT_RADIUS;
    let size = BLOCK_LIGHT_SIZE;
    ((y + r) as usize) * size * size + ((z + r) as usize) * size + (x + r) as usize
}

pub struct SectionLight {
    pub column_tops: [i32; PADDED_AREA],
    pub block: Option<BlockLightField>,
}

impl SectionLight {
    pub fn unlit() -> Self {
        Self {
            column_tops: [i32::MIN / 2; PADDED_AREA],
            block: None,
        }
    }

    /// Небесный свет 0..1 в точке с мировой высотой `world_y`.
    #[inline]
    pub fn sky_at(&self, x: i32, world_y: i32, z: i32) -> f32 {
        let top = self.column_tops[column_index(x, z)];
        if world_y > top {
            return 1.0;
        }
        let level = MAX_LIGHT - SKY_FALLOFF * (top - world_y);
        level.max(0) as f32 / MAX_LIGHT as f32
    }
}

/// Normal code stored in [`BlockVertex`] for cross-shaped blocks.
///
/// Grass tufts and flowers have no meaningful face normal, so they get their own
/// code and the shader lights them from every direction instead.
pub const NORMAL_FOLIAGE: u32 = 6;

/// One mesh vertex, packed into 24 bytes.
///
/// Ambient occlusion, sky light, block light, the face normal and the emissive
/// level all live in a single `u32`. Eight bits each is more than the light
/// engine can distinguish (levels only go up to 15), and the smaller stride
/// matters: a loaded world is millions of these, and the vertex fetch is read
/// once per pixel drawn.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BlockVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    /// `ao:8 | sky:8 | block:8 | normal:3 | emissive:5`, least significant first.
    pub packed: u32,
}

impl BlockVertex {
    pub fn new(
        position: [f32; 3],
        uv: [f32; 2],
        ao: f32,
        sky_light: f32,
        block_light: f32,
        normal: u32,
        emissive: f32,
    ) -> Self {
        let unorm = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let packed = unorm(ao)
            | (unorm(sky_light) << 8)
            | (unorm(block_light) << 16)
            | ((normal & 0x7) << 24)
            | (((emissive.clamp(0.0, 1.0) * 31.0 + 0.5) as u32 & 0x1f) << 27);
        Self {
            position,
            uv,
            packed,
        }
    }

    pub fn ao(&self) -> f32 {
        (self.packed & 0xff) as f32 / 255.0
    }

    pub fn sky_light(&self) -> f32 {
        ((self.packed >> 8) & 0xff) as f32 / 255.0
    }

    pub fn block_light(&self) -> f32 {
        ((self.packed >> 16) & 0xff) as f32 / 255.0
    }

    /// Face index as in [`Face`], or [`NORMAL_FOLIAGE`].
    pub fn normal(&self) -> u32 {
        (self.packed >> 24) & 0x7
    }

    pub fn emissive(&self) -> f32 {
        ((self.packed >> 27) & 0x1f) as f32 / 31.0
    }
}

#[derive(Default)]
pub struct MeshData {
    pub vertices: Vec<BlockVertex>,
    pub indices: Vec<u32>,
}

impl MeshData {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    fn push_quad(
        &mut self,
        corners: [[f32; 3]; 4],
        uvs: [[f32; 2]; 4],
        ao: [f32; 4],
        normal: u32,
        emissive: f32,
        sky: [f32; 4],
        block: [f32; 4],
        flip: bool,
    ) {
        let base = self.vertices.len() as u32;
        for corner in 0..4 {
            self.vertices.push(BlockVertex::new(
                corners[corner],
                uvs[corner],
                ao[corner],
                sky[corner],
                block[corner],
                normal,
                emissive,
            ));
        }
        if flip {
            self.indices.extend_from_slice(&[
                base + 1,
                base + 2,
                base + 3,
                base + 1,
                base + 3,
                base,
            ]);
        } else {
            self.indices
                .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
}

#[derive(Default)]
pub struct SectionMesh {
    pub opaque: MeshData,
    pub transparent: MeshData,
}

impl SectionMesh {
    pub fn is_empty(&self) -> bool {
        self.opaque.is_empty() && self.transparent.is_empty()
    }
}

const CORNERS: [[[f32; 3]; 4]; FACE_COUNT] = [
    [
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 1.0, 1.0],
        [1.0, 0.0, 1.0],
    ],
    [
        [0.0, 0.0, 1.0],
        [0.0, 1.0, 1.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0],
    ],
    [
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
        [1.0, 1.0, 0.0],
    ],
    [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
    ],
    [
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        [0.0, 1.0, 1.0],
    ],
    [
        [1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
    ],
];

const FACE_UVS: [[[f32; 2]; 4]; FACE_COUNT] = [
    [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
    [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
    [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
    [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
    [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
    [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
];

const AO_LEVELS: [f32; 4] = [0.5, 0.7, 0.87, 1.0];

fn tangent_axes(face: Face) -> (usize, usize) {
    match face {
        Face::PosX | Face::NegX => (1, 2),
        Face::PosY | Face::NegY => (0, 2),
        Face::PosZ | Face::NegZ => (0, 1),
    }
}

pub fn mesh_section(
    origin: BlockPos,
    blocks: &PaddedBlocks,
    registry: &BlockRegistry,
    light_input: &SectionLight,
) -> SectionMesh {
    let mut mesh = SectionMesh::default();
    let mut sky_l = [0f32; PADDED_SIZE];
    let mut block_l = [0f32; PADDED_SIZE];

    for py in -1..=16i32 {
        let world_y = origin.y + py;
        for pz in -1..=16i32 {
            for px in -1..=16i32 {
                sky_l[padded_index(px, py, pz)] = light_input.sky_at(px, world_y, pz);
            }
        }
    }

    if let Some(field) = &light_input.block {
        for py in -1..=16i32 {
            for pz in -1..=16i32 {
                for px in -1..=16i32 {
                    block_l[padded_index(px, py, pz)] =
                        field[block_light_index(px, py, pz)] as f32 / MAX_LIGHT as f32;
                }
            }
        }
    }

    let light = LightFields {
        sky: &sky_l,
        block: &block_l,
    };
    for y in 0..SECTION_SIZE {
        for z in 0..SECTION_SIZE {
            for x in 0..SECTION_SIZE {
                // Padded cells are packed id<<4|state; the mesher works on ids.
                let block = BlockId(cell_id(blocks[padded_index(x, y, z)]));
                if block.is_air() {
                    continue;
                }
                let def = registry.def(block);
                match &def.model {
                    BlockModel::Cube => {
                        for face in Face::ALL {
                            let normal = face.normal();
                            let n_pos = (
                                x + normal[0],
                                y + normal[1],
                                z + normal[2],
                            );
                            let n_index = padded_index(n_pos.0, n_pos.1, n_pos.2);
                            let neighbor = BlockId(cell_id(blocks[n_index]));
                            if registry.is_opaque(neighbor) {
                                continue;
                            }
                            // A fluid surface sits below the top of its cell:
                            // the level comes from the state bits (plan B1).
                            // Under another fluid the column runs full height.
                            let fluid = registry.is_fluid(block);
                            let top = if fluid {
                                let above = BlockId(cell_id(
                                    blocks[padded_index(x, y + 1, z)],
                                ));
                                if above == block {
                                    1.0
                                } else {
                                    fluid_surface(world_state(
                                        blocks[padded_index(x, y, z)],
                                    ))
                                }
                            } else {
                                1.0
                            };
                            let horizontal = face != Face::PosY && face != Face::NegY;
                            // Same block: hide the shared wall, except a fluid
                            // seam against a lower neighbour level gets a
                            // filler strip so the two surfaces meet seamlessly.
                            let mut bottom = 0.0;
                            if neighbor == block {
                                if !fluid || !horizontal {
                                    continue;
                                }
                                let neighbor_above = BlockId(cell_id(blocks[padded_index(
                                    n_pos.0,
                                    n_pos.1 + 1,
                                    n_pos.2,
                                )]));
                                let neighbor_top = if neighbor_above == block {
                                    1.0
                                } else {
                                    fluid_surface(world_state(blocks[n_index]))
                                };
                                if neighbor_top >= top - 1e-4 {
                                    continue;
                                }
                                bottom = neighbor_top;
                            }
                            emit_cube_face(
                                &mut mesh,
                                origin,
                                blocks,
                                registry,
                                &light,
                                x,
                                y,
                                z,
                                block,
                                face,
                                def.render_layer == RenderLayer::Transparent,
                                top,
                                bottom,
                            );
                        }
                    }
                    BlockModel::Boxes(elements) => {
                        for (element, tiles) in elements {
                            for face in Face::ALL {
                                let Some(tile) = tiles[face as usize] else {
                                    continue;
                                };
                                let normal = face.normal();
                                let neighbor = BlockId(cell_id(
                                    blocks
                                        [padded_index(x + normal[0], y + normal[1], z + normal[2])],
                                ));
                                let (flush, full_span) = face_flush_info(element, face);
                                let culled = (flush && full_span && neighbor == block)
                                    || (flush && full_span && registry.is_opaque(neighbor));
                                if culled {
                                    continue;
                                }
                                emit_element_face(
                                    &mut mesh,
                                    origin,
                                    blocks,
                                    registry,
                                    &light,
                                    x,
                                    y,
                                    z,
                                    block,
                                    element,
                                    face,
                                    tile,
                                    flush && full_span,
                                    def.render_layer == RenderLayer::Transparent,
                                );
                            }
                        }
                    }
                    BlockModel::Cross(tile) => {
                        emit_cross(
                            &mut mesh,
                            origin,
                            &light,
                            x,
                            y,
                            z,
                            *tile,
                            registry.def(block).emissive,
                        );
                    }
                }
            }
        }
    }
    mesh
}

fn face_flush_info(element: &BlockBox, face: Face) -> (bool, bool) {
    let (t1, t2) = tangent_axes(face);
    let (axis_min, axis_max) = match face {
        Face::PosX | Face::NegX => (element.from[0], element.to[0]),
        Face::PosY | Face::NegY => (element.from[1], element.to[1]),
        Face::PosZ | Face::NegZ => (element.from[2], element.to[2]),
    };
    let flush = match face {
        Face::PosX | Face::PosY | Face::PosZ => (axis_max - 1.0).abs() < 1e-4,
        Face::NegX | Face::NegY | Face::NegZ => axis_min.abs() < 1e-4,
    };
    let lo = element.from[t1].abs() < 1e-4 && element.from[t2].abs() < 1e-4;
    let hi = (element.to[t1] - 1.0).abs() < 1e-4 && (element.to[t2] - 1.0).abs() < 1e-4;
    (flush, lo && hi)
}

pub struct LightFields<'a> {
    pub sky: &'a [f32; PADDED_SIZE],
    pub block: &'a [f32; PADDED_SIZE],
}

impl LightFields<'_> {
    #[inline]
    fn sample(&self, x: i32, y: i32, z: i32) -> (f32, f32) {
        let idx = padded_index(x, y, z);
        (self.sky[idx], self.block[idx])
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_cube_face(
    mesh: &mut SectionMesh,
    origin: BlockPos,
    blocks: &PaddedBlocks,
    registry: &BlockRegistry,
    light: &LightFields,
    x: i32,
    y: i32,
    z: i32,
    block: BlockId,
    face: Face,
    transparent: bool,
    top: f32,
    bottom: f32,
) {
    let tile = registry.texture(block, face);
    emit_face_generic(
        mesh,
        origin,
        blocks,
        registry,
        light,
        x,
        y,
        z,
        block,
        face,
        tile,
        transparent,
        true,
        |corner, axis| {
            if axis == 1 {
                if CORNERS[face as usize][corner][1] > 0.5 {
                    top
                } else {
                    bottom
                }
            } else {
                CORNERS[face as usize][corner][axis]
            }
        },
    );
}

/// Surface height of a fluid cell: a full-looking source sits just below the
/// block top (so its surface reads as a surface), and every step weaker dips
/// the level by another ninth.
fn fluid_surface(state: u8) -> f32 {
    (1.0 - (state as f32 + 1.0) / 9.0).max(0.125)
}

/// The state bits of a stored cell.
fn world_state(cell: u16) -> u8 {
    (cell & 0xf) as u8
}

#[allow(clippy::too_many_arguments)]
fn emit_element_face(
    mesh: &mut SectionMesh,
    origin: BlockPos,
    blocks: &PaddedBlocks,
    registry: &BlockRegistry,
    light: &LightFields,
    x: i32,
    y: i32,
    z: i32,
    block: BlockId,
    element: &BlockBox,
    face: Face,
    tile: lympha_world::block::TileId,
    ao_enabled: bool,
    transparent: bool,
) {
    emit_face_generic(
        mesh,
        origin,
        blocks,
        registry,
        light,
        x,
        y,
        z,
        block,
        face,
        tile,
        transparent,
        ao_enabled,
        |corner, axis| {
            let offset = if CORNERS[face as usize][corner][axis] > 0.5 {
                element.to[axis]
            } else {
                element.from[axis]
            };
            offset
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_face_generic(
    mesh: &mut SectionMesh,
    origin: BlockPos,
    blocks: &PaddedBlocks,
    registry: &BlockRegistry,
    light: &LightFields,
    x: i32,
    y: i32,
    z: i32,
    block: BlockId,
    face: Face,
    tile: lympha_world::block::TileId,
    transparent: bool,
    ao_enabled: bool,
    corner_offset: impl Fn(usize, usize) -> f32,
) {
    let tile_u = (tile % ATLAS_TILES as u8) as f32;
    let tile_v = (tile / ATLAS_TILES as u8) as f32;
    let inv_tiles = 1.0 / ATLAS_TILES as f32;
    let normal = face.normal();
    let (t1, t2) = tangent_axes(face);
    let base_x = x + normal[0];
    let base_y = y + normal[1];
    let base_z = z + normal[2];
    let mut ao = [3u8; 4];
    let mut ao_factors = [1.0f32; 4];
    let mut sky_light = [0f32; 4];
    let mut block_light = [0f32; 4];
    if ao_enabled {
        for corner in 0..4usize {
            let corner_offset_i = CORNERS[face as usize][corner];
            let mut d1 = [0i32; 3];
            d1[t1] = corner_offset_i[t1] as i32 * 2 - 1;
            let mut d2 = [0i32; 3];
            d2[t2] = corner_offset_i[t2] as i32 * 2 - 1;
            let side1 = registry.is_opaque(BlockId(cell_id(
                blocks[padded_index(base_x + d1[0], base_y + d1[1], base_z + d1[2])],
            )));
            let side2 = registry.is_opaque(BlockId(cell_id(
                blocks[padded_index(base_x + d2[0], base_y + d2[1], base_z + d2[2])],
            )));
            let corner_solid = registry.is_opaque(BlockId(cell_id(
                blocks[padded_index(
                    base_x + d1[0] + d2[0],
                    base_y + d1[1] + d2[1],
                    base_z + d1[2] + d2[2],
                )],
            )));
            ao[corner] = if side1 && side2 {
                0
            } else {
                3 - (side1 as u8 + side2 as u8 + corner_solid as u8)
            };
            ao_factors[corner] = AO_LEVELS[ao[corner] as usize];

            let mut sky_sum = light.sample(base_x, base_y, base_z).0;
            let mut block_sum = light.sample(base_x, base_y, base_z).1;
            let mut count = 1.0f32;
            if !side1 {
                let s = light.sample(base_x + d1[0], base_y + d1[1], base_z + d1[2]);
                sky_sum += s.0;
                block_sum += s.1;
                count += 1.0;
            }
            if !side2 {
                let s = light.sample(base_x + d2[0], base_y + d2[1], base_z + d2[2]);
                sky_sum += s.0;
                block_sum += s.1;
                count += 1.0;
            }
            if !(side1 && side2) && !corner_solid {
                let s = light.sample(
                    base_x + d1[0] + d2[0],
                    base_y + d1[1] + d2[1],
                    base_z + d1[2] + d2[2],
                );
                sky_sum += s.0;
                block_sum += s.1;
                count += 1.0;
            }
            sky_light[corner] = sky_sum / count;
            block_light[corner] = block_sum / count;
        }
    } else {
        let (sky, torch) = light.sample(base_x, base_y, base_z);
        sky_light = [sky; 4];
        block_light = [torch; 4];
    }
    let emissive = registry.def(block).emissive;
    let bucket = if transparent {
        &mut mesh.transparent
    } else {
        &mut mesh.opaque
    };
    let mut corners = [[0.0f32; 3]; 4];
    let mut uvs = [[0.0f32; 2]; 4];
    for corner in 0..4usize {
        let uv = FACE_UVS[face as usize][corner];
        corners[corner] = [
            (origin.x + x) as f32 + corner_offset(corner, 0),
            (origin.y + y) as f32 + corner_offset(corner, 1),
            (origin.z + z) as f32 + corner_offset(corner, 2),
        ];
        uvs[corner] = [(tile_u + uv[0]) * inv_tiles, (tile_v + uv[1]) * inv_tiles];
    }
    let flip = ao[0] + ao[2] > ao[1] + ao[3];
    bucket.push_quad(
        corners,
        uvs,
        ao_factors,
        face as u32,
        emissive,
        sky_light,
        block_light,
        flip,
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_cross(
    mesh: &mut SectionMesh,
    origin: BlockPos,
    light: &LightFields,
    x: i32,
    y: i32,
    z: i32,
    tile: u8,
    emissive: f32,
) {
    let tile_u = (tile % ATLAS_TILES as u8) as f32;
    let tile_v = (tile / ATLAS_TILES as u8) as f32;
    let inv = 1.0 / ATLAS_TILES as f32;
    let bx = (origin.x + x) as f32;
    let by = (origin.y + y) as f32;
    let bz = (origin.z + z) as f32;
    let inset = 0.146;
    let face_light = 0.95;
    let light_at = light.sample(x, y, z);
    let sky = [light_at.0; 4];
    let torch = [light_at.1; 4];
    let planes = [
        [
            [bx + inset, by, bz + inset],
            [bx + 1.0 - inset, by, bz + 1.0 - inset],
        ],
        [
            [bx + 1.0 - inset, by, bz + inset],
            [bx + inset, by, bz + 1.0 - inset],
        ],
    ];
    for plane in &planes {
        let [a, b] = *plane;
        let front = [
            [a[0], by, a[2]],
            [b[0], by, b[2]],
            [b[0], by + 1.0, b[2]],
            [a[0], by + 1.0, a[2]],
        ];
        let uvs = [
            [tile_u * inv, (tile_v + 1.0) * inv],
            [(tile_u + 1.0) * inv, (tile_v + 1.0) * inv],
            [(tile_u + 1.0) * inv, tile_v * inv],
            [tile_u * inv, tile_v * inv],
        ];
        let lights = [face_light; 4];
        mesh.opaque
            .push_quad(front, uvs, lights, NORMAL_FOLIAGE, emissive, sky, torch, false);
        let back = [front[1], front[0], front[3], front[2]];
        let uvs_back = [uvs[1], uvs[0], uvs[3], uvs[2]];
        mesh.opaque
            .push_quad(back, uvs_back, lights, NORMAL_FOLIAGE, emissive, sky, torch, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lympha_world::block::{BlockRegistry, RenderLayer};
    use lympha_world::chunk::pack_cell;

    const WATER: u16 = 7;
    const SLAB: u16 = 8;
    const FENCE: u16 = 9;
    const GRASS_PLANT: u16 = 10;

    fn registry() -> BlockRegistry {
        BlockRegistry::builtin()
    }

    /// Blocks at positions, all at state zero.
    fn padded_with(blocks: &[(i32, i32, i32, u16)]) -> PaddedBlocks {
        padded_with_cells(
            &blocks
                .iter()
                .map(|&(x, y, z, b)| (x, y, z, pack_cell(b, 0)))
                .collect::<Vec<_>>(),
        )
    }

    /// Raw packed cells, for tests that exercise state levels.
    fn padded_with_cells(cells: &[(i32, i32, i32, u16)]) -> PaddedBlocks {
        let mut padded: PaddedBlocks = Box::new([0u16; PADDED_SIZE]);
        for &(x, y, z, cell) in cells {
            padded[padded_index(x, y, z)] = cell;
        }
        padded
    }

    fn open_sky() -> SectionLight {
        SectionLight {
            column_tops: [-1; PADDED_AREA],
            block: None,
        }
    }

    fn roofed(depth: i32) -> SectionLight {
        SectionLight {
            column_tops: [depth; PADDED_AREA],
            block: None,
        }
    }

    fn floodlit(level: u8) -> SectionLight {
        SectionLight {
            column_tops: [level as i32; PADDED_AREA],
            block: Some(
                vec![level; BLOCK_LIGHT_VOLUME]
                    .into_boxed_slice()
                    .try_into()
                    .unwrap(),
            ),
        }
    }

    #[test]
    fn open_sky_lights_every_vertex() {
        let mesh = mesh_section(
            BlockPos::new(0, 64, 0),
            &padded_with(&[(8, 8, 8, 1)]),
            &registry(),
            &open_sky(),
        );
        assert!(mesh.opaque.vertices.iter().all(|v| v.sky_light() == 1.0));
        assert!(mesh.opaque.vertices.iter().all(|v| v.block_light() == 0.0));
    }

    #[test]
    fn deeply_roofed_section_gets_no_sky_light() {
        let mesh = mesh_section(
            BlockPos::new(0, 0, 0),
            &padded_with(&[(8, 8, 8, 1)]),
            &registry(),
            &roofed(200),
        );
        assert!(!mesh.opaque.vertices.is_empty());
        assert!(mesh.opaque.vertices.iter().all(|v| v.sky_light() == 0.0));
    }

    #[test]
    fn sky_light_fades_with_depth_under_the_top() {
        let light = roofed(40);
        assert_eq!(light.sky_at(0, 41, 0), 1.0);
        assert_eq!(light.sky_at(0, 40, 0), 1.0);
        // SKY_FALLOFF per block, clamped at zero once MAX_LIGHT is used up.
        assert!((light.sky_at(0, 39, 0) - 13.0 / 15.0).abs() < 1e-6);
        assert_eq!(light.sky_at(0, 40 - MAX_LIGHT / SKY_FALLOFF - 1, 0), 0.0);
    }

    #[test]
    fn block_light_field_reaches_vertices() {
        let mesh = mesh_section(
            BlockPos::new(0, 0, 0),
            &padded_with(&[(8, 8, 8, 1)]),
            &registry(),
            &floodlit(MAX_LIGHT as u8),
        );
        assert!(!mesh.opaque.vertices.is_empty());
        assert!(mesh.opaque.vertices.iter().all(|v| v.block_light() == 1.0));
    }

    #[test]
    fn lone_block_emits_six_faces() {
        let mesh = mesh_section(
            BlockPos::new(100, 0, 100),
            &padded_with(&[(8, 8, 8, 1)]),
            &registry(),
            &open_sky(),
        );
        assert_eq!(mesh.opaque.vertices.len(), 24);
        assert_eq!(mesh.opaque.indices.len(), 36);
        assert!(mesh.transparent.is_empty());
    }

    #[test]
    fn slab_on_ground_hides_bottom_face() {
        let floating = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, SLAB)]),
            &registry(),
            &open_sky(),
        );
        assert_eq!(floating.opaque.indices.len() / 6, 6);

        let on_ground = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, SLAB), (8, 7, 8, 1)]),
            &registry(),
            &open_sky(),
        );
        assert_eq!(
            on_ground.opaque.indices.len() / 6,
            11,
            "5 slab faces + 6 stone faces (slab is non-opaque, stone top shows)"
        );
    }

    #[test]
    fn fence_emits_all_element_faces() {
        let mesh = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, FENCE)]),
            &registry(),
            &open_sky(),
        );
        let faces = mesh.opaque.indices.len() / 6;
        assert!(faces >= 18, "fence has many element faces, got {faces}");
    }

    #[test]
    fn cross_plant_is_double_sided() {
        let mesh = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, GRASS_PLANT)]),
            &registry(),
            &open_sky(),
        );
        assert_eq!(mesh.opaque.vertices.len(), 16);
        assert_eq!(mesh.opaque.indices.len(), 24);
    }

    #[test]
    fn water_goes_to_transparent_bucket() {
        let mesh = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, WATER)]),
            &registry(),
            &open_sky(),
        );
        assert!(mesh.opaque.is_empty());
        assert!(!mesh.transparent.is_empty());
    }

    #[test]
    fn stacked_water_culls_inner_faces() {
        let mesh = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, WATER), (8, 9, 8, WATER)]),
            &registry(),
            &open_sky(),
        );
        let faces = mesh.transparent.indices.len() / 6;
        assert_eq!(faces, 10, "5 faces each, shared planes culled");
    }

    #[test]
    fn all_uvs_stay_inside_atlas() {
        let mesh = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, 3), (8, 8, 9, GRASS_PLANT)]),
            &registry(),
            &open_sky(),
        );
        for vertex in mesh
            .opaque
            .vertices
            .iter()
            .chain(mesh.transparent.vertices.iter())
        {
            assert!((0.0..=1.0).contains(&vertex.uv[0]));
            assert!((0.0..=1.0).contains(&vertex.uv[1]));
        }
    }

    #[test]
    fn render_layers_split_buckets() {
        assert_eq!(
            registry().def(BlockId(WATER)).render_layer,
            RenderLayer::Transparent
        );
        assert_eq!(
            registry().def(BlockId(SLAB)).render_layer,
            RenderLayer::Opaque
        );
    }

    #[test]
    fn water_sits_below_the_top_of_its_cell_by_level() {
        // A lone source: its surface reads just under the block top.
        let source = mesh_section(
            BlockPos::new(0, 0, 0),
            &padded_with(&[(8, 8, 8, WATER)]),
            &registry(),
            &open_sky(),
        );
        let top_vertices: Vec<_> = source
            .transparent
            .vertices
            .iter()
            .filter(|v| v.normal() == 2)
            .collect();
        assert!(!top_vertices.is_empty(), "a source has a top face");
        let source_height = fluid_surface(0);
        for v in &top_vertices {
            assert!(
                (v.position[1] - (8.0 + source_height)).abs() < 1e-5,
                "source surface at 8+{source_height}, got {}",
                v.position[1]
            );
        }

        // A weaker flow dips visibly lower.
        let flow = mesh_section(
            BlockPos::new(0, 0, 0),
            &padded_with_cells(&[(8, 8, 8, pack_cell(WATER, 3))]),
            &registry(),
            &open_sky(),
        );
        let flow_top: Vec<_> = flow
            .transparent
            .vertices
            .iter()
            .filter(|v| v.normal() == 2)
            .collect();
        let flow_height = fluid_surface(3);
        for v in &flow_top {
            assert!((v.position[1] - (8.0 + flow_height)).abs() < 1e-5);
        }
        assert!(flow_height < source_height);
    }

    #[test]
    fn side_faces_of_a_partial_cell_reach_only_to_the_surface() {
        let mesh = mesh_section(
            BlockPos::new(0, 0, 0),
            &padded_with_cells(&[(8, 8, 8, pack_cell(WATER, 5))]),
            &registry(),
            &open_sky(),
        );
        let surface = fluid_surface(5);
        // Every transparent vertex tops out at the surface: no corner of the
        // side faces climbs back up to the full cell.
        for v in &mesh.transparent.vertices {
            assert!(
                v.position[1] <= 8.0 + surface + 1e-5,
                "vertex at {} pokes above the surface",
                v.position[1]
            );
        }
    }

    #[test]
    fn neighbouring_levels_connect_without_a_gap() {
        // Water at level 1 (higher surface) beside water at level 3: the
        // higher cell fills the seam down to the lower surface.
        let cells = [
            (8, 8, 8, pack_cell(WATER, 1)),
            (9, 8, 8, pack_cell(WATER, 3)),
        ];
        let mesh = mesh_section(
            BlockPos::new(0, 0, 0),
            &padded_with_cells(&cells),
            &registry(),
            &open_sky(),
        );
        let (h1, h3) = (fluid_surface(1), fluid_surface(3));
        // The seam plane sits at x=9; only the higher cell draws it.
        let seam: Vec<_> = mesh
            .transparent
            .vertices
            .iter()
            .filter(|v| v.normal() == 0 && (v.position[0] - 9.0).abs() < 1e-5)
            .collect();
        assert_eq!(seam.len(), 4, "one filler quad on the seam plane");
        for v in &seam {
            assert!(
                v.position[1] >= 8.0 + h3 - 1e-5 && v.position[1] <= 8.0 + h1 + 1e-5,
                "filler spans the two surfaces, got {}",
                v.position[1]
            );
        }
        let tops = seam.iter().map(|v| v.position[1]).fold(f32::MIN, f32::max);
        let bottoms = seam.iter().map(|v| v.position[1]).fold(f32::MAX, f32::min);
        assert!((tops - (8.0 + h1)).abs() < 1e-5, "reaches the higher surface");
        assert!((bottoms - (8.0 + h3)).abs() < 1e-5, "down to the lower one");
    }

    #[test]
    fn stacked_water_runs_full_height_between_levels() {
        // Water over water: the lower cell's surface is swallowed by the
        // column above, so no horizontal seam is meshed.
        let cells = [
            (8, 8, 8, pack_cell(WATER, 0)),
            (8, 9, 8, pack_cell(WATER, 3)),
        ];
        let mesh = mesh_section(
            BlockPos::new(0, 0, 0),
            &padded_with_cells(&cells),
            &registry(),
            &open_sky(),
        );
        let has_horizontal_seam = mesh
            .transparent
            .vertices
            .iter()
            .any(|v| v.normal() == 2 && (v.position[1] - 9.0).abs() < 1e-5);
        assert!(
            !has_horizontal_seam,
            "no top face at y=9 between stacked water"
        );
    }
}