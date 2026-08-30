use lympha_world::block::{BlockId, BlockRegistry, Face, FACE_COUNT};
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
    pub light: f32,
}

#[derive(Default)]
pub struct SectionMesh {
    pub vertices: Vec<BlockVertex>,
    pub indices: Vec<u32>,
}

impl SectionMesh {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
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
                for face in Face::ALL {
                    let normal = face.normal();
                    let neighbor =
                        BlockId(blocks[padded_index(x + normal[0], y + normal[1], z + normal[2])]);
                    if registry.is_opaque(neighbor) {
                        continue;
                    }
                    emit_face(&mut mesh, origin, blocks, registry, x, y, z, block, face);
                }
            }
        }
    }
    mesh
}

#[allow(clippy::too_many_arguments)]
fn emit_face(
    mesh: &mut SectionMesh,
    origin: BlockPos,
    blocks: &PaddedBlocks,
    registry: &BlockRegistry,
    x: i32,
    y: i32,
    z: i32,
    block: BlockId,
    face: Face,
) {
    let tile = registry.texture(block, face);
    let tile_u = (tile % ATLAS_TILES as u8) as f32;
    let tile_v = (tile / ATLAS_TILES as u8) as f32;
    let inv_tiles = 1.0 / ATLAS_TILES as f32;
    let normal = face.normal();
    let (t1, t2) = tangent_axes(face);
    let base_x = x + normal[0];
    let base_y = y + normal[1];
    let base_z = z + normal[2];
    let base_vertex = mesh.vertices.len() as u32;
    let mut ao = [0u8; 4];
    for corner in 0..4usize {
        let corner_offset = CORNERS[face as usize][corner];
        let mut d1 = [0i32; 3];
        d1[t1] = corner_offset[t1] as i32 * 2 - 1;
        let mut d2 = [0i32; 3];
        d2[t2] = corner_offset[t2] as i32 * 2 - 1;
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
        let level = if side1 && side2 {
            0
        } else {
            3 - (side1 as u8 + side2 as u8 + corner_solid as u8)
        };
        ao[corner] = level;
        let uv = FACE_UVS[face as usize][corner];
        mesh.vertices.push(BlockVertex {
            position: [
                (origin.x + x) as f32 + corner_offset[0],
                (origin.y + y) as f32 + corner_offset[1],
                (origin.z + z) as f32 + corner_offset[2],
            ],
            uv: [(tile_u + uv[0]) * inv_tiles, (tile_v + uv[1]) * inv_tiles],
            light: FACE_SHADE[face as usize] * AO_LEVELS[level as usize],
        });
    }
    if ao[0] + ao[2] > ao[1] + ao[3] {
        mesh.indices.extend_from_slice(&[
            base_vertex + 1,
            base_vertex + 2,
            base_vertex + 3,
            base_vertex + 1,
            base_vertex + 3,
            base_vertex,
        ]);
    } else {
        mesh.indices.extend_from_slice(&[
            base_vertex,
            base_vertex + 1,
            base_vertex + 2,
            base_vertex,
            base_vertex + 2,
            base_vertex + 3,
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lympha_world::block::BlockRegistry;

    const SIZE: i32 = SECTION_SIZE;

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
        assert_eq!(mesh.vertices.len(), 24);
        assert_eq!(mesh.indices.len(), 36);
        assert!(!mesh.is_empty());
    }

    #[test]
    fn adjacent_blocks_cull_shared_faces() {
        let mesh = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, 1), (9, 8, 8, 1)]),
            &registry(),
        );
        assert_eq!(mesh.vertices.len(), 40);
        assert_eq!(mesh.indices.len(), 60);
    }

    #[test]
    fn solid_cube_emits_only_boundary_faces() {
        let mut blocks = Vec::new();
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    blocks.push((8 + dx, 8 + dy, 8 + dz, 1));
                }
            }
        }
        let mesh = mesh_section(BlockPos::default(), &padded_with(&blocks), &registry());
        assert_eq!(mesh.vertices.len(), 54 * 4);
        assert_eq!(mesh.indices.len(), 54 * 6);
    }

    #[test]
    fn interior_faces_are_never_emitted() {
        let mut full = Vec::new();
        let mut shell = Vec::new();
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    full.push((8 + dx, 8 + dy, 8 + dz, 1));
                    if (dx, dy, dz) != (0, 0, 0) {
                        shell.push((8 + dx, 8 + dy, 8 + dz, 1));
                    }
                }
            }
        }
        let with_center = mesh_section(BlockPos::default(), &padded_with(&full), &registry());
        let without_center = mesh_section(BlockPos::default(), &padded_with(&shell), &registry());
        assert_eq!(with_center.vertices.len(), 54 * 4);
        assert_eq!(without_center.vertices.len(), 60 * 4);
    }

    #[test]
    fn ambient_occlusion_darkens_corners() {
        let mesh = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, 3), (9, 9, 9, 3)]),
            &registry(),
        );
        let top_face_quad: Vec<[f32; 3]> = mesh
            .vertices
            .chunks(4)
            .find(|quad| {
                quad.iter().all(|v| {
                    v.position[1] == 9.0
                        && (8.0..=9.0).contains(&v.position[0])
                        && (8.0..=9.0).contains(&v.position[2])
                }) && quad.iter().any(|v| v.position == [8.0, 9.0, 8.0])
            })
            .expect("top face quad not found")
            .iter()
            .map(|v| v.position)
            .collect();
        assert_eq!(top_face_quad.len(), 4);
        let lights: Vec<f32> = mesh
            .vertices
            .chunks(4)
            .flat_map(|quad| quad.iter().map(|v| v.light))
            .collect();
        assert!(
            lights.iter().any(|l| (*l - 0.87).abs() < 1e-6),
            "expected an AO-darkened corner (light 0.87), lights: {lights:?}"
        );
    }

    #[test]
    fn all_uvs_stay_inside_atlas() {
        let mesh = mesh_section(
            BlockPos::default(),
            &padded_with(&[(8, 8, 8, 3)]),
            &registry(),
        );
        for vertex in &mesh.vertices {
            assert!((0.0..=1.0).contains(&vertex.uv[0]));
            assert!((0.0..=1.0).contains(&vertex.uv[1]));
        }
        let _ = SIZE;
    }
}
