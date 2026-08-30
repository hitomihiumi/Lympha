use crate::block::BlockId;
use crate::chunk::Chunk;
use crate::{ChunkPos, WorldHeight};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Biome {
    Plains,
    Forest,
    Desert,
}

#[derive(Debug, Clone, Copy)]
pub struct TerrainBlocks {
    pub air: BlockId,
    pub stone: BlockId,
    pub dirt: BlockId,
    pub grass: BlockId,
    pub sand: BlockId,
    pub snow: BlockId,
    pub bedrock: BlockId,
    pub water: BlockId,
    pub log: BlockId,
    pub leaves: BlockId,
}

impl TerrainBlocks {
    pub fn from_registry(registry: &crate::block::BlockRegistry) -> Option<Self> {
        Some(Self {
            air: registry.by_name("air")?,
            stone: registry.by_name("stone")?,
            dirt: registry.by_name("dirt")?,
            grass: registry.by_name("grass")?,
            sand: registry.by_name("sand")?,
            snow: registry.by_name("snow")?,
            bedrock: registry.by_name("bedrock")?,
            water: registry.by_name("water")?,
            log: registry.by_name("log")?,
            leaves: registry.by_name("leaves")?,
        })
    }
}

#[derive(Clone)]
pub struct TerrainGenerator {
    seed: u64,
    height: WorldHeight,
    blocks: TerrainBlocks,
}

const SNOW_LEVEL: i32 = 100;
const SAND_LEVEL: i32 = 52;
const SEA_LEVEL: i32 = 44;

impl TerrainGenerator {
    pub fn new(seed: u64, height: WorldHeight, blocks: TerrainBlocks) -> Self {
        Self {
            seed,
            height,
            blocks,
        }
    }

    pub fn height(&self) -> WorldHeight {
        self.height
    }

    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        let mut chunk = Chunk::filled_air(self.height.sections());
        let origin = pos.block_origin();
        for lz in 0..16i32 {
            for lx in 0..16i32 {
                let wx = origin.x + lx;
                let wz = origin.z + lz;
                let surface = self.surface_height(wx, wz);
                let biome = self.biome_at(wx, wz);
                let sandy = surface < SAND_LEVEL || biome == Biome::Desert;
                for y in 0..=surface {
                    if self.is_cave(wx, y, wz, surface) {
                        continue;
                    }
                    let block = if y == 0 {
                        self.blocks.bedrock
                    } else if y == surface {
                        if surface >= SNOW_LEVEL {
                            self.blocks.snow
                        } else if sandy {
                            self.blocks.sand
                        } else {
                            self.blocks.grass
                        }
                    } else if y >= surface - 3 {
                        if sandy {
                            self.blocks.sand
                        } else {
                            self.blocks.dirt
                        }
                    } else {
                        self.blocks.stone
                    };
                    chunk.set_block(crate::BlockPos::new(wx, y, wz), block.0);
                }
                for y in (surface + 1)..=SEA_LEVEL {
                    chunk.set_block(crate::BlockPos::new(wx, y, wz), self.blocks.water.0);
                }
                if biome != Biome::Desert
                    && !sandy
                    && surface > SEA_LEVEL
                    && lx >= 2
                    && lx <= 13
                    && lz >= 2
                    && lz <= 13
                {
                    self.try_place_tree(&mut chunk, pos, lx, lz, surface, biome);
                }
            }
        }
        chunk
    }

    pub fn biome_at(&self, x: i32, z: i32) -> Biome {
        let moisture = fbm2(x as f32 * 0.0032, z as f32 * 0.0032, self.seed ^ 0x5, 3);
        if moisture < 0.38 {
            Biome::Desert
        } else if moisture > 0.58 {
            Biome::Forest
        } else {
            Biome::Plains
        }
    }

    fn try_place_tree(
        &self,
        chunk: &mut Chunk,
        pos: ChunkPos,
        lx: i32,
        lz: i32,
        surface: i32,
        biome: Biome,
    ) {
        let origin = pos.block_origin();
        let wx = origin.x + lx;
        let wz = origin.z + lz;
        let density = match biome {
            Biome::Forest => 0.14,
            Biome::Plains => 0.015,
            _ => 0.0,
        };
        let roll = hash_pair(wx, wz, self.seed ^ 0xB1);
        if roll >= density || surface + 7 >= self.height.blocks() as i32 {
            return;
        }
        let trunk = 4 + (hash_pair(wx, wz, self.seed ^ 0xB2) * 3.0) as i32;
        for dy in 1..=trunk {
            chunk.set_block(crate::BlockPos::new(wx, surface + dy, wz), self.blocks.log.0);
        }
        let top = surface + trunk;
        for ly in (top - 2)..=(top + 1) {
        let radius: i32 = if ly >= top { 1 } else { 2 };
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    if dx == 0 && dz == 0 && ly <= top {
                        continue;
                    }
                    let corner = dx.abs() == radius && dz.abs() == radius;
                    if corner && hash_pair(wx + dx, wz + dz + ly, self.seed) < 0.5 {
                        continue;
                    }
                    let bp = crate::BlockPos::new(wx + dx, ly, wz + dz);
                    if chunk.get_block(bp) == self.blocks.air.0 {
                        chunk.set_block(bp, self.blocks.leaves.0);
                    }
                }
            }
        }
    }

    fn is_cave(&self, x: i32, y: i32, z: i32, surface: i32) -> bool {
        if y < 6 || y > surface - 4 || surface < SEA_LEVEL + 2 {
            return false;
        }
        let noise = fbm3(
            x as f32 * 0.045,
            y as f32 * 0.075,
            z as f32 * 0.045,
            self.seed ^ 0x7,
            2,
        );
        (noise - 0.5).abs() < 0.045
    }

    pub fn surface_height(&self, x: i32, z: i32) -> i32 {        let continent_raw = fbm2(x as f32 * 0.0045, z as f32 * 0.0045, self.seed ^ 0x1, 4);
        let continent = ((continent_raw - 0.35) * 1.5).clamp(0.0, 1.0);
        let rough = fbm2(x as f32 * 0.025, z as f32 * 0.025, self.seed ^ 0x2, 4);
        let height = 30.0 + continent * 78.0 + rough * 12.0;
        height.clamp(1.0, (self.height.blocks() - 2) as f32) as i32
    }
}

fn hash_pair(x: i32, z: i32, seed: u64) -> f32 {
    let mut h = ((x as u32 as u64) << 32) | (z as u32 as u64);
    h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seed;
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    (h >> 40) as f32 / (1u64 << 24) as f32
}

fn value_noise_2d(x: f32, z: f32, seed: u64) -> f32 {
    let x0 = x.floor();
    let z0 = z.floor();
    let fx = x - x0;
    let fz = z - z0;
    let ux = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let uz = fz * fz * fz * (fz * (fz * 6.0 - 15.0) + 10.0);
    let x0 = x0 as i32;
    let z0 = z0 as i32;
    let c00 = hash_pair(x0, z0, seed);
    let c10 = hash_pair(x0 + 1, z0, seed);
    let c01 = hash_pair(x0, z0 + 1, seed);
    let c11 = hash_pair(x0 + 1, z0 + 1, seed);
    let a = c00 + (c10 - c00) * ux;
    let b = c01 + (c11 - c01) * ux;
    a + (b - a) * uz
}

fn hash_triple(x: i32, y: i32, z: i32, seed: u64) -> f32 {
    let mut h = ((x as u32 as u64) << 40)
        | ((y as u32 as u64 & 0xFFFF) << 20)
        | (z as u32 as u64 & 0xFFFFF);
    h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seed;
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    (h >> 40) as f32 / (1u64 << 24) as f32
}

fn value_noise_3d(x: f32, y: f32, z: f32, seed: u64) -> f32 {
    let (x0, y0, z0) = (x.floor(), y.floor(), z.floor());
    let (fx, fy, fz) = (x - x0, y - y0, z - z0);
    let smooth = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (ux, uy, uz) = (smooth(fx), smooth(fy), smooth(fz));
    let (x0, y0, z0) = (x0 as i32, y0 as i32, z0 as i32);
    let c = |dx: i32, dy: i32, dz: i32| hash_triple(x0 + dx, y0 + dy, z0 + dz, seed);
    let a = c(0, 0, 0) + (c(1, 0, 0) - c(0, 0, 0)) * ux;
    let b = c(0, 1, 0) + (c(1, 1, 0) - c(0, 1, 0)) * ux;
    let d = c(0, 0, 1) + (c(1, 0, 1) - c(0, 0, 1)) * ux;
    let e = c(0, 1, 1) + (c(1, 1, 1) - c(0, 1, 1)) * ux;
    let ab = a + (b - a) * uy;
    let de = d + (e - d) * uy;
    ab + (de - ab) * uz
}

fn fbm3(x: f32, y: f32, z: f32, seed: u64, octaves: u32) -> f32 {
    let mut sum = 0.0;
    let mut amplitude = 1.0;
    let mut total = 0.0;
    let (mut fx, mut fy, mut fz) = (x, y, z);
    for _ in 0..octaves {
        sum += value_noise_3d(fx, fy, fz, seed) * amplitude;
        total += amplitude;
        amplitude *= 0.5;
        fx *= 2.0;
        fy *= 2.0;
        fz *= 2.0;
    }
    sum / total
}

fn fbm2(x: f32, z: f32, seed: u64, octaves: u32) -> f32 {
    let mut sum = 0.0;
    let mut amplitude = 1.0;
    let mut total = 0.0;
    let mut frequency_x = x;
    let mut frequency_z = z;
    for _ in 0..octaves {
        sum += value_noise_2d(frequency_x, frequency_z, seed) * amplitude;
        total += amplitude;
        amplitude *= 0.5;
        frequency_x *= 2.0;
        frequency_z *= 2.0;
    }
    sum / total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::BlockRegistry;

    fn generator(seed: u64) -> TerrainGenerator {
        let registry = BlockRegistry::builtin();
        let blocks = TerrainBlocks::from_registry(&registry).unwrap();
        TerrainGenerator::new(seed, WorldHeight::new(256).unwrap(), blocks)
    }

    #[test]
    fn caves_carve_air_pockets_below_surface() {
        let terrain = generator(42);
        let stone = crate::block::BlockRegistry::builtin()
            .by_name("stone")
            .unwrap()
            .0;
        let mut cave_found = false;
        'search: for cx in -32..=32 {
            for cz in -32..=32 {
                let pos = ChunkPos::new(cx, cz);
                if terrain.surface_height(cx * 16 + 8, cz * 16 + 8) < SEA_LEVEL + 8 {
                    continue;
                }
                let chunk = terrain.generate(pos);
                for sy in 0..6 {
                    for index in 0..4096 {
                        if chunk.sections[sy].blocks()[index] == stone {
                            let y = (sy * 16) + (index >> 8);
                            let z = (index >> 4) & 15;
                            let x = index & 15;
                            let depth_below = terrain.surface_height(
                                cx * 16 + (x as i32),
                                cz * 16 + (z as i32),
                            ) - (y as i32);
                            if depth_below > 8 {
                                let below = chunk.get_block(crate::BlockPos::new(
                                    cx * 16 + (x as i32),
                                    (y as i32) - 4,
                                    cz * 16 + (z as i32),
                                ));
                                if below == 0 {
                                    cave_found = true;
                                    break 'search;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(cave_found, "expected a cave air pocket near spawn");
    }

    #[test]
    fn trees_grow_in_forest_chunks() {
        let terrain = generator(42);
        let log = crate::block::BlockRegistry::builtin().by_name("log").unwrap().0;
        let mut found = false;
        'search: for cx in -64..=64 {
            for cz in -64..=64 {
                let pos = ChunkPos::new(cx, cz);
                if terrain.biome_at(cx * 16 + 8, cz * 16 + 8) != Biome::Forest {
                    continue;
                }
                let chunk = terrain.generate(pos);
                for sy in 2..12 {
                    for index in 0..4096 {
                        if chunk.sections[sy].blocks()[index] == log {
                            found = true;
                            break 'search;
                        }
                    }
                }
            }
        }
        assert!(found, "expected logs in forest chunks");
    }

    #[test]
    fn generation_is_deterministic_per_seed() {
        let a = generator(42);
        let b = generator(42);
        let c = generator(43);
        let chunk_a = a.generate(ChunkPos::new(3, -7));
        assert_eq!(chunk_a.blocks_flat(), b.generate(ChunkPos::new(3, -7)).blocks_flat());
        assert_ne!(
            chunk_a.blocks_flat(),
            c.generate(ChunkPos::new(3, -7)).blocks_flat()
        );
    }

    #[test]
    fn generated_columns_have_bedrock_floor_and_air_ceiling() {
        let terrain = generator(42);
        let chunk = terrain.generate(ChunkPos::new(0, 0));
        assert_eq!(chunk.get_block(crate::BlockPos::new(5, 0, 5)), 6);
        assert_eq!(chunk.get_block(crate::BlockPos::new(5, 255, 5)), 0);
        assert!(!chunk.sections[0].is_empty());
        assert!(chunk.sections[15].is_empty());
    }

    #[test]
    fn low_terrain_fills_with_sea_water() {
        let terrain = generator(42);
        let water = crate::block::BlockRegistry::builtin()
            .by_name("water")
            .unwrap()
            .0;

        let mut low_column = None;
        'search: for cx in -64..=64 {
            for cz in -64..=64 {
                if terrain.surface_height(cx * 16 + 8, cz * 16 + 8) < SEA_LEVEL {
                    low_column = Some(ChunkPos::new(cx, cz));
                    break 'search;
                }
            }
        }
        let Some(pos) = low_column else {
            panic!("expected at least one below-sea column in range");
        };

        let chunk = terrain.generate(pos);
        let column = pos.block_origin();
        assert_eq!(
            chunk.get_block(crate::BlockPos::new(column.x + 8, SEA_LEVEL, column.z + 8)),
            water,
            "sea level must be filled with water"
        );
    }

    #[test]
    fn heights_stay_in_bounds() {
        let generator = generator(7);
        for x in -500..500 {
            for z in -500..500 {
                let h = generator.surface_height(x, z);
                assert!((1..=254).contains(&h), "h={h} at ({x},{z})");
            }
        }
    }
}
