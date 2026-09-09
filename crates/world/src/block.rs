#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(pub u16);

impl BlockId {
    pub const AIR: BlockId = BlockId(0);

    pub const fn is_air(self) -> bool {
        self.0 == 0
    }
}

pub const FACE_COUNT: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    PosX = 0,
    NegX = 1,
    PosY = 2,
    NegY = 3,
    PosZ = 4,
    NegZ = 5,
}

impl Face {
    pub const ALL: [Face; FACE_COUNT] = [
        Face::PosX,
        Face::NegX,
        Face::PosY,
        Face::NegY,
        Face::PosZ,
        Face::NegZ,
    ];

    pub const fn normal(self) -> [i32; 3] {
        match self {
            Face::PosX => [1, 0, 0],
            Face::NegX => [-1, 0, 0],
            Face::PosY => [0, 1, 0],
            Face::NegY => [0, -1, 0],
            Face::PosZ => [0, 0, 1],
            Face::NegZ => [0, 0, -1],
        }
    }
}

pub type TileId = u8;

pub const TILE_GRASS_TOP: TileId = 0;
pub const TILE_GRASS_SIDE: TileId = 1;
pub const TILE_DIRT: TileId = 2;
pub const TILE_STONE: TileId = 3;
pub const TILE_SAND: TileId = 4;
pub const TILE_SNOW: TileId = 5;
pub const TILE_BEDROCK: TileId = 6;
pub const TILE_PLANKS: TileId = 7;
pub const TILE_WATER: TileId = 8;
pub const TILE_TALL_GRASS: TileId = 9;
pub const TILE_LOG: TileId = 10;
pub const TILE_LOG_TOP: TileId = 11;
pub const TILE_LEAVES: TileId = 12;
pub const TILE_GLOWSTONE: TileId = 13;

pub const TILE_GRAVEL: TileId = 14;
pub const TILE_CLAY: TileId = 15;
pub const TILE_SANDSTONE_TOP: TileId = 16;
pub const TILE_SANDSTONE_SIDE: TileId = 17;
pub const TILE_COBBLESTONE: TileId = 18;
pub const TILE_MOSSY_COBBLESTONE: TileId = 19;
pub const TILE_STONE_BRICKS: TileId = 20;
pub const TILE_BRICKS: TileId = 21;
pub const TILE_GRANITE: TileId = 22;
pub const TILE_BASALT: TileId = 23;
pub const TILE_OBSIDIAN: TileId = 24;
pub const TILE_COAL_ORE: TileId = 25;
pub const TILE_IRON_ORE: TileId = 26;
pub const TILE_GOLD_ORE: TileId = 27;
pub const TILE_GLASS: TileId = 28;
pub const TILE_ICE: TileId = 29;
pub const TILE_BIRCH_LOG: TileId = 30;
pub const TILE_BIRCH_LOG_TOP: TileId = 31;
pub const TILE_BIRCH_LEAVES: TileId = 32;
pub const TILE_SPRUCE_LOG: TileId = 33;
pub const TILE_SPRUCE_LOG_TOP: TileId = 34;
pub const TILE_SPRUCE_LEAVES: TileId = 35;
pub const TILE_CACTUS_SIDE: TileId = 36;
pub const TILE_CACTUS_TOP: TileId = 37;
pub const TILE_DEAD_BUSH: TileId = 38;
pub const TILE_FLOWER_RED: TileId = 39;
pub const TILE_FLOWER_YELLOW: TileId = 40;
pub const TILE_MUSHROOM_RED: TileId = 41;
pub const TILE_MUSHROOM_BROWN: TileId = 42;
pub const TILE_TORCH: TileId = 43;

/// Every tile the engine ships, by the name a mod refers to it with.
///
/// One table instead of a match arm per tile, so `tile_by_name` and the list a
/// mod can print can never drift apart.
pub const TILE_NAMES: [(&str, TileId); 44] = [
    ("grass_top", TILE_GRASS_TOP),
    ("grass_side", TILE_GRASS_SIDE),
    ("dirt", TILE_DIRT),
    ("stone", TILE_STONE),
    ("sand", TILE_SAND),
    ("snow", TILE_SNOW),
    ("bedrock", TILE_BEDROCK),
    ("planks", TILE_PLANKS),
    ("water", TILE_WATER),
    ("tall_grass", TILE_TALL_GRASS),
    ("log", TILE_LOG),
    ("log_top", TILE_LOG_TOP),
    ("leaves", TILE_LEAVES),
    ("glowstone", TILE_GLOWSTONE),
    ("gravel", TILE_GRAVEL),
    ("clay", TILE_CLAY),
    ("sandstone_top", TILE_SANDSTONE_TOP),
    ("sandstone_side", TILE_SANDSTONE_SIDE),
    ("cobblestone", TILE_COBBLESTONE),
    ("mossy_cobblestone", TILE_MOSSY_COBBLESTONE),
    ("stone_bricks", TILE_STONE_BRICKS),
    ("bricks", TILE_BRICKS),
    ("granite", TILE_GRANITE),
    ("basalt", TILE_BASALT),
    ("obsidian", TILE_OBSIDIAN),
    ("coal_ore", TILE_COAL_ORE),
    ("iron_ore", TILE_IRON_ORE),
    ("gold_ore", TILE_GOLD_ORE),
    ("glass", TILE_GLASS),
    ("ice", TILE_ICE),
    ("birch_log", TILE_BIRCH_LOG),
    ("birch_log_top", TILE_BIRCH_LOG_TOP),
    ("birch_leaves", TILE_BIRCH_LEAVES),
    ("spruce_log", TILE_SPRUCE_LOG),
    ("spruce_log_top", TILE_SPRUCE_LOG_TOP),
    ("spruce_leaves", TILE_SPRUCE_LEAVES),
    ("cactus_side", TILE_CACTUS_SIDE),
    ("cactus_top", TILE_CACTUS_TOP),
    ("dead_bush", TILE_DEAD_BUSH),
    ("flower_red", TILE_FLOWER_RED),
    ("flower_yellow", TILE_FLOWER_YELLOW),
    ("mushroom_red", TILE_MUSHROOM_RED),
    ("mushroom_brown", TILE_MUSHROOM_BROWN),
    ("torch", TILE_TORCH),
];

pub fn tile_by_name(name: &str) -> Option<TileId> {
    TILE_NAMES
        .iter()
        .find(|(tile_name, _)| *tile_name == name)
        .map(|(_, tile)| *tile)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockBox {
    pub from: [f32; 3],
    pub to: [f32; 3],
}

impl BlockBox {
    pub const fn new(from: [f32; 3], to: [f32; 3]) -> Self {
        Self { from, to }
    }

    pub const FULL: BlockBox = BlockBox::new([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);

    /// Fraction of its block cell this box fills, 0.0 to 1.0.
    pub fn volume(&self) -> f32 {
        let extent = |axis: usize| (self.to[axis] - self.from[axis]).clamp(0.0, 1.0);
        extent(0) * extent(1) * extent(2)
    }
}

#[derive(Debug, Clone)]
pub enum BlockModel {
    Cube,
    Boxes(Vec<(BlockBox, [Option<TileId>; FACE_COUNT])>),
    Cross(TileId),
}

impl BlockModel {
    pub fn box_with_all_tiles(
        bx: BlockBox,
        tile: TileId,
    ) -> (BlockBox, [Option<TileId>; FACE_COUNT]) {
        (bx, [Some(tile); FACE_COUNT])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderLayer {
    Opaque,
    Transparent,
}

/// Which inventory tab a block belongs to.
///
/// Purely presentational: the client groups the block palette by it, and a mod
/// can steer where its blocks land. Builtin blocks all name one explicitly, so
/// [`BlockCategory::Misc`] is reserved for mod blocks that never said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlockCategory {
    /// Ground materials: soil, sand, water, ice.
    Natural,
    /// Stone, its worked variants and the ores.
    Stone,
    /// Logs and planks.
    Wood,
    /// Things built *from* materials: slabs, stairs, glass.
    Building,
    /// Growing things: leaves, plants, flowers.
    Plants,
    /// Blocks whose job is to shine.
    Light,
    #[default]
    Misc,
}

impl BlockCategory {
    /// The name a mod uses in `register_block{ category = "..." }`.
    pub const MOD_NAMES: [(&'static str, BlockCategory); 6] = [
        ("natural", BlockCategory::Natural),
        ("stone", BlockCategory::Stone),
        ("wood", BlockCategory::Wood),
        ("building", BlockCategory::Building),
        ("plants", BlockCategory::Plants),
        ("light", BlockCategory::Light),
    ];

    pub fn from_mod_name(name: &str) -> Option<Self> {
        Self::MOD_NAMES
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, category)| *category)
    }
}

use thiserror::Error;

#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("block `{0}` is already registered")]
    DuplicateName(String),
}

#[derive(Debug, Clone)]
pub struct BlockDef {
    pub id: BlockId,
    pub name: String,
    pub opaque: bool,
    pub solid: bool,
    pub textures: [TileId; FACE_COUNT],
    pub model: BlockModel,
    pub render_layer: RenderLayer,
    pub emissive: f32,
    /// Inventory tab the block is listed under.
    pub category: BlockCategory,
    /// A flowing liquid: the mesher lowers its surface by the state level
    /// (plan B1) and the terrain generator floods with it.
    pub fluid: bool,
}

impl BlockDef {
    /// How much of a sun ray this block swallows, 0 (clear) to 255 (solid).
    ///
    /// Derived from the shape a block already declares, so a block a mod adds
    /// casts a sensible shadow without having to say anything extra. A solid
    /// cube stops the ray outright; a transparent layer such as water only
    /// tints it; a cross-shaped plant is nearly invisible to the sun; and a
    /// partial box shape blocks in proportion to how much of its cell it fills.
    pub fn shadow_opacity(&self) -> u8 {
        if self.id.is_air() {
            return 0;
        }
        if self.opaque {
            return 255;
        }
        match &self.model {
            BlockModel::Cross(_) => 26,
            BlockModel::Boxes(boxes) => {
                let filled: f32 = boxes.iter().map(|(shape, _)| shape.volume()).sum();
                (filled.clamp(0.0, 1.0) * 235.0) as u8
            }
            BlockModel::Cube => match self.render_layer {
                RenderLayer::Transparent => 46,
                // A full cube that is still not opaque is foliage: light leaks
                // between the leaves, but a canopy of it does shade the ground.
                RenderLayer::Opaque => 176,
            },
        }
    }

    pub fn new(
        id: u16,
        name: impl Into<String>,
        opaque: bool,
        solid: bool,
        textures: [TileId; FACE_COUNT],
    ) -> Self {
        Self {
            id: BlockId(id),
            name: name.into(),
            opaque,
            solid,
            textures,
            model: BlockModel::Cube,
            render_layer: RenderLayer::Opaque,
            emissive: 0.0,
            category: BlockCategory::default(),
            fluid: false,
        }
    }

    pub fn with_model(mut self, model: BlockModel) -> Self {
        self.model = model;
        self
    }

    pub fn with_render_layer(mut self, layer: RenderLayer) -> Self {
        self.render_layer = layer;
        self
    }

    pub fn with_emissive(mut self, emissive: f32) -> Self {
        self.emissive = emissive.clamp(0.0, 1.0);
        self
    }

    pub fn with_category(mut self, category: BlockCategory) -> Self {
        self.category = category;
        self
    }

    pub fn with_fluid(mut self, fluid: bool) -> Self {
        self.fluid = fluid;
        self
    }

    fn uniform(id: u16, name: &'static str, tile: TileId) -> Self {
        Self::new(id, name, true, true, [tile; FACE_COUNT])
    }

    fn top_sides_bottom(
        id: u16,
        name: &'static str,
        top: TileId,
        side: TileId,
        bottom: TileId,
    ) -> Self {
        Self::new(id, name, true, true, [side, side, top, bottom, side, side])
    }
}

pub struct BlockRegistry {
    defs: Vec<BlockDef>,
    by_name: std::collections::HashMap<String, BlockId>,
    /// How many of the defs are builtin rather than added by `register`.
    builtin_len: usize,
}

/// The inventory tab of every builtin block, by registry name.
const BUILTIN_CATEGORIES: [(&str, BlockCategory); 43] = [
    // ground ------------------------------------------------------------
    ("dirt", BlockCategory::Natural),
    ("grass", BlockCategory::Natural),
    ("sand", BlockCategory::Natural),
    ("snow", BlockCategory::Natural),
    ("gravel", BlockCategory::Natural),
    ("clay", BlockCategory::Natural),
    ("sandstone", BlockCategory::Natural),
    ("ice", BlockCategory::Natural),
    ("water", BlockCategory::Natural),
    // stone ---------------------------------------------------------------
    ("stone", BlockCategory::Stone),
    ("bedrock", BlockCategory::Stone),
    ("cobblestone", BlockCategory::Stone),
    ("mossy_cobblestone", BlockCategory::Stone),
    ("stone_bricks", BlockCategory::Stone),
    ("bricks", BlockCategory::Stone),
    ("granite", BlockCategory::Stone),
    ("basalt", BlockCategory::Stone),
    ("obsidian", BlockCategory::Stone),
    ("coal_ore", BlockCategory::Stone),
    ("iron_ore", BlockCategory::Stone),
    ("gold_ore", BlockCategory::Stone),
    // wood ----------------------------------------------------------------
    ("log", BlockCategory::Wood),
    ("birch_log", BlockCategory::Wood),
    ("spruce_log", BlockCategory::Wood),
    ("planks", BlockCategory::Wood),
    // built ---------------------------------------------------------------
    ("slab_stone", BlockCategory::Building),
    ("slab_wood", BlockCategory::Building),
    ("stairs_stone", BlockCategory::Building),
    ("stairs_wood", BlockCategory::Building),
    ("fence_wood", BlockCategory::Building),
    ("glass", BlockCategory::Building),
    // plants --------------------------------------------------------------
    ("leaves", BlockCategory::Plants),
    ("birch_leaves", BlockCategory::Plants),
    ("spruce_leaves", BlockCategory::Plants),
    ("cactus", BlockCategory::Plants),
    ("tall_grass", BlockCategory::Plants),
    ("dead_bush", BlockCategory::Plants),
    ("flower_red", BlockCategory::Plants),
    ("flower_yellow", BlockCategory::Plants),
    ("mushroom_red", BlockCategory::Plants),
    ("mushroom_brown", BlockCategory::Plants),
    // light ---------------------------------------------------------------
    ("glowstone", BlockCategory::Light),
    ("torch", BlockCategory::Light),
];

impl BlockRegistry {
    pub fn builtin() -> Self {
        let mut defs = vec![
            BlockDef::new(0, "air", false, false, [0; FACE_COUNT]),
            BlockDef::uniform(1, "stone", TILE_STONE),
            BlockDef::uniform(2, "dirt", TILE_DIRT),
            BlockDef::top_sides_bottom(3, "grass", TILE_GRASS_TOP, TILE_GRASS_SIDE, TILE_DIRT),
            BlockDef::uniform(4, "sand", TILE_SAND),
            BlockDef::uniform(5, "snow", TILE_SNOW),
            BlockDef::uniform(6, "bedrock", TILE_BEDROCK),
            BlockDef::new(
                7,
                "water",
                false,
                false,
                [TILE_WATER; FACE_COUNT],
            )
            .with_render_layer(RenderLayer::Transparent)
            .with_fluid(true),
            BlockDef::new(8, "slab_stone", false, true, [TILE_STONE; FACE_COUNT]).with_model(
                BlockModel::Boxes(vec![BlockModel::box_with_all_tiles(
                    BlockBox::new([0.0, 0.0, 0.0], [1.0, 0.5, 1.0]),
                    TILE_STONE,
                )]),
            ),
            BlockDef::new(9, "fence_wood", false, true, [TILE_PLANKS; FACE_COUNT]).with_model(
                BlockModel::Boxes(vec![
                    BlockModel::box_with_all_tiles(
                        BlockBox::new([0.375, 0.0, 0.375], [0.625, 1.0, 0.625]),
                        TILE_PLANKS,
                    ),
                    BlockModel::box_with_all_tiles(
                        BlockBox::new([0.0, 0.75, 0.375], [1.0, 1.0, 0.625]),
                        TILE_PLANKS,
                    ),
                    BlockModel::box_with_all_tiles(
                        BlockBox::new([0.375, 0.75, 0.0], [0.625, 1.0, 1.0]),
                        TILE_PLANKS,
                    ),
                ]),
            ),
            BlockDef::new(10, "tall_grass", false, false, [TILE_TALL_GRASS; FACE_COUNT])
                .with_model(BlockModel::Cross(TILE_TALL_GRASS)),
            BlockDef {
                id: BlockId(11),
                name: "log".into(),
                opaque: true,
                solid: true,
                textures: [
                    TILE_LOG,
                    TILE_LOG,
                    TILE_LOG_TOP,
                    TILE_LOG_TOP,
                    TILE_LOG,
                    TILE_LOG,
                ],
                model: BlockModel::Cube,
                render_layer: RenderLayer::Opaque,
                emissive: 0.0,
                category: BlockCategory::default(),
                fluid: false,
            },
            BlockDef::new(12, "leaves", false, true, [TILE_LEAVES; FACE_COUNT]),
            BlockDef::new(13, "glowstone", true, true, [TILE_GLOWSTONE; FACE_COUNT])
                .with_emissive(1.0),
            // --- stone family -------------------------------------------
            BlockDef::uniform(14, "cobblestone", TILE_COBBLESTONE),
            BlockDef::uniform(15, "mossy_cobblestone", TILE_MOSSY_COBBLESTONE),
            BlockDef::uniform(16, "stone_bricks", TILE_STONE_BRICKS),
            BlockDef::uniform(17, "bricks", TILE_BRICKS),
            BlockDef::uniform(18, "granite", TILE_GRANITE),
            BlockDef::uniform(19, "basalt", TILE_BASALT),
            BlockDef::uniform(20, "obsidian", TILE_OBSIDIAN),
            // --- ores ----------------------------------------------------
            BlockDef::uniform(21, "coal_ore", TILE_COAL_ORE),
            BlockDef::uniform(22, "iron_ore", TILE_IRON_ORE),
            BlockDef::uniform(23, "gold_ore", TILE_GOLD_ORE),
            // --- loose ground --------------------------------------------
            BlockDef::uniform(24, "gravel", TILE_GRAVEL),
            BlockDef::uniform(25, "clay", TILE_CLAY),
            BlockDef::top_sides_bottom(
                26,
                "sandstone",
                TILE_SANDSTONE_TOP,
                TILE_SANDSTONE_SIDE,
                TILE_SANDSTONE_TOP,
            ),
            BlockDef::uniform(27, "ice", TILE_ICE),
            // --- built -----------------------------------------------------
            BlockDef::uniform(28, "planks", TILE_PLANKS),
            // Glass is a cut-out, not a blended layer: the transparent pass is
            // the water pass, waves and all, which is not what a window wants.
            BlockDef::new(29, "glass", false, true, [TILE_GLASS; FACE_COUNT]),
            BlockDef::new(30, "slab_wood", false, true, [TILE_PLANKS; FACE_COUNT]).with_model(
                BlockModel::Boxes(vec![BlockModel::box_with_all_tiles(
                    BlockBox::new([0.0, 0.0, 0.0], [1.0, 0.5, 1.0]),
                    TILE_PLANKS,
                )]),
            ),
            BlockDef::new(31, "stairs_stone", false, true, [TILE_STONE; FACE_COUNT]).with_model(
                BlockModel::Boxes(vec![
                    BlockModel::box_with_all_tiles(
                        BlockBox::new([0.0, 0.0, 0.0], [1.0, 0.5, 1.0]),
                        TILE_STONE,
                    ),
                    BlockModel::box_with_all_tiles(
                        BlockBox::new([0.0, 0.5, 0.5], [1.0, 1.0, 1.0]),
                        TILE_STONE,
                    ),
                ]),
            ),
            BlockDef::new(32, "stairs_wood", false, true, [TILE_PLANKS; FACE_COUNT]).with_model(
                BlockModel::Boxes(vec![
                    BlockModel::box_with_all_tiles(
                        BlockBox::new([0.0, 0.0, 0.0], [1.0, 0.5, 1.0]),
                        TILE_PLANKS,
                    ),
                    BlockModel::box_with_all_tiles(
                        BlockBox::new([0.0, 0.5, 0.5], [1.0, 1.0, 1.0]),
                        TILE_PLANKS,
                    ),
                ]),
            ),
            // A post with a flame on top. Not solid, so you can walk through it.
            BlockDef::new(33, "torch", false, false, [TILE_TORCH; FACE_COUNT])
                .with_model(BlockModel::Boxes(vec![BlockModel::box_with_all_tiles(
                    BlockBox::new([0.44, 0.0, 0.44], [0.56, 0.62, 0.56]),
                    TILE_TORCH,
                )]))
                .with_emissive(0.85),
            // --- other trees ------------------------------------------------
            BlockDef::top_sides_bottom(
                34,
                "birch_log",
                TILE_BIRCH_LOG_TOP,
                TILE_BIRCH_LOG,
                TILE_BIRCH_LOG_TOP,
            ),
            BlockDef::new(35, "birch_leaves", false, true, [TILE_BIRCH_LEAVES; FACE_COUNT]),
            BlockDef::top_sides_bottom(
                36,
                "spruce_log",
                TILE_SPRUCE_LOG_TOP,
                TILE_SPRUCE_LOG,
                TILE_SPRUCE_LOG_TOP,
            ),
            BlockDef::new(37, "spruce_leaves", false, true, [TILE_SPRUCE_LEAVES; FACE_COUNT]),
            // --- plants ------------------------------------------------------
            // Inset by a pixel on each side, the way a cactus is never quite as
            // wide as its cell.
            BlockDef::new(38, "cactus", false, true, [TILE_CACTUS_SIDE; FACE_COUNT]).with_model(
                BlockModel::Boxes(vec![(
                    BlockBox::new([0.0625, 0.0, 0.0625], [0.9375, 1.0, 0.9375]),
                    [
                        Some(TILE_CACTUS_SIDE),
                        Some(TILE_CACTUS_SIDE),
                        Some(TILE_CACTUS_TOP),
                        Some(TILE_CACTUS_TOP),
                        Some(TILE_CACTUS_SIDE),
                        Some(TILE_CACTUS_SIDE),
                    ],
                )]),
            ),
            BlockDef::new(39, "dead_bush", false, false, [TILE_DEAD_BUSH; FACE_COUNT])
                .with_model(BlockModel::Cross(TILE_DEAD_BUSH)),
            BlockDef::new(40, "flower_red", false, false, [TILE_FLOWER_RED; FACE_COUNT])
                .with_model(BlockModel::Cross(TILE_FLOWER_RED)),
            BlockDef::new(41, "flower_yellow", false, false, [TILE_FLOWER_YELLOW; FACE_COUNT])
                .with_model(BlockModel::Cross(TILE_FLOWER_YELLOW)),
            BlockDef::new(42, "mushroom_red", false, false, [TILE_MUSHROOM_RED; FACE_COUNT])
                .with_model(BlockModel::Cross(TILE_MUSHROOM_RED)),
            BlockDef::new(43, "mushroom_brown", false, false, [TILE_MUSHROOM_BROWN; FACE_COUNT])
                .with_model(BlockModel::Cross(TILE_MUSHROOM_BROWN)),
        ];
        // Categories ride in one table rather than on every constructor line,
        // so the palette grouping can be read (and audited) in one place.
        for def in &mut defs {
            if let Some((_, category)) =
                BUILTIN_CATEGORIES.iter().find(|(name, _)| *name == def.name)
            {
                def.category = *category;
            }
        }
        let builtin_len = defs.len();
        let mut by_name = std::collections::HashMap::new();
        for def in &defs {
            by_name.insert(def.name.clone(), def.id);
        }
        Self {
            defs,
            by_name,
            builtin_len,
        }
    }

    pub fn register(&mut self, def: BlockDef) -> Result<BlockId, RegistryError> {
        if self.by_name.contains_key(&def.name) {
            return Err(RegistryError::DuplicateName(def.name));
        }
        let id = BlockId(self.defs.len() as u16);
        self.by_name.insert(def.name.clone(), id);
        self.defs.push(BlockDef { id, ..def });
        Ok(id)
    }

    pub fn by_name(&self, name: &str) -> Option<BlockId> {
        self.by_name.get(name).copied()
    }

    /// How many blocks are builtin; ids from here on belong to mods.
    pub fn builtin_count(&self) -> usize {
        self.builtin_len
    }

    /// Whether a block was added by a mod rather than shipped with the engine.
    pub fn is_mod_block(&self, id: BlockId) -> bool {
        id.0 as usize >= self.builtin_len
    }

    pub fn name_of(&self, id: BlockId) -> &str {
        &self.defs[id.0 as usize].name
    }

    #[inline]
    pub fn def(&self, id: BlockId) -> &BlockDef {
        &self.defs[id.0 as usize]
    }

    #[inline]
    pub fn is_opaque(&self, id: BlockId) -> bool {
        self.defs[id.0 as usize].opaque
    }

    /// Whether this block is a flowing liquid whose surface sits below the
    /// top of its cell.
    #[inline]
    pub fn is_fluid(&self, id: BlockId) -> bool {
        self.defs[id.0 as usize].fluid
    }

    /// Shadow opacity of every registered block, indexed by id.
    ///
    /// Built once and handed to the renderer's voxel upload, which touches
    /// every block of a chunk column and cannot afford a lookup per voxel.
    pub fn shadow_opacity_table(&self) -> Vec<u8> {
        self.defs.iter().map(BlockDef::shadow_opacity).collect()
    }

    #[inline]
    pub fn texture(&self, id: BlockId, face: Face) -> TileId {
        self.defs[id.0 as usize].textures[face as usize]
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_opacity_follows_the_shape_a_block_declares() {
        let registry = BlockRegistry::builtin();
        let opacity = |name: &str| {
            registry.def(registry.by_name(name).unwrap()).shadow_opacity()
        };
        assert_eq!(opacity("air"), 0, "air stops nothing");
        assert_eq!(opacity("stone"), 255, "a solid cube stops everything");
        let leaves = opacity("leaves");
        let water = opacity("water");
        let grass = opacity("tall_grass");
        let slab = opacity("slab_stone");
        let fence = opacity("fence_wood");
        // Thin shapes barely shade; a leaf canopy shades a lot but never fully.
        assert!(
            grass < slab && fence < slab && water < slab && slab < leaves && leaves < 255,
            "expected the thin shapes under a slab, and a slab under leaves, got              grass={grass} water={water} fence={fence} slab={slab} leaves={leaves}"
        );
        assert_eq!(
            registry.shadow_opacity_table().len(),
            registry.len(),
            "the table covers every registered block"
        );
    }

    #[test]
    fn builtin_registry_resolves_names() {
        let registry = BlockRegistry::builtin();
        assert_eq!(registry.by_name("air"), Some(BlockId(0)));
        assert_eq!(registry.by_name("grass"), Some(BlockId(3)));
        assert!(registry.by_name("nope").is_none());
    }

    #[test]
    fn grass_face_tiles_differ() {
        let registry = BlockRegistry::builtin();
        let grass = registry.by_name("grass").unwrap();
        assert_eq!(registry.texture(grass, Face::PosY), TILE_GRASS_TOP);
        assert_eq!(registry.texture(grass, Face::NegY), TILE_DIRT);
        assert_eq!(registry.texture(grass, Face::PosX), TILE_GRASS_SIDE);
    }

    #[test]
    fn register_extends_registry_and_rejects_duplicates() {
        let mut registry = BlockRegistry::builtin();
        let builtin_count = registry.len();
        let id = registry
            .register(BlockDef::new(
                0,
                "glow_brick",
                true,
                true,
                [TILE_STONE; FACE_COUNT],
            ))
            .expect("new block");
        assert_eq!(
            id,
            BlockId(builtin_count as u16),
            "a mod block takes the next free id"
        );
        assert_eq!(registry.by_name("glow_brick"), Some(id));
        assert_eq!(registry.name_of(id), "glow_brick");
        let dup = registry.register(BlockDef::new(0, "glow_brick", true, true, [0; FACE_COUNT]));
        assert!(matches!(dup, Err(RegistryError::DuplicateName(_))));
    }

    #[test]
    fn builtin_ids_match_their_position() {
        // Block ids are what save files store, so the id a definition declares
        // has to be the slot it actually lands in. Getting one wrong would
        // silently swap two materials in every loaded world.
        let registry = BlockRegistry::builtin();
        for (index, def) in registry.defs.iter().enumerate() {
            assert_eq!(
                def.id,
                BlockId(index as u16),
                "block `{}` declares id {} but sits at {index}",
                def.name,
                def.id.0
            );
        }
    }

    #[test]
    fn every_builtin_tile_has_a_name() {
        // A tile a mod cannot name is a tile a mod cannot use.
        let registry = BlockRegistry::builtin();
        for def in registry.defs.iter() {
            for tile in def.textures {
                assert!(
                    TILE_NAMES.iter().any(|(_, id)| *id == tile),
                    "block `{}` uses tile {tile}, which has no name",
                    def.name
                );
            }
        }
    }

    #[test]
    fn tile_names_resolve() {
        assert_eq!(tile_by_name("stone"), Some(TILE_STONE));
        assert_eq!(tile_by_name("grass_side"), Some(TILE_GRASS_SIDE));
        assert!(tile_by_name("unknown").is_none());
    }

    #[test]
    fn every_builtin_block_has_a_named_category() {
        let registry = BlockRegistry::builtin();
        for def in registry.defs.iter().skip(1) {
            assert_ne!(
                def.category,
                BlockCategory::Misc,
                "builtin block `{}` never picked a category",
                def.name
            );
        }
        assert_eq!(
            BUILTIN_CATEGORIES.len(),
            registry.builtin_count() - 1,
            "the category table must cover every non-air builtin exactly"
        );
        // A mod block takes the next id and, with no category of its own,
        // falls into Misc.
        let registry = {
            let mut registry = BlockRegistry::builtin();
            registry
                .register(BlockDef::new(0, "mod_block", true, true, [0; FACE_COUNT]))
                .unwrap();
            registry
        };
        assert!(registry.is_mod_block(BlockId(registry.builtin_count() as u16)));
        assert_eq!(
            registry.def(registry.by_name("mod_block").unwrap()).category,
            BlockCategory::Misc
        );
        assert_eq!(BlockCategory::from_mod_name("light"), Some(BlockCategory::Light));
        assert_eq!(BlockCategory::from_mod_name("nonsense"), None);
    }
}
