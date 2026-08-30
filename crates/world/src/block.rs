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

#[derive(Debug, Clone)]
pub struct BlockDef {
    pub id: BlockId,
    pub name: &'static str,
    pub opaque: bool,
    pub solid: bool,
    pub textures: [TileId; FACE_COUNT],
}

impl BlockDef {
    const fn new(
        id: u16,
        name: &'static str,
        opaque: bool,
        solid: bool,
        textures: [TileId; FACE_COUNT],
    ) -> Self {
        Self {
            id: BlockId(id),
            name,
            opaque,
            solid,
            textures,
        }
    }

    const fn uniform(id: u16, name: &'static str, tile: TileId) -> Self {
        Self::new(id, name, true, true, [tile; FACE_COUNT])
    }

    const fn top_sides_bottom(id: u16, name: &'static str, top: TileId, side: TileId, bottom: TileId) -> Self {
        Self::new(id, name, true, true, [side, side, top, bottom, side, side])
    }
}

pub struct BlockRegistry {
    defs: Vec<BlockDef>,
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
        Self { defs }
    }

    pub fn by_name(&self, name: &str) -> Option<BlockId> {
        self.defs.iter().find(|d| d.name == name).map(|d| d.id)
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
}
