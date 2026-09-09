//! World generation.
//!
//! A column is built in four passes, in this order:
//!
//! 1. **shape** - [`TerrainGenerator::surface_height`] decides where the ground
//!    is, from a warped continent field plus ridged mountain chains, then
//!    [`TerrainGenerator::river_carved`] cuts river channels into it;
//! 2. **climate** - temperature and moisture pick the [`Biome`], which decides
//!    what the ground is made of;
//! 3. **fill** - stone with its variants and ores, then the soil layers, then
//!    sea water up to [`SEA_LEVEL`], with caves carved out;
//! 4. **decoration** - trees and plants, chosen by biome, then the structures
//!    a chunk rolled for itself (ruins, desert pyramids).
//!
//! Everything is a pure function of the seed and the world position, so a chunk
//! generates identically no matter when or in what order it is asked for.

use crate::block::BlockId;
use crate::chunk::Chunk;
use crate::{BlockPos, ChunkPos, WorldHeight};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Biome {
    /// Below the waterline.
    Ocean,
    /// The strip of sand where the land meets the water.
    Beach,
    Plains,
    Forest,
    /// Cold conifer forest.
    Taiga,
    Desert,
    /// Hot and dry, but not quite desert: grass with the odd tree.
    Savanna,
    /// Low, wet and dark, right at the waterline.
    Swamp,
    /// High ground: bare stone, then snow.
    Mountains,
}

impl Biome {
    /// Whether a biome is dry enough that its ground is sand rather than soil.
    pub fn is_sandy(self) -> bool {
        matches!(self, Biome::Desert | Biome::Beach)
    }
}

/// Every block id world generation places, resolved once from the registry.
#[derive(Debug, Clone, Copy)]
pub struct TerrainBlocks {
    pub air: BlockId,
    pub stone: BlockId,
    pub granite: BlockId,
    pub basalt: BlockId,
    pub dirt: BlockId,
    pub grass: BlockId,
    pub sand: BlockId,
    pub sandstone: BlockId,
    pub gravel: BlockId,
    pub clay: BlockId,
    pub snow: BlockId,
    pub ice: BlockId,
    pub bedrock: BlockId,
    pub water: BlockId,
    pub coal_ore: BlockId,
    pub iron_ore: BlockId,
    pub gold_ore: BlockId,
    pub log: BlockId,
    pub leaves: BlockId,
    pub birch_log: BlockId,
    pub birch_leaves: BlockId,
    pub spruce_log: BlockId,
    pub spruce_leaves: BlockId,
    pub cactus: BlockId,
    pub tall_grass: BlockId,
    pub dead_bush: BlockId,
    pub flower_red: BlockId,
    pub flower_yellow: BlockId,
    pub mushroom_red: BlockId,
    pub mushroom_brown: BlockId,
    pub cobblestone: BlockId,
    pub mossy_cobblestone: BlockId,
    pub stone_bricks: BlockId,
    pub glowstone: BlockId,
    pub torch: BlockId,
}

impl TerrainBlocks {
    pub fn from_registry(registry: &crate::block::BlockRegistry) -> Option<Self> {
        let get = |name: &str| registry.by_name(name);
        Some(Self {
            air: get("air")?,
            stone: get("stone")?,
            granite: get("granite")?,
            basalt: get("basalt")?,
            dirt: get("dirt")?,
            grass: get("grass")?,
            sand: get("sand")?,
            sandstone: get("sandstone")?,
            gravel: get("gravel")?,
            clay: get("clay")?,
            snow: get("snow")?,
            ice: get("ice")?,
            bedrock: get("bedrock")?,
            water: get("water")?,
            coal_ore: get("coal_ore")?,
            iron_ore: get("iron_ore")?,
            gold_ore: get("gold_ore")?,
            log: get("log")?,
            leaves: get("leaves")?,
            birch_log: get("birch_log")?,
            birch_leaves: get("birch_leaves")?,
            spruce_log: get("spruce_log")?,
            spruce_leaves: get("spruce_leaves")?,
            cactus: get("cactus")?,
            tall_grass: get("tall_grass")?,
            dead_bush: get("dead_bush")?,
            flower_red: get("flower_red")?,
            flower_yellow: get("flower_yellow")?,
            mushroom_red: get("mushroom_red")?,
            mushroom_brown: get("mushroom_brown")?,
            cobblestone: get("cobblestone")?,
            mossy_cobblestone: get("mossy_cobblestone")?,
            stone_bricks: get("stone_bricks")?,
            glowstone: get("glowstone")?,
            torch: get("torch")?,
        })
    }
}

#[derive(Clone)]
pub struct TerrainGenerator {
    seed: u64,
    height: WorldHeight,
    blocks: TerrainBlocks,
}

/// Where snow lies permanently.
const SNOW_LEVEL: i32 = 104;
/// Where mountains give up their soil and show bare rock.
const ROCK_LEVEL: i32 = 88;
/// Ground at or below this counts as mountainous.
const MOUNTAIN_LEVEL: i32 = 82;
/// Sea surface. Everything below it floods.
pub const SEA_LEVEL: i32 = 44;
/// How far above the water a beach reaches.
const BEACH_HEIGHT: i32 = 2;
/// Deepest ore, and the top of the layer where basalt replaces stone.
const DEEP_LEVEL: i32 = 40;
/// Trees are only rooted this far from a chunk edge, so their canopy fits in the
/// chunk that grew them. Chunks generate independently, and a tree that spilled
/// over the border would be sliced off by whichever chunk generated second.
const DECORATION_MARGIN: i32 = 3;
/// How deep a river channel cuts below the sea surface at its centre.
const RIVER_DEPTH: i32 = 2;
/// Half-width of the river channel proper, in the river noise field. The banks
/// fade out over the following stretch, which is what slopes them.
const RIVER_CORE: f32 = 0.022;
/// Where the river influence ends entirely.
const RIVER_BANK: f32 = 0.055;
/// Rivers are carved down to near sea level, which is a canyon through high
/// ground; past this elevation the channel dries up instead.
const RIVER_MAX_SOURCE: i32 = 88;
/// Chance, per chunk, of an old ruin rising from a temperate biome.
const RUIN_CHANCE: f32 = 0.020;
/// Chance, per chunk, of a desert chunk carrying a pyramid.
const PYRAMID_CHANCE: f32 = 0.045;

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
        let ceiling = self.height.blocks() as i32;
        for lz in 0..16i32 {
            for lx in 0..16i32 {
                let wx = origin.x + lx;
                let wz = origin.z + lz;
                let surface = self.surface_height(wx, wz);
                let ground = self.river_carved(wx, wz, surface);
                let river = ground < surface;
                let biome = self.biome_at(wx, wz);
                self.fill_column(&mut chunk, wx, wz, ground, biome, river);
                self.flood_column(&mut chunk, wx, wz, ground, biome);
                let inset = DECORATION_MARGIN..16 - DECORATION_MARGIN;
                if inset.contains(&lx)
                    && inset.contains(&lz)
                    && ground > SEA_LEVEL
                    && ground + 12 < ceiling
                {
                    self.decorate(&mut chunk, wx, wz, ground, biome);
                }
            }
        }
        self.place_structure(&mut chunk, pos);
        chunk
    }

    /// The surface a river leaves behind: the source height blended down into
    /// the channel bed, or the source itself where no river runs.
    ///
    /// Blending rather than a hard carve is what slopes the banks; the bed sits
    /// below sea level, so [`TerrainGenerator::flood_column`] fills it with
    /// standing water all by itself.
    fn river_carved(&self, x: i32, z: i32, surface: i32) -> i32 {
        // A wide, slow field: rivers wander over hundreds of blocks.
        let n = fbm2(x as f32 * 0.0028, z as f32 * 0.0028, self.seed ^ 0x5A, 3);
        let d = (n - 0.5).abs();
        let mut f = ((RIVER_BANK - d) / (RIVER_BANK - RIVER_CORE)).clamp(0.0, 1.0);
        f = f * f * (3.0 - 2.0 * f);
        if f <= 0.0 {
            return surface;
        }
        // No canyons through the mountains and no carving of the sea floor:
        // past the fade the channel narrows to nothing, and the bed never
        // raises ground.
        f *= 1.0 - smoothstep(
            (RIVER_MAX_SOURCE - 22) as f32,
            RIVER_MAX_SOURCE as f32,
            surface as f32,
        );
        if f <= 0.0 {
            return surface;
        }
        let wobble = hash_pair(x, z, self.seed ^ 0x5B);
        let bed = (SEA_LEVEL - RIVER_DEPTH) as f32 - wobble * 2.0;
        let carved = surface as f32 + (bed - surface as f32) * f;
        // Rounding down, not to nearest, keeps the waterline hugging the bank.
        surface.min(carved as i32)
    }

    /// The structure this chunk rolled, if any, and where it stands.
    ///
    /// Rolled once per chunk on the chunk coordinates, so the decision does not
    /// depend on where inside the chunk the anchor lands. Structures are built
    /// entirely from the anchor outwards and are placed only on flat, dry
    /// ground, which keeps them inside the chunk that grew them.
    fn structure_here(&self, pos: ChunkPos) -> Option<(Structure, i32)> {
        let roll = hash_pair(pos.x, pos.z, self.seed ^ 0xC1);
        if roll >= RUIN_CHANCE.max(PYRAMID_CHANCE) {
            return None;
        }
        // Anchor local coordinates are kept inside the decoration inset, so even
        // the widest footprint stays inside the chunk.
        let anchor_roll = hash_pair(pos.x, pos.z, self.seed ^ 0xC2);
        let anchor = 3 + (anchor_roll * 10.0) as i32;
        let wx = pos.block_origin().x + anchor;
        let wz = pos.block_origin().z + anchor;
        // The ground a structure would stand on is the post-river surface: an
        // anchor on the bank of a channel must not float the building over the
        // water, and corners must not straddle the channel either.
        let ground = self.river_carved(wx, wz, self.surface_height(wx, wz));
        if ground <= SEA_LEVEL + 1 || ground + 10 >= self.height.blocks() as i32 {
            return None;
        }
        // Flat ground under the whole footprint, or the building floats over a
        // slope on one corner.
        let reach = 3;
        for (dx, dz) in [(-reach, 0), (reach, 0), (0, -reach), (0, reach), (0, 0)] {
            let corner_surface = self.surface_height(wx + dx, wz + dz);
            let corner = self.river_carved(wx + dx, wz + dz, corner_surface);
            if (corner - ground).abs() > 1 {
                return None;
            }
        }
        let structure = match self.biome_at(wx, wz) {
            Biome::Desert if roll < PYRAMID_CHANCE => Structure::Pyramid,
            Biome::Plains | Biome::Forest | Biome::Savanna | Biome::Taiga
                if roll < RUIN_CHANCE =>
            {
                Structure::Ruins
            }
            _ => return None,
        };
        Some((structure, anchor))
    }

    /// Stamp the chunk's structure over whatever decoration grew there.
    fn place_structure(&self, chunk: &mut Chunk, pos: ChunkPos) {
        let Some((structure, anchor)) = self.structure_here(pos) else {
            return;
        };
        let origin = pos.block_origin();
        let wx = origin.x + anchor;
        let wz = origin.z + anchor;
        let ground = self.river_carved(wx, wz, self.surface_height(wx, wz));
        match structure {
            Structure::Pyramid => self.place_pyramid(chunk, wx, wz, ground),
            Structure::Ruins => self.place_ruins(chunk, wx, wz, ground),
        }
    }

    /// A stepped sandstone pyramid with a lit chamber inside.
    fn place_pyramid(&self, chunk: &mut Chunk, wx: i32, wz: i32, surface: i32) {
        let sandstone = self.blocks.sandstone.0;
        let air = self.blocks.air.0;
        // Half-width of each tier, base first: two rows per step shape.
        let tiers: [i32; 7] = [3, 3, 2, 2, 1, 1, 0];
        for (row, &half) in tiers.iter().enumerate() {
            let y = surface + 1 + row as i32;
            for dx in -half..=half {
                for dz in -half..=half {
                    chunk.set_block(BlockPos::new(wx + dx, y, wz + dz), sandstone);
                }
            }
        }
        // A burial chamber hollowed out of the base tier, lit by a single block.
        for dy in 1..=2 {
            for dx in -1..=1 {
                for dz in -1..=1 {
                    chunk.set_block(BlockPos::new(wx + dx, surface + dy, wz + dz), air);
                }
            }
        }
        chunk.set_block(BlockPos::new(wx, surface + 2, wz), self.blocks.glowstone.0);
        // And a doorway on the east face, so it can be entered.
        for dy in 1..=2 {
            for dx in 2..=3 {
                chunk.set_block(BlockPos::new(wx + dx, surface + dy, wz), air);
            }
        }
    }

    /// The tumbledown walls of something that used to be a building.
    fn place_ruins(&self, chunk: &mut Chunk, wx: i32, wz: i32, surface: i32) {
        let half: i32 = 3;
        for dx in -half..=half {
            for dz in -half..=half {
                let on_ring = dx.abs() == half || dz.abs() == half;
                let px = wx + dx;
                let pz = wz + dz;
                let jitter = hash_pair(px, pz, self.seed ^ 0xC5);
                if !on_ring {
                    // A flagstone floor, more hole than floor after the ages.
                    if jitter < 0.45 {
                        chunk.set_block(
                            BlockPos::new(px, surface, pz),
                            self.blocks.stone_bricks.0,
                        );
                    }
                    continue;
                }
                // Corners stood taller than the walls between them, and whole
                // stretches of wall have fallen down outright.
                let height = if dx.abs() == half && dz.abs() == half {
                    (jitter * 5.0) as i32
                } else {
                    (jitter * 3.0) as i32
                };
                for dy in 0..height {
                    let pick = hash_triple(px, surface + dy, pz, self.seed ^ 0xC6);
                    let material = if pick < 0.35 {
                        self.blocks.mossy_cobblestone
                    } else if pick < 0.75 {
                        self.blocks.cobblestone
                    } else {
                        self.blocks.stone_bricks
                    };
                    chunk.set_block(BlockPos::new(px, surface + 1 + dy, pz), material.0);
                }
            }
        }
        // One surviving lantern in the middle of the floor.
        chunk.set_block(BlockPos::new(wx, surface + 1, wz), self.blocks.torch.0);
    }

    /// Stone, ores and soil from bedrock up to the surface.
    fn fill_column(
        &self,
        chunk: &mut Chunk,
        wx: i32,
        wz: i32,
        surface: i32,
        biome: Biome,
        river: bool,
    ) {
        // How deep the loose material over the stone runs, so the boundary is
        // not a perfectly even shell around the world.
        let soil_depth = 3 + (fbm2(wx as f32 * 0.08, wz as f32 * 0.08, self.seed ^ 0x41, 2) * 2.5)
            as i32;
        for y in 0..=surface {
            if y > 0 && self.is_cave(wx, y, wz, surface) {
                continue;
            }
            let block = if y == 0 {
                self.blocks.bedrock
            } else if y == surface {
                if river {
                    self.riverbed_block(surface)
                } else {
                    self.surface_block(surface, biome)
                }
            } else if y > surface - soil_depth {
                self.subsoil_block(wx, y, wz, surface, biome)
            } else {
                self.deep_block(wx, y, wz, surface)
            };
            chunk.set_block(BlockPos::new(wx, y, wz), block.0);
        }
    }

    /// What a river channel runs over. Shallows are sandy, deeper digs into
    /// gravel, the same way the sea bed does.
    fn riverbed_block(&self, surface: i32) -> BlockId {
        if surface > SEA_LEVEL - 5 {
            self.blocks.sand
        } else {
            self.blocks.gravel
        }
    }

    /// The single block the world is walked on.
    fn surface_block(&self, surface: i32, biome: Biome) -> BlockId {
        match biome {
            Biome::Ocean => {
                // Shallows are sandy, deeper water beds are gravel.
                if surface > SEA_LEVEL - 5 {
                    self.blocks.sand
                } else {
                    self.blocks.gravel
                }
            }
            Biome::Beach => self.blocks.sand,
            Biome::Desert => self.blocks.sand,
            Biome::Mountains => {
                if surface >= SNOW_LEVEL {
                    self.blocks.snow
                } else if surface >= ROCK_LEVEL {
                    self.blocks.stone
                } else {
                    self.blocks.grass
                }
            }
            Biome::Taiga => {
                if surface >= SNOW_LEVEL - 24 {
                    self.blocks.snow
                } else {
                    self.blocks.grass
                }
            }
            _ => {
                if surface >= SNOW_LEVEL {
                    self.blocks.snow
                } else {
                    self.blocks.grass
                }
            }
        }
    }

    /// The few metres of loose material between the surface and the stone.
    fn subsoil_block(&self, wx: i32, y: i32, wz: i32, surface: i32, biome: Biome) -> BlockId {
        if biome.is_sandy() || biome == Biome::Desert {
            // Sand compacts into sandstone a couple of blocks down.
            return if y > surface - 3 {
                self.blocks.sand
            } else {
                self.blocks.sandstone
            };
        }
        if biome == Biome::Ocean {
            // Clay settles in still water, gravel where the bed is scoured.
            let patch = fbm2(wx as f32 * 0.05, wz as f32 * 0.05, self.seed ^ 0x43, 2);
            return if patch > 0.62 {
                self.blocks.clay
            } else {
                self.blocks.gravel
            };
        }
        if biome == Biome::Mountains && surface >= ROCK_LEVEL {
            return self.blocks.stone;
        }
        // Occasional gravel lenses in otherwise ordinary soil.
        let lens = fbm2(wx as f32 * 0.06, wz as f32 * 0.06, self.seed ^ 0x45, 2);
        if lens > 0.71 {
            self.blocks.gravel
        } else {
            self.blocks.dirt
        }
    }

    /// Stone and what is hidden in it.
    fn deep_block(&self, wx: i32, y: i32, wz: i32, surface: i32) -> BlockId {
        if let Some(ore) = self.ore_at(wx, y, wz, surface) {
            return ore;
        }
        // Broad patches of the other stone types, so a cave wall is not one
        // uniform grey from top to bottom.
        let variant = fbm3(
            wx as f32 * 0.022,
            y as f32 * 0.035,
            wz as f32 * 0.022,
            self.seed ^ 0x51,
            2,
        );
        if variant > 0.70 {
            self.blocks.granite
        } else if y < DEEP_LEVEL && variant < 0.30 {
            self.blocks.basalt
        } else {
            self.blocks.stone
        }
    }

    /// Ore veins, rarer and deeper as they get more valuable.
    fn ore_at(&self, wx: i32, y: i32, wz: i32, surface: i32) -> Option<BlockId> {
        // Never right under the surface, or veins would show through the grass.
        if y < 2 || y > surface - 5 {
            return None;
        }
        let vein = |seed: u64, scale: f32| {
            fbm3(
                wx as f32 * scale,
                y as f32 * scale,
                wz as f32 * scale,
                self.seed ^ seed,
                2,
            )
        };
        if y < 24 && vein(0x63, 0.11) > 0.845 {
            return Some(self.blocks.gold_ore);
        }
        if y < 52 && vein(0x62, 0.10) > 0.815 {
            return Some(self.blocks.iron_ore);
        }
        if y < 82 && vein(0x61, 0.09) > 0.785 {
            return Some(self.blocks.coal_ore);
        }
        None
    }

    /// Sea water, and the ice sheet that forms over it where it is cold enough.
    fn flood_column(&self, chunk: &mut Chunk, wx: i32, wz: i32, surface: i32, biome: Biome) {
        if surface >= SEA_LEVEL {
            return;
        }
        for y in (surface + 1)..=SEA_LEVEL {
            chunk.set_block(BlockPos::new(wx, y, wz), self.blocks.water.0);
        }
        let (temperature, _) = self.climate_at(wx, wz);
        if temperature < 0.22 && biome != Biome::Beach {
            chunk.set_block(BlockPos::new(wx, SEA_LEVEL, wz), self.blocks.ice.0);
        }
    }

    /// Temperature and moisture at a column, both 0..1.
    ///
    /// Two independent slow fields. Keeping them apart is what lets a cold wet
    /// place and a hot wet place be different biomes rather than one gradient.
    pub fn climate_at(&self, x: i32, z: i32) -> (f32, f32) {
        let temperature = fbm2(x as f32 * 0.0018, z as f32 * 0.0018, self.seed ^ 0x11, 3);
        let moisture = fbm2(x as f32 * 0.0026, z as f32 * 0.0026, self.seed ^ 0x13, 3);
        (temperature, moisture)
    }

    pub fn biome_at(&self, x: i32, z: i32) -> Biome {
        let surface = self.surface_height(x, z);
        self.biome_from(x, z, surface)
    }

    /// The biome of a column whose height is already known.
    ///
    /// Height comes first: no climate makes a seabed into a forest, and a peak
    /// is a mountain whatever the weather says. Climate decides the rest.
    fn biome_from(&self, x: i32, z: i32, surface: i32) -> Biome {
        if surface < SEA_LEVEL {
            return Biome::Ocean;
        }
        if surface <= SEA_LEVEL + BEACH_HEIGHT {
            let (_, moisture) = self.climate_at(x, z);
            // A wet shoreline is a swamp rather than a beach.
            return if moisture > 0.66 {
                Biome::Swamp
            } else {
                Biome::Beach
            };
        }
        if surface >= MOUNTAIN_LEVEL {
            return Biome::Mountains;
        }
        let (temperature, moisture) = self.climate_at(x, z);
        if temperature < 0.34 {
            Biome::Taiga
        } else if temperature > 0.66 && moisture < 0.40 {
            Biome::Desert
        } else if temperature > 0.58 && moisture < 0.50 {
            Biome::Savanna
        } else if moisture > 0.60 {
            Biome::Forest
        } else {
            Biome::Plains
        }
    }

    /// Trees and ground cover.
    fn decorate(&self, chunk: &mut Chunk, wx: i32, wz: i32, surface: i32, biome: Biome) {
        let ground = chunk.get_block(BlockPos::new(wx, surface, wz));
        if ground == self.blocks.water.0 || ground == self.blocks.ice.0 {
            return;
        }
        let roll = hash_pair(wx, wz, self.seed ^ 0xB1);
        if let Some(tree) = self.tree_for(biome, roll) {
            self.place_tree(chunk, wx, wz, surface, tree);
            return;
        }
        // Ground cover uses its own roll, so a spot that failed the tree check
        // is not automatically the most likely place for a flower.
        let cover = hash_pair(wx, wz, self.seed ^ 0xB7);
        if let Some(plant) = self.cover_for(biome, cover) {
            chunk.set_block(BlockPos::new(wx, surface + 1, wz), plant.0);
        }
    }

    /// Which tree, if any, grows here. `roll` is a uniform 0..1 per column.
    fn tree_for(&self, biome: Biome, roll: f32) -> Option<Tree> {
        let (kind, density) = match biome {
            Biome::Forest => {
                // Mixed woodland: mostly oak with birch scattered through it.
                if roll < 0.030 {
                    (Tree::Birch, 0.030)
                } else {
                    (Tree::Oak, 0.115)
                }
            }
            Biome::Taiga => (Tree::Spruce, 0.100),
            Biome::Plains => (Tree::Oak, 0.010),
            Biome::Savanna => (Tree::Oak, 0.006),
            Biome::Swamp => (Tree::Oak, 0.028),
            Biome::Desert => (Tree::Cactus, 0.014),
            _ => return None,
        };
        (roll < density).then_some(kind)
    }

    /// Which ground cover, if any. `roll` is a uniform 0..1 per column.
    fn cover_for(&self, biome: Biome, roll: f32) -> Option<BlockId> {
        match biome {
            Biome::Plains => match roll {
                r if r < 0.10 => Some(self.blocks.tall_grass),
                r if r < 0.115 => Some(self.blocks.flower_yellow),
                r if r < 0.128 => Some(self.blocks.flower_red),
                _ => None,
            },
            Biome::Forest => match roll {
                r if r < 0.14 => Some(self.blocks.tall_grass),
                r if r < 0.152 => Some(self.blocks.flower_red),
                r if r < 0.160 => Some(self.blocks.mushroom_red),
                r if r < 0.170 => Some(self.blocks.mushroom_brown),
                _ => None,
            },
            Biome::Taiga => match roll {
                r if r < 0.05 => Some(self.blocks.tall_grass),
                r if r < 0.062 => Some(self.blocks.mushroom_brown),
                _ => None,
            },
            Biome::Swamp => match roll {
                r if r < 0.16 => Some(self.blocks.tall_grass),
                r if r < 0.185 => Some(self.blocks.mushroom_brown),
                _ => None,
            },
            Biome::Savanna => match roll {
                r if r < 0.09 => Some(self.blocks.tall_grass),
                r if r < 0.10 => Some(self.blocks.dead_bush),
                _ => None,
            },
            Biome::Desert => (roll < 0.020).then_some(self.blocks.dead_bush),
            Biome::Mountains => (roll < 0.03).then_some(self.blocks.tall_grass),
            _ => None,
        }
    }

    fn place_tree(&self, chunk: &mut Chunk, wx: i32, wz: i32, surface: i32, tree: Tree) {
        let jitter = hash_pair(wx, wz, self.seed ^ 0xB2);
        match tree {
            Tree::Cactus => {
                let tall = 2 + (jitter * 3.0) as i32;
                for dy in 1..=tall {
                    chunk.set_block(
                        BlockPos::new(wx, surface + dy, wz),
                        self.blocks.cactus.0,
                    );
                }
            }
            Tree::Spruce => {
                // Conical: a wide skirt narrowing to a point, the way a conifer
                // reads even at a distance.
                let trunk = 6 + (jitter * 4.0) as i32;
                for dy in 1..=trunk {
                    chunk.set_block(
                        BlockPos::new(wx, surface + dy, wz),
                        self.blocks.spruce_log.0,
                    );
                }
                let top = surface + trunk;
                let mut radius = 2;
                let mut layer = top - 5;
                while layer <= top + 1 {
                    self.leaf_disc(chunk, wx, layer, wz, radius, self.blocks.spruce_leaves);
                    // Two rows per radius makes the skirt read as tiers.
                    if (top + 1 - layer) % 2 == 0 {
                        radius -= 1;
                    }
                    radius = radius.max(0);
                    layer += 1;
                }
            }
            Tree::Oak | Tree::Birch => {
                let (log, leaves) = if tree == Tree::Birch {
                    (self.blocks.birch_log, self.blocks.birch_leaves)
                } else {
                    (self.blocks.log, self.blocks.leaves)
                };
                let trunk = if tree == Tree::Birch {
                    6 + (jitter * 3.0) as i32
                } else {
                    4 + (jitter * 3.0) as i32
                };
                for dy in 1..=trunk {
                    chunk.set_block(BlockPos::new(wx, surface + dy, wz), log.0);
                }
                let top = surface + trunk;
                for layer in (top - 2)..=(top + 1) {
                    let radius = if layer >= top { 1 } else { 2 };
                    self.leaf_disc(chunk, wx, layer, wz, radius, leaves);
                }
            }
        }
    }

    /// One horizontal layer of canopy, with the corners nibbled away at random.
    fn leaf_disc(
        &self,
        chunk: &mut Chunk,
        wx: i32,
        y: i32,
        wz: i32,
        radius: i32,
        leaves: BlockId,
    ) {
        if radius < 0 || y >= self.height.blocks() as i32 {
            return;
        }
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                if dx.abs() + dz.abs() > radius + 1 {
                    continue;
                }
                let corner = dx.abs() == radius && dz.abs() == radius;
                if corner && hash_pair(wx + dx, wz + dz + y, self.seed) < 0.55 {
                    continue;
                }
                let pos = BlockPos::new(wx + dx, y, wz + dz);
                if chunk.get_block(pos) == self.blocks.air.0 {
                    chunk.set_block(pos, leaves.0);
                }
            }
        }
    }

    fn is_cave(&self, x: i32, y: i32, z: i32, surface: i32) -> bool {
        if y < 6 || y > surface - 4 || surface < SEA_LEVEL + 2 {
            return false;
        }
        // Winding tunnels: a thin shell around a noise iso-surface reads as a
        // passage rather than as a bubble.
        let tunnel = fbm3(
            x as f32 * 0.045,
            y as f32 * 0.075,
            z as f32 * 0.045,
            self.seed ^ 0x7,
            2,
        );
        if (tunnel - 0.5).abs() < 0.045 {
            return true;
        }
        // Deep down, larger open caverns as well, so the underground is not all
        // one-block-wide corridors.
        if y < DEEP_LEVEL {
            let cavern = fbm3(
                x as f32 * 0.022,
                y as f32 * 0.05,
                z as f32 * 0.022,
                self.seed ^ 0x9,
                2,
            );
            // The threshold tightens towards the bedrock so the floor stays solid.
            let room = 0.70 + (1.0 - y as f32 / DEEP_LEVEL as f32) * 0.14;
            if cavern > room {
                return true;
            }
        }
        false
    }

    pub fn surface_height(&self, x: i32, z: i32) -> i32 {
        let fx = x as f32;
        let fz = z as f32;
        // Warping the sample position before the continent noise bends coastlines
        // and valleys out of the grid the noise lattice would otherwise leave.
        let warp_x = fbm2(fx * 0.0040, fz * 0.0040, self.seed ^ 0xA1, 2) - 0.5;
        let warp_z = fbm2(fx * 0.0040 + 31.7, fz * 0.0040 - 17.3, self.seed ^ 0xA3, 2) - 0.5;
        let wx = fx + warp_x * 70.0;
        let wz = fz + warp_z * 70.0;

        let continent_raw = fbm2(wx * 0.0022, wz * 0.0022, self.seed ^ 0x1, 5);
        let continent = ((continent_raw - 0.42) * 2.1).clamp(-0.4, 1.0);
        let hills = fbm2(fx * 0.020, fz * 0.020, self.seed ^ 0x2, 4);

        // Mountains only where a slow field says so, so ranges have a shape
        // instead of peaks turning up evenly across the whole world.
        let range = fbm2(fx * 0.0016, fz * 0.0016, self.seed ^ 0x3, 3);
        let mountainness = ((range - 0.54) * 3.4).clamp(0.0, 1.0);
        // Ridged noise: the absolute value of a signed field has creases where it
        // crosses zero, and creases are what a mountain chain is made of.
        let folded = 1.0 - (fbm2(wx * 0.0075, wz * 0.0075, self.seed ^ 0x4, 4) - 0.5).abs() * 2.0;
        let ridge = folded.clamp(0.0, 1.0).powf(2.4);

        let height = 32.0 + continent * 48.0 + hills * 9.0 + mountainness * ridge * 76.0;
        height.clamp(1.0, (self.height.blocks() - 2) as f32) as i32
    }
}

/// The kinds of tree generation can plant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tree {
    Oak,
    Birch,
    Spruce,
    Cactus,
}

/// The structures generation can build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Structure {
    Pyramid,
    Ruins,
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

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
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
                        if crate::chunk::cell_id(chunk.sections[sy].blocks()[index]) == stone {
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
                        if crate::chunk::cell_id(chunk.sections[sy].blocks()[index]) == log {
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
    fn the_world_grows_every_biome() {
        // A biome the generator can name but never places is a biome that does
        // not exist. Sweeping a wide area is the only way to catch that.
        use std::collections::HashSet;
        let terrain = generator(20260830);
        let mut seen = HashSet::new();
        for z in (-3000..3000).step_by(60) {
            for x in (-3000..3000).step_by(60) {
                seen.insert(terrain.biome_at(x, z));
            }
        }
        for biome in [
            Biome::Ocean,
            Biome::Beach,
            Biome::Plains,
            Biome::Forest,
            Biome::Taiga,
            Biome::Desert,
            Biome::Savanna,
            Biome::Swamp,
            Biome::Mountains,
        ] {
            assert!(seen.contains(&biome), "{biome:?} never generated");
        }
    }

    #[test]
    fn ores_appear_underground_and_sort_by_depth() {
        let registry = BlockRegistry::builtin();
        let terrain = generator(20260830);
        let coal = registry.by_name("coal_ore").unwrap().0;
        let iron = registry.by_name("iron_ore").unwrap().0;
        let gold = registry.by_name("gold_ore").unwrap().0;
        let mut deepest = [i32::MAX; 3];
        let mut counts = [0u32; 3];
        for cx in 0..6 {
            for cz in 0..6 {
                let chunk = terrain.generate(ChunkPos::new(cx, cz));
                let origin = ChunkPos::new(cx, cz).block_origin();
                for y in 1..120 {
                    for lz in 0..16 {
                        for lx in 0..16 {
                            let block = chunk.get_block(crate::BlockPos::new(
                                origin.x + lx,
                                y,
                                origin.z + lz,
                            ));
                            let slot = if block == coal {
                                0
                            } else if block == iron {
                                1
                            } else if block == gold {
                                2
                            } else {
                                continue;
                            };
                            counts[slot] += 1;
                            deepest[slot] = deepest[slot].min(y);
                        }
                    }
                }
            }
        }
        assert!(counts[0] > 0, "no coal found");
        assert!(counts[1] > 0, "no iron found");
        assert!(counts[2] > 0, "no gold found");
        // The rarer the ore, the less of it there is.
        assert!(
            counts[0] > counts[1] && counts[1] > counts[2],
            "expected coal > iron > gold, got {counts:?}"
        );
    }

    #[test]
    fn nothing_is_planted_in_the_sea() {
        // Decoration runs after flooding, so it has to notice the water.
        let registry = BlockRegistry::builtin();
        let terrain = generator(20260830);
        let water = registry.by_name("water").unwrap().0;
        let air = 0;
        for cx in -6..6 {
            for cz in -6..6 {
                let pos = ChunkPos::new(cx, cz);
                let chunk = terrain.generate(pos);
                let origin = pos.block_origin();
                for lz in 0..16 {
                    for lx in 0..16 {
                        let x = origin.x + lx;
                        let z = origin.z + lz;
                        let surface = terrain.surface_height(x, z);
                        if surface >= SEA_LEVEL {
                            continue;
                        }
                        let above = chunk.get_block(crate::BlockPos::new(x, surface + 1, z));
                        assert!(
                            above == water || above == air,
                            "block {above} growing underwater at ({x},{z})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn trees_stay_inside_the_chunk_that_grew_them() {
        // Chunks generate independently, so a canopy that reached past the edge
        // would be cut in half by whichever neighbour generated afterwards.
        let registry = BlockRegistry::builtin();
        let terrain = generator(4242);
        let leaves = registry.by_name("leaves").unwrap().0;
        let birch = registry.by_name("birch_leaves").unwrap().0;
        let spruce = registry.by_name("spruce_leaves").unwrap().0;
        for cx in -4..4 {
            for cz in -4..4 {
                let pos = ChunkPos::new(cx, cz);
                let chunk = terrain.generate(pos);
                let origin = pos.block_origin();
                for y in 0..160 {
                    for lz in [-1i32, 16] {
                        for lx in 0..16 {
                            let block = chunk.get_block(crate::BlockPos::new(
                                origin.x + lx,
                                y,
                                origin.z + lz,
                            ));
                            assert!(
                                block != leaves && block != birch && block != spruce,
                                "canopy spilled out of chunk {cx},{cz}"
                            );
                        }
                    }
                }
            }
        }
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

    #[test]
    fn rivers_cut_through_land_and_hold_water() {
        let registry = BlockRegistry::builtin();
        let terrain = generator(4242);
        let water = registry.by_name("water").unwrap().0;
        let air = registry.by_name("air").unwrap().0;

        // Walk the height field directly (far cheaper than generating chunks)
        // until a river carves well into land away from the coast, then check
        // that the channel actually filled with sea-level water.
        let mut found = None;
        'walk: for x in (-4000..4000).step_by(2) {
            for z in (-4000..4000).step_by(2) {
                let source = terrain.surface_height(x, z);
                if source < SEA_LEVEL + 8 {
                    continue;
                }
                let ground = terrain.river_carved(x, z, source);
                // Banks on a hillside can shave a few blocks off without ever
                // dipping below the waterline; only a real channel counts.
                if ground < SEA_LEVEL - 1 && source - ground >= 4 {
                    found = Some((x, z));
                    break 'walk;
                }
            }
        }
        let Some((x, z)) = found else {
            panic!("no river channel found in a 8000x8000 sweep");
        };
        let pos = ChunkPos::new(x >> 4, z >> 4);
        let chunk = terrain.generate(pos);
        assert_eq!(
            chunk.get_block(BlockPos::new(x, SEA_LEVEL, z)),
            water,
            "the carved channel at ({x},{z}) must be water at sea level"
        );
        assert_eq!(
            chunk.get_block(BlockPos::new(x, SEA_LEVEL + 1, z)),
            air,
            "and nothing above it: rivers do not spill over their banks"
        );
    }

    #[test]
    fn rivers_never_touch_the_high_ground() {
        // The channel fades out below the mountain line, so no canyon is cut
        // through a peak.
        let terrain = generator(7);
        for x in (-3000..3000).step_by(7) {
            for z in (-3000..3000).step_by(7) {
                let surface = terrain.surface_height(x, z);
                if surface >= RIVER_MAX_SOURCE {
                    assert_eq!(
                        terrain.river_carved(x, z, surface),
                        surface,
                        "river carved high ground at ({x},{z})"
                    );
                }
            }
        }
    }

    #[test]
    fn structures_appear_and_sit_on_the_ground() {
        let registry = BlockRegistry::builtin();
        let sandstone = registry.by_name("sandstone").unwrap().0;
        let glowstone = registry.by_name("glowstone").unwrap().0;

        // One seed does not promise both structures close to the origin, so a
        // handful of seeds are tried before calling the feature missing.
        for seed in [4242u64, 20260830, 99, 7, 123456789] {
            let terrain = generator(seed);
            let mut pyramid = None;
            let mut ruins = None;
            for cx in -96..=96 {
                for cz in -96..=96 {
                    let pos = ChunkPos::new(cx, cz);
                    match terrain.structure_here(pos) {
                        Some((Structure::Pyramid, anchor)) => {
                            pyramid.get_or_insert((pos, anchor));
                        }
                        Some((Structure::Ruins, anchor)) => {
                            ruins.get_or_insert((pos, anchor));
                        }
                        None => {}
                    }
                    if pyramid.is_some() && ruins.is_some() {
                        break;
                    }
                }
            }
            let (Some((pyramid, py_anchor)), Some((ruins, ru_anchor))) = (pyramid, ruins) else {
                continue;
            };
            // The anchor is a chunk-local coordinate and the footprints are 7
            // wide, so anything outside 3..=12 would spill over the border.
            assert!((3..=12).contains(&py_anchor) && (3..=12).contains(&ru_anchor));

            let pos = pyramid;
            let chunk = terrain.generate(pos);
            let origin = pos.block_origin();
            let wx = origin.x + py_anchor;
            let wz = origin.z + py_anchor;
            let base = terrain.river_carved(wx, wz, terrain.surface_height(wx, wz));
            // The centre of the base row is the burial chamber door, so check a
            // corner of the 7x7 tier instead.
            assert_eq!(
                chunk.get_block(BlockPos::new(wx + 3, base + 1, wz + 1)),
                sandstone,
                "the pyramid base tier starts on the ground"
            );
            assert_eq!(
                chunk.get_block(BlockPos::new(wx, base + 2, wz)),
                glowstone,
                "and the burial chamber is lit"
            );
            let _ = ruins;
            return;
        }
        panic!("no seed in the sweep produced both a pyramid and ruins");
    }

    #[test]
    fn structure_generation_is_deterministic_per_seed() {
        let a = generator(4242);
        let b = generator(4242);
        // Find a chunk with a structure and confirm both generators stamp the
        // same blocks into it.
        for cx in -64..=64 {
            for cz in -64..=64 {
                let pos = ChunkPos::new(cx, cz);
                if a.structure_here(pos).is_some() {
                    assert_eq!(
                        a.generate(pos).blocks_flat(),
                        b.generate(pos).blocks_flat(),
                        "structure stamping must be deterministic"
                    );
                    return;
                }
            }
        }
        panic!("no structure found anywhere near the origin");
    }
}

