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

pub fn tile_by_name(name: &str) -> Option<TileId> {
    match name {
        "grass_top" => Some(TILE_GRASS_TOP),
        "grass_side" => Some(TILE_GRASS_SIDE),
        "dirt" => Some(TILE_DIRT),
        "stone" => Some(TILE_STONE),
        "sand" => Some(TILE_SAND),
        "snow" => Some(TILE_SNOW),
        "bedrock" => Some(TILE_BEDROCK),
        "planks" => Some(TILE_PLANKS),
        "water" => Some(TILE_WATER),
        "tall_grass" => Some(TILE_TALL_GRASS),
        "log" => Some(TILE_LOG),
        "log_top" => Some(TILE_LOG_TOP),
        "leaves" => Some(TILE_LEAVES),
        "glowstone" => Some(TILE_GLOWSTONE),
        _ => None,
    }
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
}

impl BlockRegistry {
    pub fn builtin() -> Self {
        let defs = vec![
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
            .with_render_layer(RenderLayer::Transparent),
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
            },
            BlockDef::new(12, "leaves", false, true, [TILE_LEAVES; FACE_COUNT]),
            BlockDef::new(13, "glowstone", true, true, [TILE_GLOWSTONE; FACE_COUNT])
                .with_emissive(1.0),
        ];
        let mut by_name = std::collections::HashMap::new();
        for def in &defs {
            by_name.insert(def.name.clone(), def.id);
        }
        Self { defs, by_name }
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
        let id = registry
            .register(BlockDef::new(
                0,
                "glow_brick",
                true,
                true,
                [TILE_STONE; FACE_COUNT],
            ))
            .expect("new block");
        assert_eq!(id, BlockId(14));
        assert_eq!(registry.by_name("glow_brick"), Some(id));
        assert_eq!(registry.name_of(id), "glow_brick");
        let dup = registry.register(BlockDef::new(0, "glow_brick", true, true, [0; FACE_COUNT]));
        assert!(matches!(dup, Err(RegistryError::DuplicateName(_))));
    }

    #[test]
    fn tile_names_resolve() {
        assert_eq!(tile_by_name("stone"), Some(TILE_STONE));
        assert_eq!(tile_by_name("grass_side"), Some(TILE_GRASS_SIDE));
        assert!(tile_by_name("unknown").is_none());
    }
}
