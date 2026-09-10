//! glTF import: turning an arbitrary mesh into voxel boxes the mesher
//! understands (plan C1).
//!
//! The renderer only draws [`BlockModel::Boxes`], so an imported model is
//! voxelised: its surface is sampled into a small grid (8 per block side),
//! and the occupied voxels are merged into as few boxes as a greedy per-layer
//! pass manages. Curves become stairs of small boxes - at block scale that
//! reads correctly, and the whole existing pipeline (meshing, shadows,
//! lighting) keeps working untouched.

use crate::block::{BlockBox, BlockModel, TileId, FACE_COUNT};
use glam::Vec3;
use gltf::{buffer::Source, Gltf};
use thiserror::Error;

/// How many boxes an imported model may produce before it is rejected.
///
/// Every box is real geometry in every section it touches; a model that
/// needs more than this is too detailed for a block and should be simplified
/// on the authoring side.
pub const MAX_BOXES: usize = 96;

#[derive(Debug, Error)]
pub enum GltfImportError {
    #[error("not a valid glTF document: {0}")]
    Parse(String),
    #[error("the document has no mesh primitives")]
    Empty,
    #[error("glTF buffers must be embedded (GLB binary chunk or a base64 data URI), not external files")]
    NoData,
    #[error("the mesh produces more than {MAX_BOXES} boxes; simplify the model")]
    TooManyBoxes,
}

/// Voxelize the first mesh of a glTF/GLB document into boxes covering
/// `resolution`^3 voxels per block, all textured with `tile`.
pub fn voxelize(
    data: &[u8],
    resolution: u32,
    tile: TileId,
    max_boxes: usize,
) -> Result<BlockModel, GltfImportError> {
    let resolution = resolution.clamp(2, 16);
    let gltf = Gltf::from_slice(data).map_err(|e| GltfImportError::Parse(e.to_string()))?;
    let blob = gltf.blob.clone();
    let document = &gltf.document;

    // Materialize every buffer's bytes up front: the GLB binary chunk is
    // borrowed, external file references are refused so an imported asset
    // stays self-contained.
    let buffer_bytes: Vec<Option<Vec<u8>>> = document
        .buffers()
        .map(|buffer| match buffer.source() {
            Source::Bin => blob.clone(),
            Source::Uri(_) => None,
        })
        .collect();

    // Collect world-space triangles from every primitive.
    let mut triangles: Vec<[Vec3; 3]> = Vec::new();
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for mesh in document.meshes() {
        for primitive in mesh.primitives() {
            let reader = primitive.reader(|buffer| {
                buffer_bytes
                    .get(buffer.index())
                    .and_then(|data| data.as_deref())
            });
            let Some(positions) = reader
                .read_positions()
                .map(|iter| iter.map(Vec3::from).collect::<Vec<_>>())
            else {
                continue;
            };
            if positions.is_empty() {
                continue;
            }
            for p in &positions {
                min = min.min(*p);
                max = max.max(*p);
            }
            let indices: Vec<u32> = reader
                .read_indices()
                .map(|read| read.into_u32().collect())
                .unwrap_or_else(|| (0..positions.len() as u32).collect());
            for tri in indices.chunks_exact(3) {
                triangles.push([
                    positions[tri[0] as usize],
                    positions[tri[1] as usize],
                    positions[tri[2] as usize],
                ]);
            }
        }
    }
    if triangles.is_empty() {
        return Err(GltfImportError::Empty);
    }
    let extent = (max - min).max(Vec3::splat(1e-6));
    let scale = resolution as f32 / extent.max_element();

    // Sample the surface into the voxel grid: each triangle is subdivided
    // finely enough that no voxel-sized hole can slip between samples.
    let res = resolution as i32;
    let mut occupied = vec![false; (res * res * res) as usize];
    for [a, b, c] in &triangles {
        let a = (*a - min) * scale;
        let b = (*b - min) * scale;
        let c = (*c - min) * scale;
        let longest = (b - a).length().max((c - b).length()).max((a - c).length());
        let steps = (longest * 2.0).ceil().max(1.0) as i32;
        for i in 0..=steps {
            for j in 0..=steps - i {
                let (u, w) = (i as f32 / steps as f32, j as f32 / steps as f32);
                let p = a + (b - a) * u + (c - a) * w;
                // Samples sit exactly on the surface, so the far faces of the
                // bounding box land on index == res: clamp them into the last
                // voxel layer instead of dropping the whole face.
                let clamp = |v: f32| (v as i32).clamp(0, res - 1);
                let (vx, vy, vz) = (clamp(p.x), clamp(p.y), clamp(p.z));
                occupied[(vy * res * res + vz * res + vx) as usize] = true;
            }
        }
    }

    // Greedy merge: per horizontal layer, grow rectangles right then back.
    let mut boxes = Vec::new();
    let inv = 1.0 / resolution as f32;
    for layer in 0..res {
        let mut used = vec![false; (res * res) as usize];
        let at = |x: i32, z: i32| occupied[(layer * res * res + z * res + x) as usize];
        let taken = |x: i32, z: i32, used: &Vec<bool>| used[(z * res + x) as usize];
        for z0 in 0..res {
            for x0 in 0..res {
                if !at(x0, z0) || taken(x0, z0, &used) {
                    continue;
                }
                let mut width = 1;
                while x0 + width < res && at(x0 + width, z0) && !taken(x0 + width, z0, &used) {
                    width += 1;
                }
                let mut depth = 1;
                'grow: while z0 + depth < res {
                    for dx in 0..width {
                        if !at(x0 + dx, z0 + depth) || taken(x0 + dx, z0 + depth, &used) {
                            break 'grow;
                        }
                    }
                    depth += 1;
                }
                for dz in 0..depth {
                    for dx in 0..width {
                        used[((z0 + dz) * res + x0 + dx) as usize] = true;
                    }
                }
                boxes.push((
                    BlockBox::new(
                        [x0 as f32 * inv, layer as f32 * inv, z0 as f32 * inv],
                        [
                            (x0 + width) as f32 * inv,
                            (layer + 1) as f32 * inv,
                            (z0 + depth) as f32 * inv,
                        ],
                    ),
                    [Some(tile); FACE_COUNT],
                ));
                if boxes.len() > max_boxes {
                    return Err(GltfImportError::TooManyBoxes);
                }
            }
        }
    }
    Ok(BlockModel::Boxes(boxes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal binary GLB with a unit cube mesh, built in-place: 8 corner
    /// positions and 36 indices.
    fn cube_glb() -> Vec<u8> {
        let positions: [f32; 24] = [
            0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0,
            1.0, 1.0, 1.0, 1.0, 0.0, 1.0, 1.0,
        ];
        let indices: [u16; 36] = [
            // -z face, +x face, +z face, -x face, +y face, -y face
            0, 2, 1, 0, 3, 2, 1, 2, 6, 1, 6, 5, 4, 5, 6, 4, 6, 7, 4, 7, 3, 4, 3, 0, 3, 7, 6, 3,
            6, 2, 4, 0, 1, 4, 1, 5,
        ];
        let mut bin = Vec::new();
        for v in positions {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        for v in indices {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],
            "accessors":[
            {{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}},
            {{"bufferView":1,"componentType":5123,"count":36,"type":"SCALAR"}}],
            "bufferViews":[
            {{"buffer":0,"byteOffset":0,"byteLength":96}},
            {{"buffer":0,"byteOffset":96,"byteLength":72}}],
            "buffers":[{{"byteLength":168}}]}}"#
        );
        build_glb(json.as_bytes(), &bin)
    }

    /// GLB container: 12-byte header, then the JSON chunk (space padded) and
    /// the BIN chunk (zero padded), each with an 8-byte chunk header.
    fn build_glb(json: &[u8], bin: &[u8]) -> Vec<u8> {
        let json_len = json.len().next_multiple_of(4);
        let bin_len = bin.len().next_multiple_of(4);
        let total = 12 + 8 + json_len + 8 + bin_len;
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_len as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(json);
        out.resize(12 + 8 + json_len, b' ');
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        let before = out.len();
        out.extend_from_slice(bin);
        out.resize(before + bin_len, 0);
        out
    }

    #[test]
    fn a_cube_model_becomes_boxes_covering_the_block() {
        let model = voxelize(&cube_glb(), 8, 3, MAX_BOXES).expect("imports");
        let BlockModel::Boxes(boxes) = &model else {
            panic!("expected boxes");
        };
        assert!(!boxes.is_empty());
        // The union of the boxes fills the whole unit cube: nothing outside
        // it, and every axis reaches both ends.
        let mut lo = [f32::MAX; 3];
        let mut hi = [0.0f32; 3];
        let mut volume = 0.0;
        for (box_, tiles) in boxes {
            for axis in 0..3 {
                lo[axis] = lo[axis].min(box_.from[axis]);
                hi[axis] = hi[axis].max(box_.to[axis]);
            }
            volume += box_.volume();
            assert!(tiles.iter().all(|t| *t == Some(3)), "all faces use the tile");
        }
        for axis in 0..3 {
            assert!(lo[axis] < 0.13, "min {lo:?}");
            assert!(hi[axis] > 0.87, "max {hi:?}");
        }
        // Surface sampling gives a hollow shell: (8^3 - 6^3) / 8^3 of the
        // block. Invisible from outside, and interior faces are never meshed.
        assert!(
            (0.5..0.65).contains(&volume),
            "expected the hollow shell share, got {volume}"
        );
        // A hollow shell breaks into per-layer rings: each of the 8 layers
        // is one frame of 4 side boxes (the greedy pass merges each wall).
        assert!(
            boxes.len() <= 40,
            "a shell cube should stay in the dozens, got {}",
            boxes.len()
        );
    }

    #[test]
    fn an_over_detailed_model_is_rejected_by_the_box_cap() {
        assert!(matches!(
            voxelize(&cube_glb(), 16, 0, 1),
            Err(GltfImportError::TooManyBoxes)
        ));
    }

    #[test]
    fn garbage_is_reported_not_panicked() {
        assert!(matches!(
            voxelize(b"not gltf at all", 8, 0, MAX_BOXES),
            Err(GltfImportError::Parse(_))
        ));
    }
}
