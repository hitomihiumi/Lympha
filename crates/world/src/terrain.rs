use crate::block::BlockId;
use crate::chunk::Chunk;
use crate::{ChunkPos, WorldHeight};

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
                let sandy = surface < SAND_LEVEL;
                for y in 0..=surface {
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
            }
        }
        chunk
    }

    pub fn surface_height(&self, x: i32, z: i32) -> i32 {
        let continent_raw = fbm2(x as f32 * 0.0045, z as f32 * 0.0045, self.seed ^ 0x1, 4);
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
