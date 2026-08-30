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
}

impl BlockDef {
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
        }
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

pub fn tile_by_name(name: &str) -> Option<TileId> {
    match name {
        "grass_top" => Some(TILE_GRASS_TOP),
        "grass_side" => Some(TILE_GRASS_SIDE),
        "dirt" => Some(TILE_DIRT),
        "stone" => Some(TILE_STONE),
        "sand" => Some(TILE_SAND),
        "snow" => Some(TILE_SNOW),
        "bedrock" => Some(TILE_BEDROCK),
        _ => None,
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
            .register(BlockDef::new(0, "glow_brick", true, true, [TILE_STONE; FACE_COUNT]))
            .expect("new block");
        assert_eq!(id, BlockId(7));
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
