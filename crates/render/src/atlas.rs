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
pub const TILE_PLANKS: u32 = 7;
pub const TILE_WATER: u32 = 8;
pub const TILE_TALL_GRASS: u32 = 9;
pub const TILE_LOG: u32 = 10;
pub const TILE_LOG_TOP: u32 = 11;
pub const TILE_LEAVES: u32 = 12;
pub const TILE_GLOWSTONE: u32 = 13;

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
    put_tile(&mut atlas, TILE_PLANKS, [156, 110, 64], 20, |x, _, color| {
        if x % 5 == 0 {
            *color = [104, 70, 38];
        }
    });
    put_tile(&mut atlas, TILE_WATER, [46, 88, 168], 14, |x, y, color| {
        let wave = (x.wrapping_mul(3) ^ y.wrapping_mul(5)) % 7;
        if wave == 0 {
            *color = [86, 132, 208];
        }
    });
    put_tile_transparent(&mut atlas, TILE_TALL_GRASS, |x, y| {
        let blade = match x {
            1..=3 => y >= 6,
            6..=8 => y >= 3,
            11..=13 => y >= 8,
            _ => false,
        } || (x == 5 && y >= 9)
            || (x == 9 && y >= 5);
        if blade {
            (
                [
                    96 + (speckle_hash(x, y, TILE_TALL_GRASS) % 40) as u8,
                    152,
                    64,
                ],
                255u8,
            )
        } else {
            ([0, 0, 0], 0u8)
        }
    });
    put_tile(&mut atlas, TILE_LOG, [104, 74, 42], 22, |x, _, color| {
        if x == 0 || x == 7 || x == 12 {
            *color = [78, 52, 28];
        }
    });
    put_tile(&mut atlas, TILE_LOG_TOP, [166, 124, 76], 16, |x, y, color| {
        let dx = (x as i32 - 7).abs();
        let dy = (y as i32 - 7).abs();
        if dx.max(dy) % 3 == 0 {
            *color = [120, 84, 48];
        }
    });
    put_tile_transparent(&mut atlas, TILE_LEAVES, |x, y| {
        let hole = (speckle_hash(x, y, TILE_LEAVES) % 9) < 2;
        if hole {
            ([0, 0, 0], 0u8)
        } else {
            (
                [
                    52 + (speckle_hash(x, y, TILE_LEAVES + 7) % 36) as u8,
                    118 + (speckle_hash(x, y + 3, TILE_LEAVES) % 30) as u8,
                    46,
                ],
                255u8,
            )
        }
    });
    put_tile(&mut atlas, TILE_GLOWSTONE, [214, 186, 108], 22, |x, y, color| {
        let cell = speckle_hash(x / 4, y / 4, TILE_GLOWSTONE) % 5;
        if cell < 2 {
            *color = [255, 238, 176];
        } else if (x + y) % 7 == 0 {
            *color = [176, 140, 74];
        }
    });
    for tile in 14..(ATLAS_TILES * ATLAS_TILES) {
        put_tile(&mut atlas, tile, [255, 0, 255], 0, |x, y, color| {
            if (x / 4 + y / 4) % 2 == 0 {
                *color = [0, 0, 0];
            }
        });
    }
    atlas
}

fn put_tile_transparent(
    atlas: &mut Vec<u8>,
    tile: u32,
    paint: impl Fn(u32, u32) -> ([u8; 3], u8),
) {
    let tile_offset_x = (tile % ATLAS_TILES) * TILE_PX;
    let tile_offset_y = (tile / ATLAS_TILES) * TILE_PX;
    for y in 0..TILE_PX {
        for x in 0..TILE_PX {
            let (color, alpha) = paint(x, y);
            let atlas_x = tile_offset_x + x;
            let atlas_y = tile_offset_y + y;
            let index = ((atlas_y * ATLAS_PX + atlas_x) * 4) as usize;
            atlas[index..index + 3].copy_from_slice(&color);
            atlas[index + 3] = alpha;
        }
    }
}

/// Decode an atlas PNG. Only the exact atlas dimensions are accepted so the
/// fixed UV math in the mesher stays valid; returns RGBA8 bytes.
pub fn decode_atlas_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let decoded = reader.decode().ok()?;
    if decoded.width() != ATLAS_PX || decoded.height() != ATLAS_PX {
        tracing::warn!(
            got = ?(decoded.width(), decoded.height()),
            expected = ?(ATLAS_PX, ATLAS_PX),
            "atlas image has the wrong size"
        );
        return None;
    }
    Some(decoded.to_rgba8().into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_channels_are_valid() {
        let atlas = placeholder_atlas();
        assert_eq!(atlas.len(), (ATLAS_PX * ATLAS_PX * 4) as usize);
        for (index, byte) in atlas.iter().enumerate() {
            if index % 4 == 3 {
                assert!(
                    *byte == 255 || *byte == 0,
                    "alpha must be binary, got {byte} at {index}"
                );
            }
        }
        let tall_grass_origin = ((TILE_TALL_GRASS % ATLAS_TILES)
            * TILE_PX
            * 4
            + (TILE_TALL_GRASS / ATLAS_TILES) * TILE_PX * ATLAS_PX * 4) as usize;
        assert_eq!(atlas[tall_grass_origin + 3], 0, "cutout tile has holes");
    }

    #[test]
    fn atlas_png_round_trip() {
        let original = placeholder_atlas();
        let mut png = Vec::new();
        image::RgbaImage::from_raw(ATLAS_PX, ATLAS_PX, original.clone())
            .expect("atlas fits")
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png encode");
        let decoded = decode_atlas_png(&png).expect("atlas png decodes");
        assert_eq!(decoded, original);
        assert!(decode_atlas_png(b"not a png").is_none());
    }
}
