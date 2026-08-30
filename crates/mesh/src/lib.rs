use lympha_world::block::{BlockBox, BlockId, BlockModel, BlockRegistry, Face, RenderLayer, FACE_COUNT};
use lympha_world::{BlockPos, SECTION_SIZE};

pub const ATLAS_TILES: u32 = 4;
pub const PADDED_SIZE: usize = 18 * 18 * 18;

pub type PaddedBlocks = Box<[u16; PADDED_SIZE]>;

#[inline]
pub fn padded_index(x: i32, y: i32, z: i32) -> usize {
    ((y + 1) as usize) * 324 + ((z + 1) as usize) * 18 + (x + 1) as usize
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BlockVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub ao: f32,
    pub shade: f32,
    pub emissive: f32,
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
        shade: f32,
        emissive: f32,
        flip: bool,
    ) {
        let base = self.vertices.len() as u32;
        for corner in 0..4 {
            self.vertices.push(BlockVertex {
                position: corners[corner],
                uv: uvs[corner],
                ao: ao[corner],
                shade,
                emissive,
            });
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
            self.indices.extend_from_slice(&[
                base,
                base + 1,
                base + 2,
                base,
                base + 2,
                base + 3,
            ]);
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
    [[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0, 1.0], [1.0, 0.0, 1.0]],
    [[0.0, 0.0, 1.0], [0.0, 1.0, 1.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.0]],
    [[0.0, 1.0, 0.0], [0.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, 1.0, 0.0]],
    [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]],
    [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 1.0, 1.0], [0.0, 1.0, 1.0]],
    [[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]],
];

const FACE_UVS: [[[f32; 2]; 4]; FACE_COUNT] = [
    [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
    [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
    [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
    [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
    [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
    [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
];

const FACE_SHADE: [f32; FACE_COUNT] = [0.72, 0.72, 1.0, 0.5, 0.84, 0.84];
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
) -> SectionMesh {
    let mut mesh = SectionMesh::default();
    for y in 0..SECTION_SIZE {
        for z in 0..SECTION_SIZE {
            for x in 0..SECTION_SIZE {
                let block = BlockId(blocks[padded_index(x, y, z)]);
                if block.is_air() {
                    continue;
                }
                let def = registry.def(block);
                match &def.model {
                    BlockModel::Cube => {
                        for face in Face::ALL {
                            let normal = face.normal();
                            let neighbor = BlockId(
                                blocks[padded_index(
                                    x + normal[0],
                                    y + normal[1],
                                    z + normal[2],
                                )],
                            );
                            if neighbor == block || registry.is_opaque(neighbor) {
                                continue;
                            }
                            emit_cube_face(
                                &mut mesh, origin, blocks, registry,
                                x, y, z, block, face, def.render_layer == RenderLayer::Transparent,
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
                                let neighbor = BlockId(
                                    blocks[padded_index(
                                        x + normal[0],
                                        y + normal[1],
                                        z + normal[2],
                                    )],
                                );
                                let (flush, full_span) =
                                    face_flush_info(element, face);
                                let culled = (flush && full_span && neighbor == block)
                                    || (flush
                                        && full_span
                                        && registry.is_opaque(neighbor));
                                if culled {
                                    continue;
                                }
                            emit_element_face(
                                &mut mesh, origin,
                                x, y, z, block, element, face, tile,
                                    flush && full_span, blocks, registry,
                                    def.render_layer == RenderLayer::Transparent,
                                );
                            }
                        }
                    }
                    BlockModel::Cross(tile) => {
                        emit_cross(&mut mesh, origin, x, y, z, *tile, registry.def(block).emissive);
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

#[allow(clippy::too_many_arguments)]
fn emit_cube_face(
    mesh: &mut SectionMesh,
    origin: BlockPos,
    blocks: &PaddedBlocks,
    registry: &BlockRegistry,
    x: i32,
    y: i32,
    z: i32,
    block: BlockId,
    face: Face,
    transparent: bool,
) {
    let tile = registry.texture(block, face);
    emit_face_generic(
        mesh, origin, blocks, registry,
        x, y, z, block, face, tile, transparent,
        true,
        |corner, axis| CORNERS[face as usize][corner][axis],
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_element_face(
    mesh: &mut SectionMesh,
    origin: BlockPos,
    x: i32,
    y: i32,
    z: i32,
    block: BlockId,
    element: &BlockBox,
    face: Face,
    tile: lympha_world::block::TileId,
    ao_enabled: bool,
    blocks: &PaddedBlocks,
    registry: &BlockRegistry,
    transparent: bool,
) {
    emit_face_generic(
        mesh, origin, blocks, registry,
        x, y, z, block, face, tile, transparent,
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
    if ao_enabled {
        for corner in 0..4usize {
            let corner_offset_i = CORNERS[face as usize][corner];
            let mut d1 = [0i32; 3];
            d1[t1] = corner_offset_i[t1] as i32 * 2 - 1;
            let mut d2 = [0i32; 3];
            d2[t2] = corner_offset_i[t2] as i32 * 2 - 1;
            let side1 = registry.is_opaque(BlockId(
                blocks[padded_index(base_x + d1[0], base_y + d1[1], base_z + d1[2])],
            ));
            let side2 = registry.is_opaque(BlockId(
                blocks[padded_index(base_x + d2[0], base_y + d2[1], base_z + d2[2])],
            ));
            let corner_solid = registry.is_opaque(BlockId(blocks[padded_index(
                base_x + d1[0] + d2[0],
                base_y + d1[1] + d2[1],
                base_z + d1[2] + d2[2],
            )]));
            ao[corner] = if side1 && side2 {
                0
            } else {
                3 - (side1 as u8 + side2 as u8 + corner_solid as u8)
            };
            ao_factors[corner] = AO_LEVELS[ao[corner] as usize];
        }
    }
    let shade = FACE_SHADE[face as usize];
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
    bucket.push_quad(corners, uvs, ao_factors, shade, emissive, flip);
}

#[allow(clippy::too_many_arguments)]
fn emit_cross(
    mesh: &mut SectionMesh,
    origin: BlockPos,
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
    let light = 0.95;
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
        let lights = [light; 4];
        mesh.opaque.push_quad(front, uvs, lights, 0.95, emissive, false);
        let back = [front[1], front[0], front[3], front[2]];
        let uvs_back = [uvs[1], uvs[0], uvs[3], uvs[2]];
        mesh.opaque.push_quad(back, uvs_back, lights, 0.95, emissive, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lympha_world::block::{BlockRegistry, RenderLayer};

    const WATER: u16 = 7;
    const SLAB: u16 = 8;
    const FENCE: u16 = 9;
    const GRASS_PLANT: u16 = 10;

    fn registry() -> BlockRegistry {
        BlockRegistry::builtin()
    }

    fn padded_with(blocks: &[(i32, i32, i32, u16)]) -> PaddedBlocks {
        let mut padded: PaddedBlocks = Box::new([0u16; PADDED_SIZE]);
        for &(x, y, z, block) in blocks {
            padded[padded_index(x, y, z)] = block;
        }
        padded
    }

    #[test]
    fn lone_block_emits_six_faces() {
        let mesh = mesh_section(
            BlockPos::new(100, 0, 100),
            &padded_with(&[(8, 8, 8, 1)]),
            &registry(),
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
        );
        assert_eq!(floating.opaque.indices.len() / 6, 6);

        let on_ground = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, SLAB), (8, 7, 8, 1)]),
            &registry(),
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
}
