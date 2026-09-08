//! The block texture atlas: a grid of square tiles, generated procedurally and
//! shipped as a PNG.
//!
//! Tiles are laid out left to right, top to bottom, indexed by [`lympha_world::block::TileId`].
//! Everything is drawn from tileable value noise so a wall of one material never
//! shows a repeat seam, and every tile is authored in this file rather than
//! painted by hand - regenerate `assets/textures/atlas.png` with
//! `cargo run -p lympha-render --example dump_atlas`.

use lympha_mesh::ATLAS_TILES;

/// Side of one tile in pixels.
pub const TILE_PX: u32 = 32;
/// Side of the whole atlas in pixels.
pub const ATLAS_PX: u32 = TILE_PX * ATLAS_TILES;
/// Mip levels the renderer uploads, the full-size level included.
///
/// Four levels take a 32 pixel tile down to 4. Stopping there keeps every level
/// an even number of pixels, which is what guarantees a 2x2 box filter never
/// straddles two tiles and bleeds one material into its neighbour.
pub const MIP_LEVELS: u32 = 4;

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
pub const TILE_GRAVEL: u32 = 14;
pub const TILE_CLAY: u32 = 15;
pub const TILE_SANDSTONE_TOP: u32 = 16;
pub const TILE_SANDSTONE_SIDE: u32 = 17;
pub const TILE_COBBLESTONE: u32 = 18;
pub const TILE_MOSSY_COBBLESTONE: u32 = 19;
pub const TILE_STONE_BRICKS: u32 = 20;
pub const TILE_BRICKS: u32 = 21;
pub const TILE_GRANITE: u32 = 22;
pub const TILE_BASALT: u32 = 23;
pub const TILE_OBSIDIAN: u32 = 24;
pub const TILE_COAL_ORE: u32 = 25;
pub const TILE_IRON_ORE: u32 = 26;
pub const TILE_GOLD_ORE: u32 = 27;
pub const TILE_GLASS: u32 = 28;
pub const TILE_ICE: u32 = 29;
pub const TILE_BIRCH_LOG: u32 = 30;
pub const TILE_BIRCH_LOG_TOP: u32 = 31;
pub const TILE_BIRCH_LEAVES: u32 = 32;
pub const TILE_SPRUCE_LOG: u32 = 33;
pub const TILE_SPRUCE_LOG_TOP: u32 = 34;
pub const TILE_SPRUCE_LEAVES: u32 = 35;
pub const TILE_CACTUS_SIDE: u32 = 36;
pub const TILE_CACTUS_TOP: u32 = 37;
pub const TILE_DEAD_BUSH: u32 = 38;
pub const TILE_FLOWER_RED: u32 = 39;
pub const TILE_FLOWER_YELLOW: u32 = 40;
pub const TILE_MUSHROOM_RED: u32 = 41;
pub const TILE_MUSHROOM_BROWN: u32 = 42;
pub const TILE_TORCH: u32 = 43;
/// First tile index with no material behind it yet.
const FIRST_UNUSED_TILE: u32 = 44;

// ---------------------------------------------------------------- noise

fn hash(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32)
        .wrapping_mul(374761393)
        ^ (y as u32).wrapping_mul(668265263)
        ^ seed.wrapping_mul(974634211);
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^ (h >> 16)
}

fn hash01(x: i32, y: i32, seed: u32) -> f32 {
    hash(x, y, seed) as f32 / u32::MAX as f32
}

fn smootherstep(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Value noise on a lattice that wraps at `period`.
///
/// Wrapping is the whole point: block faces tile against each other, and noise
/// that does not wrap puts a visible seam on every block edge.
fn noise(u: f32, v: f32, period: i32, seed: u32) -> f32 {
    let x = u * period as f32;
    let y = v * period as f32;
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = smootherstep(x - x0 as f32);
    let fy = smootherstep(y - y0 as f32);
    let at = |ix: i32, iy: i32| hash01(ix.rem_euclid(period), iy.rem_euclid(period), seed);
    let top = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * fx;
    let bottom = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * fx;
    top + (bottom - top) * fy
}

/// Several octaves of [`noise`], normalised back to 0..1.
fn fbm(u: f32, v: f32, period: i32, octaves: u32, seed: u32) -> f32 {
    let mut sum = 0.0;
    let mut amplitude = 1.0;
    let mut total = 0.0;
    for octave in 0..octaves {
        sum += noise(u, v, period << octave, seed + octave * 71) * amplitude;
        total += amplitude;
        amplitude *= 0.5;
    }
    sum / total
}

/// Distance to the nearest and second nearest point of a jittered grid, plus an
/// id for the nearest cell.
///
/// Value noise makes clouds; this makes cells. It is what turns a flat grey into
/// cobblestone, where the shape of each stone and the seam between two of them
/// both have to be visible. Wraps at `period` like [`noise`] does.
fn cellular(u: f32, v: f32, period: i32, seed: u32) -> (f32, f32, i32) {
    let x = u * period as f32;
    let y = v * period as f32;
    let cx = x.floor() as i32;
    let cy = y.floor() as i32;
    let mut nearest = f32::MAX;
    let mut second = f32::MAX;
    let mut id = 0;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let gx = cx + dx;
            let gy = cy + dy;
            // The jitter is looked up by wrapped cell, so the pattern tiles.
            let wx = gx.rem_euclid(period);
            let wy = gy.rem_euclid(period);
            let px = gx as f32 + 0.15 + hash01(wx, wy, seed) * 0.7;
            let py = gy as f32 + 0.15 + hash01(wx, wy, seed + 17) * 0.7;
            let distance = ((px - x) * (px - x) + (py - y) * (py - y)).sqrt();
            if distance < nearest {
                second = nearest;
                nearest = distance;
                id = wx * 131 + wy;
            } else if distance < second {
                second = distance;
            }
        }
    }
    (nearest, second, id)
}

// ---------------------------------------------------------------- colour

type Rgba = [u8; 4];

fn rgb(r: i32, g: i32, b: i32) -> Rgba {
    [
        r.clamp(0, 255) as u8,
        g.clamp(0, 255) as u8,
        b.clamp(0, 255) as u8,
        255,
    ]
}

/// Shift a colour towards black or white. `amount` is roughly a percentage.
fn shade(color: Rgba, amount: f32) -> Rgba {
    let apply = |c: u8| {
        let c = c as f32;
        let target = if amount >= 0.0 { 255.0 } else { 0.0 };
        c + (target - c) * amount.abs()
    };
    [
        apply(color[0]) as u8,
        apply(color[1]) as u8,
        apply(color[2]) as u8,
        color[3],
    ]
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    [
        lerp(a[0], b[0]),
        lerp(a[1], b[1]),
        lerp(a[2], b[2]),
        lerp(a[3], b[3]),
    ]
}

const TRANSPARENT: Rgba = [0, 0, 0, 0];

// ---------------------------------------------------------------- materials

fn grass_top(u: f32, v: f32) -> Rgba {
    // Three scales stacked: broad patches of lighter and darker turf, clumps
    // inside them, and finally the blade tips. Without the broad scale the
    // texture reads as static rather than as ground.
    let patch = noise(u, v, 2, 7);
    let clump = fbm(u, v, 5, 2, 11);
    let blade = noise(u, v, 11, 23);
    let base = mix(rgb(66, 112, 42), rgb(98, 150, 58), patch * 0.55 + clump * 0.45);
    let with_tips = mix(base, rgb(134, 188, 80), (blade - 0.66).max(0.0) * 3.0);
    // Gaps between the clumps, where the soil shows through.
    mix(with_tips, rgb(44, 74, 32), (0.3 - blade).max(0.0) * 2.6)
}

fn dirt(u: f32, v: f32) -> Rgba {
    let body = fbm(u, v, 4, 3, 31);
    let grit = fbm(u, v, 16, 1, 37);
    let base = mix(rgb(96, 68, 45), rgb(134, 99, 66), body);
    let with_pebbles = mix(base, rgb(152, 118, 84), (grit - 0.72).max(0.0) * 3.2);
    mix(with_pebbles, rgb(72, 50, 33), (0.24 - grit).max(0.0) * 3.0)
}

fn grass_side(u: f32, v: f32) -> Rgba {
    let soil = dirt(u, v);
    // The fringe height wobbles per column, so the grass line is ragged rather
    // than a ruled edge across the block.
    let fringe = 0.18 + noise(u, 0.5, 8, 53) * 0.22;
    if v < fringe {
        let top = grass_top(u, v * 2.4);
        // Darken slightly towards the soil so the two materials meet.
        return shade(top, -0.12 * (v / fringe));
    }
    if v < fringe + 0.06 {
        return mix(grass_top(u, v), soil, (v - fringe) / 0.06);
    }
    soil
}

fn stone(u: f32, v: f32) -> Rgba {
    let body = fbm(u, v, 4, 3, 61);
    let base = mix(rgb(104, 104, 110), rgb(140, 140, 146), body);
    // A ridged noise band makes thin dark cracks instead of blobs.
    let vein = (fbm(u, v, 6, 2, 67) - 0.5).abs();
    let crack = (0.045 - vein).max(0.0) / 0.045;
    mix(base, rgb(72, 72, 78), crack * 0.85)
}

fn sand(u: f32, v: f32) -> Rgba {
    let body = fbm(u, v, 5, 2, 83);
    let grain = fbm(u, v, 16, 1, 89);
    let base = mix(rgb(206, 189, 141), rgb(226, 212, 168), body);
    mix(base, rgb(184, 165, 120), (grain - 0.68).max(0.0) * 2.6)
}

fn snow(u: f32, v: f32) -> Rgba {
    // Snow is nearly white everywhere, so all the shape has to come from the
    // blue in its shadows. Pure white with a little noise reads as a blank tile.
    let drift = noise(u, v, 2, 97);
    let dune = fbm(u, v, 5, 2, 103);
    let base = mix(rgb(198, 212, 234), rgb(244, 249, 255), drift * 0.6 + dune * 0.4);
    let crust = fbm(u, v, 9, 2, 107);
    let packed = mix(base, rgb(214, 226, 243), (0.4 - crust).max(0.0) * 2.0);
    let sparkle = noise(u, v, 15, 101);
    mix(packed, rgb(255, 255, 255), (sparkle - 0.82).max(0.0) * 5.0)
}

fn bedrock(u: f32, v: f32) -> Rgba {
    // Quantised noise gives the chipped, unbreakable look.
    let patch = (fbm(u, v, 8, 2, 113) * 5.0).floor() / 4.0;
    let grit = fbm(u, v, 16, 1, 127);
    let base = mix(rgb(38, 38, 43), rgb(92, 92, 99), patch);
    mix(base, rgb(24, 24, 28), (0.3 - grit).max(0.0) * 2.4)
}

fn planks(u: f32, v: f32) -> Rgba {
    const BOARDS: f32 = 4.0;
    let board = (v * BOARDS).floor();
    let within = v * BOARDS - board;
    let tint = hash01(board as i32, 0, 131);
    let base = mix(rgb(140, 100, 58), rgb(168, 126, 78), tint);
    // Grain runs along the board, so the noise is stretched across it.
    let grain = fbm(u, board * 0.31 + within * 0.12, 12, 2, 137 + board as u32);
    let mut color = mix(base, shade(base, -0.22), (grain - 0.55).max(0.0) * 2.0);
    // Seam between boards, and a lighter highlight just under it.
    if within < 0.06 {
        color = shade(color, -0.45);
    } else if within < 0.12 {
        color = shade(color, 0.08);
    }
    // Two nails per board.
    let nail_u = if board as u32 % 2 == 0 { 0.16 } else { 0.66 };
    let du = (u - nail_u).abs();
    let dv = (within - 0.5).abs();
    if du < 0.045 && dv < 0.16 {
        color = shade(color, -0.35);
    }
    color
}

fn water(u: f32, v: f32) -> Rgba {
    let swell = fbm(u, v * 0.6, 4, 2, 149);
    let base = mix(rgb(28, 72, 148), rgb(52, 106, 190), swell);
    // Long crests across the surface, broken up by the noise underneath.
    let crest = ((v * 6.0 + swell * 1.4) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
    mix(base, rgb(96, 158, 224), (crest - 0.72).max(0.0) * 2.2)
}

fn log_side(u: f32, v: f32) -> Rgba {
    // Bark noise is stretched vertically into grooves running up the trunk.
    let groove = fbm(u, v * 0.22, 7, 3, 157);
    let base = mix(rgb(74, 52, 30), rgb(118, 86, 52), groove);
    let crack = (0.07 - (groove - 0.5).abs()).max(0.0) / 0.07;
    mix(base, rgb(48, 33, 19), crack * 0.8)
}

fn log_top(u: f32, v: f32) -> Rgba {
    let dx = u - 0.5;
    let dy = v - 0.5;
    let radius = (dx * dx + dy * dy).sqrt();
    // Rings wobble with a little noise so they do not look machined.
    let wobble = fbm(u, v, 4, 2, 163) * 0.05;
    let ring = ((radius + wobble) * 34.0).sin() * 0.5 + 0.5;
    let base = mix(rgb(138, 102, 62), rgb(176, 138, 90), ring);
    let heart = (0.09 - radius).max(0.0) / 0.09;
    let bark = (radius - 0.42).max(0.0) / 0.08;
    let with_heart = mix(base, rgb(112, 80, 46), heart * 0.7);
    mix(with_heart, rgb(74, 52, 30), bark.min(1.0))
}

fn tall_grass(u: f32, v: f32) -> Rgba {
    // A tuft of blades, each rooted at its own spot, leaning its own way and
    // tapering to a point. Drawn back to front so the nearest blade wins, which
    // is what stops overlaps from looking like one flat shape.
    const BLADES: u32 = 11;
    let mut color = TRANSPARENT;
    for blade in 0..BLADES {
        let root = 0.06 + hash01(blade as i32, 0, 167) * 0.88;
        let height = 0.42 + hash01(blade as i32, 1, 173) * 0.52;
        // How far up this blade the current row is, 0 at the root.
        let up = 1.0 - v;
        if up > height {
            continue;
        }
        let t = (up / height).clamp(0.0, 1.0);
        let lean = (hash01(blade as i32, 2, 179) - 0.5) * 0.42;
        let axis = root + lean * t * t;
        // Widest just above the root, tapering to nothing at the tip.
        let width = 0.055 * (1.0 - t).powf(0.55);
        let offset = (u - axis).abs();
        if offset < width {
            let depth = hash01(blade as i32, 3, 181);
            let tone = 0.2 + t * 0.55 + depth * 0.25;
            let blade_color = mix(rgb(48, 92, 34), rgb(132, 190, 76), tone);
            // A darker edge on one side gives the blade a little roundness.
            color = if u < axis {
                shade(blade_color, -0.18)
            } else {
                blade_color
            };
        }
    }
    color
}

fn leaves(u: f32, v: f32) -> Rgba {
    // Gaps at two scales: a few larger openings through the canopy, plus small
    // nicks between individual leaves. One scale alone looks either like green
    // cheese or like static.
    let canopy = fbm(u, v, 4, 2, 191);
    let gaps = fbm(u, v, 9, 2, 193);
    // Enough openings to read as foliage rather than a solid cube, but not so
    // many that a tree turns into a cloud of speckles at a distance.
    if canopy < 0.29 || gaps < 0.31 {
        return TRANSPARENT;
    }
    let leaf = fbm(u, v, 12, 2, 197);
    let base = mix(rgb(34, 80, 30), rgb(76, 140, 52), leaf);
    // Leaves catching the light sit on the thicker parts of the canopy.
    let lit = mix(base, rgb(112, 176, 70), (canopy - 0.62).max(0.0) * 2.6);
    // Darkening towards the gaps fakes the depth of the layers underneath.
    mix(lit, rgb(22, 54, 24), (0.46 - gaps).max(0.0) * 3.4)
}

fn glowstone(u: f32, v: f32) -> Rgba {
    let cells = fbm(u, v, 5, 2, 211);
    let matrix = rgb(128, 96, 44);
    let glow = mix(rgb(214, 172, 92), rgb(255, 242, 190), (cells - 0.5).max(0.0) * 2.0);
    let base = mix(matrix, glow, ((cells - 0.42) * 3.4).clamp(0.0, 1.0));
    let grit = fbm(u, v, 14, 1, 223);
    mix(base, rgb(96, 70, 32), (0.3 - grit).max(0.0) * 2.0)
}

// ---------------------------------------------------------------- rock family

fn gravel(u: f32, v: f32) -> Rgba {
    // Loose stones of mixed size and colour, with dark gaps between them.
    let pebble = fbm(u, v, 7, 2, 229);
    let tint = noise(u, v, 5, 233);
    let base = mix(rgb(104, 100, 96), rgb(150, 146, 140), pebble);
    let warm = mix(base, rgb(138, 122, 104), tint * 0.5);
    mix(warm, rgb(62, 60, 58), (0.3 - pebble).max(0.0) * 3.0)
}

fn clay(u: f32, v: f32) -> Rgba {
    // Almost featureless on purpose: clay reads as smooth next to gravel.
    let body = fbm(u, v, 3, 2, 239);
    mix(rgb(150, 156, 166), rgb(174, 180, 190), body)
}

fn sandstone_top(u: f32, v: f32) -> Rgba {
    let body = fbm(u, v, 4, 2, 241);
    mix(rgb(206, 190, 148), rgb(228, 214, 176), body)
}

fn sandstone_side(u: f32, v: f32) -> Rgba {
    // Sedimentary bands, wavering slightly so they do not look ruled.
    let band = ((v * 7.0 + noise(u, v, 3, 251) * 0.5) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
    let grain = fbm(u, v, 8, 2, 257);
    let base = mix(rgb(196, 178, 136), rgb(226, 212, 172), band);
    mix(base, rgb(178, 160, 122), (0.35 - grain).max(0.0) * 2.0)
}

/// Rounded stones separated by mortar, shared by cobble and its mossy version.
///
/// Returns the stone colour and how much mortar there is at this pixel, because
/// the mossy variant needs the seams: that is where moss takes hold first.
fn cobble_shape(u: f32, v: f32) -> (Rgba, f32) {
    let (nearest, second, id) = cellular(u, v, 4, 263);
    // The gap between the two closest cells is small only along a seam.
    let mortar = (1.0 - (second - nearest) / 0.34).clamp(0.0, 1.0);
    // Each stone gets its own tone, and shades from its centre outwards.
    let tone = hash01(id, 0, 269);
    let body = mix(rgb(102, 102, 108), rgb(152, 152, 158), tone);
    let rounded = shade(body, -0.28 * nearest.min(1.0));
    let grit = fbm(u, v, 12, 1, 271);
    let textured = mix(rounded, shade(rounded, -0.14), (0.4 - grit).max(0.0) * 1.6);
    (mix(textured, rgb(62, 62, 68), mortar), mortar)
}

fn cobblestone(u: f32, v: f32) -> Rgba {
    cobble_shape(u, v).0
}

fn mossy_cobblestone(u: f32, v: f32) -> Rgba {
    let (stone, mortar) = cobble_shape(u, v);
    // Moss settles in the mortar first, then creeps onto the stones.
    let moss = fbm(u, v, 4, 2, 277);
    let amount = (mortar * 0.8 + (moss - 0.45).max(0.0) * 1.6).clamp(0.0, 1.0);
    mix(stone, mix(rgb(58, 92, 44), rgb(96, 134, 62), moss), amount * 0.85)
}

/// Running-bond brick layout shared by stone bricks and clay bricks.
fn brick_layout(u: f32, v: f32, rows: f32, brick: Rgba, mortar: Rgba, seed: u32) -> Rgba {
    let row = (v * rows).floor();
    let within_row = v * rows - row;
    // Every other row is offset by half a brick.
    let shifted = u + if row as i32 % 2 == 0 { 0.0 } else { 0.5 };
    let column = (shifted * (rows * 0.5)).floor();
    let within_column = shifted * (rows * 0.5) - column;
    let joint = within_row < 0.11 || within_column < 0.07;
    if joint {
        return mortar;
    }
    let tint = hash01(column as i32, row as i32, seed);
    let wear = fbm(u, v, 10, 2, seed + 3);
    let face = mix(shade(brick, -0.1), shade(brick, 0.08), tint);
    mix(face, shade(brick, -0.18), (0.4 - wear).max(0.0) * 1.6)
}

fn stone_bricks(u: f32, v: f32) -> Rgba {
    brick_layout(u, v, 4.0, rgb(126, 126, 132), rgb(84, 84, 90), 283)
}

fn bricks(u: f32, v: f32) -> Rgba {
    brick_layout(u, v, 6.0, rgb(154, 76, 58), rgb(182, 176, 168), 281)
}

fn granite(u: f32, v: f32) -> Rgba {
    // Interlocking mineral grains, which is what granite actually is: cells
    // rather than clouds, each grain flat-toned with a visible boundary.
    let (nearest, second, id) = cellular(u, v, 7, 293);
    let grain = hash01(id, 1, 297);
    let base = if grain > 0.82 {
        // The quartz specks that make granite read as granite.
        rgb(214, 200, 190)
    } else if grain < 0.18 {
        rgb(84, 58, 52)
    } else {
        mix(rgb(146, 104, 90), rgb(184, 142, 124), grain)
    };
    let boundary = (1.0 - (second - nearest) / 0.22).clamp(0.0, 1.0);
    let mottle = fbm(u, v, 10, 2, 301);
    let textured = mix(base, shade(base, -0.12), (0.45 - mottle).max(0.0) * 1.4);
    mix(textured, shade(textured, -0.3), boundary * 0.55)
}

fn basalt(u: f32, v: f32) -> Rgba {
    // Columnar: the noise is squashed along y so the grain runs vertically.
    let column = fbm(u, v * 0.28, 6, 2, 307);
    let base = mix(rgb(48, 48, 54), rgb(84, 84, 92), column);
    let crack = (0.06 - (column - 0.5).abs()).max(0.0) / 0.06;
    mix(base, rgb(30, 30, 36), crack * 0.8)
}

fn obsidian(u: f32, v: f32) -> Rgba {
    let body = fbm(u, v, 5, 2, 311);
    let base = mix(rgb(14, 10, 22), rgb(32, 22, 48), body);
    // Sharp conchoidal glints, the only thing that keeps it from being a void.
    let glint = noise(u, v, 9, 313);
    mix(base, rgb(96, 72, 138), (glint - 0.78).max(0.0) * 3.4)
}

/// Stone with a scattering of mineral blobs, for the ore family.
fn ore(u: f32, v: f32, seed: u32, mineral: Rgba, highlight: Rgba) -> Rgba {
    let rock = stone(u, v);
    let blobs = fbm(u, v, 6, 2, seed);
    let amount = ((blobs - 0.58) * 4.0).clamp(0.0, 1.0);
    let shine = noise(u, v, 13, seed + 5);
    let vein = mix(mineral, highlight, (shine - 0.55).max(0.0) * 2.0);
    mix(rock, vein, amount)
}

fn coal_ore(u: f32, v: f32) -> Rgba {
    ore(u, v, 317, rgb(26, 26, 30), rgb(64, 64, 70))
}

fn iron_ore(u: f32, v: f32) -> Rgba {
    ore(u, v, 331, rgb(168, 124, 92), rgb(216, 178, 146))
}

fn gold_ore(u: f32, v: f32) -> Rgba {
    ore(u, v, 337, rgb(206, 164, 52), rgb(250, 226, 132))
}

// ---------------------------------------------------------------- see-through

fn glass(u: f32, v: f32) -> Rgba {
    // Alpha is one bit here, so glass is drawn as a frame with highlights rather
    // than as a tinted sheet: a half-transparent pane would need the water pass.
    let edge = u.min(v).min(1.0 - u).min(1.0 - v);
    if edge < 0.055 {
        return rgb(198, 222, 232);
    }
    if edge < 0.09 {
        return rgb(160, 190, 204);
    }
    // Two diagonal streaks read as a reflection on the pane.
    let streak = (u * 1.6 + v * 1.1) % 0.62;
    if (0.05..0.11).contains(&streak) && edge > 0.14 {
        return rgb(216, 236, 244);
    }
    TRANSPARENT
}

fn ice(u: f32, v: f32) -> Rgba {
    let body = fbm(u, v, 4, 2, 347);
    let base = mix(rgb(150, 190, 226), rgb(196, 224, 246), body);
    // Fracture lines, the way lake ice cracks as it freezes.
    let fracture = (fbm(u, v, 5, 2, 349) - 0.5).abs();
    let crack = (0.035 - fracture).max(0.0) / 0.035;
    mix(base, rgb(226, 242, 255), crack)
}

// ---------------------------------------------------------------- other woods

fn birch_log(u: f32, v: f32) -> Rgba {
    let bark = fbm(u, v * 0.3, 6, 2, 353);
    let base = mix(rgb(206, 202, 190), rgb(232, 230, 222), bark);
    // The dark dashes birch is recognised by.
    let dash = noise(u * 1.0, v * 3.0, 5, 359);
    mix(base, rgb(58, 56, 52), (dash - 0.74).max(0.0) * 4.0)
}

fn birch_log_top(u: f32, v: f32) -> Rgba {
    let dx = u - 0.5;
    let dy = v - 0.5;
    let radius = (dx * dx + dy * dy).sqrt();
    let ring = ((radius + fbm(u, v, 4, 2, 367) * 0.04) * 32.0).sin() * 0.5 + 0.5;
    let base = mix(rgb(196, 184, 152), rgb(224, 214, 186), ring);
    mix(base, rgb(206, 202, 190), (radius - 0.42).max(0.0) / 0.08)
}

fn birch_leaves(u: f32, v: f32) -> Rgba {
    let leaf = leaves(u, v);
    if leaf[3] == 0 {
        return TRANSPARENT;
    }
    // Same canopy shape as oak, shifted towards a lighter, yellower green.
    let tone = fbm(u, v, 12, 2, 373);
    mix(rgb(96, 142, 62), rgb(148, 186, 88), tone)
}

fn spruce_log(u: f32, v: f32) -> Rgba {
    let groove = fbm(u, v * 0.2, 7, 3, 379);
    let base = mix(rgb(46, 32, 20), rgb(82, 58, 36), groove);
    let crack = (0.08 - (groove - 0.5).abs()).max(0.0) / 0.08;
    mix(base, rgb(30, 20, 12), crack * 0.85)
}

fn spruce_log_top(u: f32, v: f32) -> Rgba {
    let dx = u - 0.5;
    let dy = v - 0.5;
    let radius = (dx * dx + dy * dy).sqrt();
    let ring = ((radius + fbm(u, v, 4, 2, 383) * 0.05) * 30.0).sin() * 0.5 + 0.5;
    let base = mix(rgb(96, 68, 40), rgb(134, 100, 62), ring);
    mix(base, rgb(46, 32, 20), (radius - 0.4).max(0.0) / 0.1)
}

fn spruce_leaves(u: f32, v: f32) -> Rgba {
    // Needles rather than leaves: denser, darker and colder than oak.
    let canopy = fbm(u, v, 5, 2, 389);
    let needles = fbm(u, v, 14, 2, 397);
    if canopy < 0.26 || needles < 0.28 {
        return TRANSPARENT;
    }
    let base = mix(rgb(22, 56, 40), rgb(48, 92, 62), needles);
    mix(base, rgb(66, 112, 76), (canopy - 0.66).max(0.0) * 2.4)
}

// ---------------------------------------------------------------- desert life

fn cactus_side(u: f32, v: f32) -> Rgba {
    // Vertical ribs with a spine sitting in each groove.
    let rib = ((u * 4.0) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
    let flesh = fbm(u, v * 0.5, 6, 2, 401);
    let base = mix(rgb(38, 82, 40), rgb(72, 122, 58), rib * 0.6 + flesh * 0.4);
    // Spines sit in the grooves between the ribs, spaced down the plant.
    let groove = (u * 4.0).fract();
    let spine_row = (v * 6.0).fract();
    if groove < 0.14 && (0.25..0.55).contains(&spine_row) {
        return rgb(206, 210, 158);
    }
    base
}

fn cactus_top(u: f32, v: f32) -> Rgba {
    let dx = u - 0.5;
    let dy = v - 0.5;
    let radius = (dx * dx + dy * dy).sqrt();
    let flesh = fbm(u, v, 5, 2, 409);
    let base = mix(rgb(50, 96, 46), rgb(84, 134, 64), flesh);
    mix(base, rgb(34, 70, 34), ((radius - 0.34) * 6.0).clamp(0.0, 1.0))
}

fn dead_bush(u: f32, v: f32) -> Rgba {
    // Bare twigs forking upward from a single root.
    for twig in 0..7u32 {
        let root = 0.5 + (hash01(twig as i32, 0, 419) - 0.5) * 0.2;
        let height = 0.3 + hash01(twig as i32, 1, 421) * 0.45;
        let up = 1.0 - v;
        if up > height {
            continue;
        }
        let t = (up / height).clamp(0.0, 1.0);
        let lean = (hash01(twig as i32, 2, 431) - 0.5) * 1.1;
        let axis = root + lean * t;
        if (u - axis).abs() < 0.035 * (1.0 - t * 0.5) {
            let tone = 0.3 + t * 0.5;
            return mix(rgb(88, 66, 34), rgb(146, 118, 66), tone);
        }
    }
    TRANSPARENT
}

/// A stem with a round bloom on top, shared by the flower tiles.
fn flower(u: f32, v: f32, petal: Rgba, centre: Rgba) -> Rgba {
    let stem_x = 0.5;
    // Stem, from the ground up to the bloom.
    if v > 0.42 && (u - stem_x).abs() < 0.035 {
        return mix(rgb(44, 90, 36), rgb(76, 126, 50), 1.0 - v);
    }
    // Two leaves off the stem.
    let leaf = ((v - 0.62).abs() < 0.05 && (u - stem_x).abs() < 0.17)
        || ((v - 0.76).abs() < 0.045 && (u - stem_x).abs() < 0.13);
    if leaf && (u - stem_x).abs() > 0.04 {
        return rgb(56, 104, 40);
    }
    let dx = (u - stem_x) / 0.24;
    let dy = (v - 0.26) / 0.22;
    let radius = (dx * dx + dy * dy).sqrt();
    if radius < 0.42 {
        return centre;
    }
    if radius < 1.0 {
        // Scalloped rim so the bloom reads as petals rather than a disc.
        let angle = dy.atan2(dx);
        let scallop = 0.78 + 0.22 * (angle * 5.0).cos();
        if radius < scallop {
            return mix(petal, shade(petal, -0.2), radius);
        }
    }
    TRANSPARENT
}

fn flower_red(u: f32, v: f32) -> Rgba {
    flower(u, v, rgb(198, 54, 46), rgb(238, 210, 96))
}

fn flower_yellow(u: f32, v: f32) -> Rgba {
    flower(u, v, rgb(226, 194, 56), rgb(140, 96, 28))
}

/// A cap on a short stalk, shared by the mushroom tiles.
fn mushroom(u: f32, v: f32, cap: Rgba, spots: Option<Rgba>) -> Rgba {
    if v > 0.55 && (u - 0.5).abs() < 0.09 && v < 0.88 {
        return mix(rgb(212, 202, 184), rgb(238, 232, 220), 1.0 - v);
    }
    let dx = (u - 0.5) / 0.34;
    let dy = (v - 0.55) / 0.3;
    // Half an ellipse: the cap is domed on top and flat underneath.
    if dy <= 0.0 && dx * dx + dy * dy < 1.0 {
        let dome = 1.0 - (dx * dx + dy * dy).sqrt();
        let shaded = mix(shade(cap, -0.25), cap, dome);
        if let Some(spot) = spots {
            // Fixed small discs rather than noise: noise at this size gives one
            // big blotch instead of the speckles a fly agaric is known for.
            for (sx, sy, radius) in [
                (0.34f32, 0.40f32, 0.055f32),
                (0.58, 0.34, 0.07),
                (0.72, 0.45, 0.05),
                (0.46, 0.30, 0.045),
            ] {
                let ddx = u - sx;
                let ddy = v - sy;
                if (ddx * ddx + ddy * ddy).sqrt() < radius {
                    return spot;
                }
            }
        }
        return shaded;
    }
    TRANSPARENT
}

fn mushroom_red(u: f32, v: f32) -> Rgba {
    mushroom(u, v, rgb(186, 46, 40), Some(rgb(238, 234, 226)))
}

fn mushroom_brown(u: f32, v: f32) -> Rgba {
    mushroom(u, v, rgb(146, 106, 70), None)
}

fn torch(u: f32, v: f32) -> Rgba {
    // Handle, then the flame. The flame runs well past white so the bloom pass
    // picks it up the way it does glowstone.
    if v > 0.35 && (u - 0.5).abs() < 0.075 {
        let grain = noise(u, v, 6, 439);
        return mix(rgb(104, 74, 42), rgb(140, 102, 60), grain);
    }
    let dx = (u - 0.5) / 0.13;
    let dy = (v - 0.24) / 0.16;
    let radius = (dx * dx + dy * dy).sqrt();
    if radius < 1.0 {
        return mix(rgb(255, 250, 214), rgb(238, 138, 40), radius);
    }
    TRANSPARENT
}

/// Magenta checker for tiles no material claims yet.
fn missing(u: f32, v: f32) -> Rgba {
    let cell = ((u * 4.0) as u32 + (v * 4.0) as u32) % 2;
    if cell == 0 {
        rgb(255, 0, 255)
    } else {
        rgb(24, 24, 24)
    }
}

// ---------------------------------------------------------------- assembly

fn put_tile(atlas: &mut [u8], tile: u32, paint: impl Fn(f32, f32) -> Rgba) {
    let origin_x = (tile % ATLAS_TILES) * TILE_PX;
    let origin_y = (tile / ATLAS_TILES) * TILE_PX;
    for y in 0..TILE_PX {
        for x in 0..TILE_PX {
            // Sample at the pixel centre, so the noise is symmetric across the tile.
            let u = (x as f32 + 0.5) / TILE_PX as f32;
            let v = (y as f32 + 0.5) / TILE_PX as f32;
            let color = paint(u, v);
            let index = (((origin_y + y) * ATLAS_PX + origin_x + x) * 4) as usize;
            atlas[index..index + 4].copy_from_slice(&color);
        }
    }
}

/// Draw the whole atlas.
pub fn placeholder_atlas() -> Vec<u8> {
    let mut atlas = vec![0u8; (ATLAS_PX * ATLAS_PX * 4) as usize];
    put_tile(&mut atlas, TILE_GRASS_TOP, grass_top);
    put_tile(&mut atlas, TILE_GRASS_SIDE, grass_side);
    put_tile(&mut atlas, TILE_DIRT, dirt);
    put_tile(&mut atlas, TILE_STONE, stone);
    put_tile(&mut atlas, TILE_SAND, sand);
    put_tile(&mut atlas, TILE_SNOW, snow);
    put_tile(&mut atlas, TILE_BEDROCK, bedrock);
    put_tile(&mut atlas, TILE_PLANKS, planks);
    put_tile(&mut atlas, TILE_WATER, water);
    put_tile(&mut atlas, TILE_TALL_GRASS, tall_grass);
    put_tile(&mut atlas, TILE_LOG, log_side);
    put_tile(&mut atlas, TILE_LOG_TOP, log_top);
    put_tile(&mut atlas, TILE_LEAVES, leaves);
    put_tile(&mut atlas, TILE_GLOWSTONE, glowstone);
    put_tile(&mut atlas, TILE_GRAVEL, gravel);
    put_tile(&mut atlas, TILE_CLAY, clay);
    put_tile(&mut atlas, TILE_SANDSTONE_TOP, sandstone_top);
    put_tile(&mut atlas, TILE_SANDSTONE_SIDE, sandstone_side);
    put_tile(&mut atlas, TILE_COBBLESTONE, cobblestone);
    put_tile(&mut atlas, TILE_MOSSY_COBBLESTONE, mossy_cobblestone);
    put_tile(&mut atlas, TILE_STONE_BRICKS, stone_bricks);
    put_tile(&mut atlas, TILE_BRICKS, bricks);
    put_tile(&mut atlas, TILE_GRANITE, granite);
    put_tile(&mut atlas, TILE_BASALT, basalt);
    put_tile(&mut atlas, TILE_OBSIDIAN, obsidian);
    put_tile(&mut atlas, TILE_COAL_ORE, coal_ore);
    put_tile(&mut atlas, TILE_IRON_ORE, iron_ore);
    put_tile(&mut atlas, TILE_GOLD_ORE, gold_ore);
    put_tile(&mut atlas, TILE_GLASS, glass);
    put_tile(&mut atlas, TILE_ICE, ice);
    put_tile(&mut atlas, TILE_BIRCH_LOG, birch_log);
    put_tile(&mut atlas, TILE_BIRCH_LOG_TOP, birch_log_top);
    put_tile(&mut atlas, TILE_BIRCH_LEAVES, birch_leaves);
    put_tile(&mut atlas, TILE_SPRUCE_LOG, spruce_log);
    put_tile(&mut atlas, TILE_SPRUCE_LOG_TOP, spruce_log_top);
    put_tile(&mut atlas, TILE_SPRUCE_LEAVES, spruce_leaves);
    put_tile(&mut atlas, TILE_CACTUS_SIDE, cactus_side);
    put_tile(&mut atlas, TILE_CACTUS_TOP, cactus_top);
    put_tile(&mut atlas, TILE_DEAD_BUSH, dead_bush);
    put_tile(&mut atlas, TILE_FLOWER_RED, flower_red);
    put_tile(&mut atlas, TILE_FLOWER_YELLOW, flower_yellow);
    put_tile(&mut atlas, TILE_MUSHROOM_RED, mushroom_red);
    put_tile(&mut atlas, TILE_MUSHROOM_BROWN, mushroom_brown);
    put_tile(&mut atlas, TILE_TORCH, torch);
    for tile in FIRST_UNUSED_TILE..(ATLAS_TILES * ATLAS_TILES) {
        put_tile(&mut atlas, tile, missing);
    }
    atlas
}

/// Build the mip chain, largest first, starting from `base` (RGBA8, [`ATLAS_PX`] square).
///
/// A plain 2x2 box filter is safe here: tile size and tile origin are both even
/// at every level generated, so a filter footprint never spans two tiles and no
/// material bleeds into its neighbour.
///
/// Alpha takes the maximum of the four rather than the average, and colour is
/// averaged over the opaque texels only. Averaging alpha would make foliage
/// thin out and eventually vanish with distance, and averaging colour across the
/// cut-out edge would ring it with dark fringes.
pub fn build_mips(base: &[u8]) -> Vec<Vec<u8>> {
    let mut levels = vec![base.to_vec()];
    let mut width = ATLAS_PX;
    for _ in 1..MIP_LEVELS {
        let source = levels.last().expect("at least the base level");
        let half = width / 2;
        let mut next = vec![0u8; (half * half * 4) as usize];
        for y in 0..half {
            for x in 0..half {
                let mut sum = [0u32; 3];
                let mut opaque = 0u32;
                let mut alpha = 0u8;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let index = (((y * 2 + dy) * width + x * 2 + dx) * 4) as usize;
                        let texel = &source[index..index + 4];
                        alpha = alpha.max(texel[3]);
                        if texel[3] > 0 {
                            opaque += 1;
                            for channel in 0..3 {
                                sum[channel] += texel[channel] as u32;
                            }
                        }
                    }
                }
                let index = ((y * half + x) * 4) as usize;
                let divisor = opaque.max(1);
                for channel in 0..3 {
                    next[index + channel] = (sum[channel] / divisor) as u8;
                }
                next[index + 3] = alpha;
            }
        }
        levels.push(next);
        width = half;
    }
    levels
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

    fn texel(atlas: &[u8], tile: u32, x: u32, y: u32) -> Rgba {
        let origin_x = (tile % ATLAS_TILES) * TILE_PX;
        let origin_y = (tile / ATLAS_TILES) * TILE_PX;
        let index = (((origin_y + y) * ATLAS_PX + origin_x + x) * 4) as usize;
        atlas[index..index + 4].try_into().expect("four channels")
    }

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
        assert_eq!(
            texel(&atlas, TILE_TALL_GRASS, 0, 0)[3],
            0,
            "the cutout tile has holes"
        );
        assert_eq!(
            texel(&atlas, TILE_STONE, 0, 0)[3],
            255,
            "a solid tile is fully opaque"
        );
    }

    #[test]
    fn every_tile_is_drawn() {
        // A tile left at the cleared buffer value would render as a black hole in
        // the world, so nothing may stay untouched.
        let atlas = placeholder_atlas();
        for tile in 0..(ATLAS_TILES * ATLAS_TILES) {
            let painted = (0..TILE_PX)
                .flat_map(|y| (0..TILE_PX).map(move |x| (x, y)))
                .any(|(x, y)| texel(&atlas, tile, x, y) != [0, 0, 0, 0]);
            assert!(painted, "tile {tile} is empty");
        }
    }

    #[test]
    fn materials_wrap_without_a_seam() {
        // Block faces tile against each other, so the left and right edges of a
        // tile have to be neighbours in the noise as well.
        let atlas = placeholder_atlas();
        for tile in [TILE_STONE, TILE_DIRT, TILE_GRASS_TOP, TILE_SAND] {
            let mut worst = 0i32;
            for y in 0..TILE_PX {
                let left = texel(&atlas, tile, 0, y);
                let right = texel(&atlas, tile, TILE_PX - 1, y);
                // Wrapping noise makes these two adjacent, so they differ about as
                // much as any other neighbouring pair.
                let step = (0..3)
                    .map(|c| (left[c] as i32 - right[c] as i32).abs())
                    .max()
                    .unwrap_or(0);
                worst = worst.max(step);
            }
            assert!(worst < 60, "tile {tile} has a hard seam, worst step {worst}");
        }
    }

    #[test]
    fn mips_halve_and_keep_cutouts_solid() {
        let atlas = placeholder_atlas();
        let levels = build_mips(&atlas);
        assert_eq!(levels.len(), MIP_LEVELS as usize);
        let mut width = ATLAS_PX;
        for level in &levels {
            assert_eq!(level.len(), (width * width * 4) as usize);
            width /= 2;
        }
        // Averaging alpha would thin foliage out with distance; taking the max
        // keeps the coverage it had at full size.
        let opaque_at = |level: &[u8], side: u32| {
            let tile_px = side / ATLAS_TILES;
            let ox = (TILE_LEAVES % ATLAS_TILES) * tile_px;
            let oy = (TILE_LEAVES / ATLAS_TILES) * tile_px;
            let mut count = 0;
            for y in 0..tile_px {
                for x in 0..tile_px {
                    let index = (((oy + y) * side + ox + x) * 4) as usize;
                    if level[index + 3] > 0 {
                        count += 1;
                    }
                }
            }
            count as f32 / (tile_px * tile_px) as f32
        };
        let full = opaque_at(&levels[0], ATLAS_PX);
        let smallest = opaque_at(&levels[MIP_LEVELS as usize - 1], ATLAS_PX >> (MIP_LEVELS - 1));
        assert!(
            (0.7..0.95).contains(&full),
            "leaves need real holes, but not so many they stop reading as a tree: {full}"
        );
        assert!(
            smallest >= full,
            "coverage shrank from {full} to {smallest} down the chain"
        );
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
