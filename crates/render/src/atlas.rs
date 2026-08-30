use lympha_mesh::ATLAS_TILES;

pub const TILE_PX: u32 = 16;
pub const ATLAS_PX: u32 = TILE_PX * ATLAS_TILES;

pub const TILE_GRASS_TOP: u32 = 0;
pub const TILE_GRASS_SIDE: u32 = 1;
pub const TILE_DIRT: u32 = 2;
pub const TILE_STONE: u32 = 3;
pub const TILE_SAND: u32 = 4;
pub const TILE_SNOW: u32 = 5;
pub const TILE_BEDROCK: u32 = 6;

fn speckle_hash(x: u32, y: u32, tile: u32) -> u32 {
    let mut h = x.wrapping_mul(374761393) ^ y.wrapping_mul(668265263) ^ tile.wrapping_mul(974634211);
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^ (h >> 16)
}

fn put_tile(atlas: &mut Vec<u8>, tile: u32, base: [u8; 3], variance: i32, paint: impl Fn(u32, u32, &mut [u8; 3])) {
    let tile_offset_x = (tile % ATLAS_TILES) * TILE_PX;
    let tile_offset_y = (tile / ATLAS_TILES) * TILE_PX;
    for y in 0..TILE_PX {
        for x in 0..TILE_PX {
            let mut color = base;
            let noise = (speckle_hash(x, y, tile) % 2) as i32;
            let delta = noise * variance - variance / 2;
            for channel in &mut color {
                *channel = (*channel as i32 + delta).clamp(0, 255) as u8;
            }
            paint(x, y, &mut color);
            let atlas_x = tile_offset_x + x;
            let atlas_y = tile_offset_y + y;
            let index = ((atlas_y * ATLAS_PX + atlas_x) * 4) as usize;
            atlas[index..index + 3].copy_from_slice(&color);
            atlas[index + 3] = 255;
        }
    }
}

pub fn placeholder_atlas() -> Vec<u8> {
    let mut atlas = vec![0u8; (ATLAS_PX * ATLAS_PX * 4) as usize];
    put_tile(&mut atlas, TILE_GRASS_TOP, [88, 141, 61], 28, |_, _, _| {});
    put_tile(&mut atlas, TILE_GRASS_SIDE, [134, 96, 67], 26, |x, y, color| {
        let edge = 3 + (speckle_hash(x, 31, TILE_GRASS_SIDE) % 2) as u32;
        if y < edge {
            *color = [
                (88 + (speckle_hash(x, y, TILE_GRASS_TOP) % 24)) as u8,
                141,
                61,
            ];
        }
    });
    put_tile(&mut atlas, TILE_DIRT, [134, 96, 67], 26, |_, _, _| {});
    put_tile(&mut atlas, TILE_STONE, [127, 127, 130], 22, |_, _, _| {});
    put_tile(&mut atlas, TILE_SAND, [219, 205, 158], 18, |_, _, _| {});
    put_tile(&mut atlas, TILE_SNOW, [238, 242, 247], 10, |_, _, _| {});
    put_tile(&mut atlas, TILE_BEDROCK, [58, 58, 63], 46, |_, _, _| {});
    for tile in 7..(ATLAS_TILES * ATLAS_TILES) {
        put_tile(&mut atlas, tile, [255, 0, 255], 0, |x, y, color| {
            if (x / 4 + y / 4) % 2 == 0 {
                *color = [0, 0, 0];
            }
        });
    }
    atlas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_has_full_opaque_coverage() {
        let atlas = placeholder_atlas();
        assert_eq!(atlas.len(), (ATLAS_PX * ATLAS_PX * 4) as usize);
        for (index, byte) in atlas.iter().enumerate() {
            if index % 4 == 3 {
                assert_eq!(*byte, 255);
            }
        }
    }
}
