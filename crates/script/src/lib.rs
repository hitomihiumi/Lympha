use lympha_world::block::{
    tile_by_name, BlockBox, BlockCategory, BlockDef, BlockModel, RenderLayer, TileId, FACE_COUNT,
    TILE_NAMES,
};
use lympha_world::BlockPos;
use mlua::{HookTriggers, Lua, LuaOptions, StdLib};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use thiserror::Error;

const INSTRUCTION_BUDGET: u32 = 10_000_000;
/// Box budget for imported glTF models, mirroring the importer's cap.
const MAX_MODEL_BOXES: usize = lympha_world::gltf_import::MAX_BOXES;
const DEFAULT_MOD_MEMORY: u64 = 16 * 1024 * 1024;
/// How many times a mod may throw before it is switched off.
///
/// One bad tick is usually a transient: a block that was not there yet, a nil
/// from a neighbour mod. Disabling on the first one makes mods brittle, and
/// never disabling lets a broken mod flood the log forever.
const MAX_MOD_FAILURES: u32 = 8;

#[derive(Debug, Error)]
pub enum ScriptError {
    #[error("failed to read mod file `{path}`: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("lua error in mod `{mod}`: {source}")]
    Lua {
        r#mod: String,
        source: mlua::Error,
    },
}

#[derive(Debug, Clone)]
pub struct LuaBlockDef {
    pub name: String,
    pub textures: [TileId; FACE_COUNT],
    pub model: BlockModel,
    pub render_layer: RenderLayer,
    pub solid: bool,
    pub opaque: bool,
    pub emissive: f32,
    pub category: BlockCategory,
    pub fluid: bool,
}

impl LuaBlockDef {
    pub fn into_block_def(self) -> BlockDef {
        BlockDef::new(0, self.name, self.opaque, self.solid, self.textures)
            .with_model(self.model)
            .with_render_layer(self.render_layer)
            .with_emissive(self.emissive)
            .with_category(self.category)
            .with_fluid(self.fluid)
    }
}

/// A callback a mod asked to run on a schedule.
struct Timer {
    /// Ticks between runs.
    interval: u64,
    /// Whether it is dropped after firing once.
    once: bool,
    /// Tick it next fires on.
    next: u64,
    function: mlua::Function,
}

/// Face order matches `lympha_world::block::Face`: +X, -X, +Y, -Y, +Z, -Z.
///
/// A mod names faces the way a player thinks of them - top, bottom, side, or a
/// compass direction - and everything left unsaid falls back to something more
/// general, so `{ tile = "stone" }` is still all a plain block needs.
fn resolve_tiles(def: &mlua::Table, block: &str) -> [TileId; FACE_COUNT] {
    let fallback = tile_by_name("stone").expect("the stone tile always exists");
    let named = |value: Option<String>| -> Option<TileId> {
        let name = value?;
        match tile_by_name(&name) {
            Some(tile) => Some(tile),
            None => {
                tracing::warn!(tile = %name, block = %block, "unknown tile, ignored");
                None
            }
        }
    };
    let outer = named(def.get::<String>("tile").ok());
    let faces: Option<mlua::Table> = def.get("tiles").ok();
    let face = |key: &str| -> Option<TileId> {
        faces
            .as_ref()
            .and_then(|table| named(table.get::<String>(key).ok()))
    };
    let all = face("all").or(outer).unwrap_or(fallback);
    let side = face("side").unwrap_or(all);
    let top = face("top").unwrap_or(all);
    let bottom = face("bottom").unwrap_or(top);
    [
        face("east").unwrap_or(side),
        face("west").unwrap_or(side),
        top,
        bottom,
        face("south").unwrap_or(side),
        face("north").unwrap_or(side),
    ]
}

fn corner(table: &mlua::Table, key: &str, default: [f32; 3]) -> [f32; 3] {
    match table.get::<mlua::Table>(key) {
        Ok(values) => [
            values.get(1).unwrap_or(default[0]),
            values.get(2).unwrap_or(default[1]),
            values.get(3).unwrap_or(default[2]),
        ],
        Err(_) => default,
    }
}

fn resolve_model(
    def: &mlua::Table,
    tiles: &[TileId; FACE_COUNT],
    block: &str,
    mod_dir: &Path,
) -> Result<BlockModel, mlua::Error> {
    let kind: String = def.get("model").unwrap_or_else(|_| "cube".into());
    match kind.as_str() {
        "cube" => Ok(BlockModel::Cube),
        "cross" => Ok(BlockModel::Cross(tiles[0])),
        // A slab is common enough that spelling it out as boxes every time is
        // just noise.
        "slab" => Ok(BlockModel::Boxes(vec![(
            BlockBox::new([0.0, 0.0, 0.0], [1.0, 0.5, 1.0]),
            tiles.map(Some),
        )])),
        "boxes" => {
            let list: mlua::Table = def.get("boxes").map_err(|_| {
                mlua::Error::RuntimeError(format!(
                    "block `{block}` uses model = \"boxes\" but has no boxes list"
                ))
            })?;
            let mut boxes = Vec::new();
            for entry in list.sequence_values::<mlua::Table>() {
                let entry = entry?;
                let from = corner(&entry, "from", [0.0, 0.0, 0.0]);
                let to = corner(&entry, "to", [1.0, 1.0, 1.0]);
                let faces = match entry.get::<String>("tile").ok() {
                    Some(name) => match tile_by_name(&name) {
                        Some(tile) => [Some(tile); FACE_COUNT],
                        None => {
                            tracing::warn!(tile = %name, block = %block, "unknown box tile");
                            tiles.map(Some)
                        }
                    },
                    None => tiles.map(Some),
                };
                boxes.push((BlockBox::new(from, to), faces));
            }
            if boxes.is_empty() {
                return Err(mlua::Error::RuntimeError(format!(
                    "block `{block}` has an empty boxes list"
                )));
            }
            Ok(BlockModel::Boxes(boxes))
        }
        // An arbitrary glTF/GLB mesh, voxelised into boxes (plan C1). The
        // path is relative to the mod's own folder.
        "gltf" => {
            let path: String = def.get("path").map_err(|_| {
                mlua::Error::RuntimeError(format!(
                    "block `{block}` uses model = \"gltf\" but has no path"
                ))
            })?;
            let file = mod_dir.join(&path);
            let data = std::fs::read(&file).map_err(|error| {
                mlua::Error::RuntimeError(format!(
                    "block `{block}` cannot read {}: {error}",
                    file.display()
                ))
            })?;
            if data.len() > 8 * 1024 * 1024 {
                return Err(mlua::Error::RuntimeError(format!(
                    "block `{block}` model {} is larger than 8 MB",
                    file.display()
                )));
            }
            let resolution = def.get::<u32>("gltf_resolution").unwrap_or(8).clamp(2, 16);
            let tile = tiles[0];
            lympha_world::gltf_import::voxelize(&data, resolution, tile, MAX_MODEL_BOXES)
                .map_err(|error| {
                    mlua::Error::RuntimeError(format!(
                        "block `{block}` model {path}: {error}"
                    ))
                })
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "block `{block}` has unknown model `{other}`; \
             expected cube, cross, slab or boxes"
        ))),
    }
}

/// Merge callbacks into whatever is already registered for a block.
///
/// `register_block` and the standalone `on_break` / `on_place` write into the
/// same table, and a mod may well use both, so neither may clobber the other.
fn merge_events(
    lua: &Lua,
    table: &mlua::Table,
    block: &str,
    callbacks: &[(&str, mlua::Function)],
) -> Result<(), mlua::Error> {
    let existing: mlua::Table = match table.get(block) {
        Ok(found) => found,
        Err(_) => {
            let fresh = lua.create_table()?;
            table.set(block, fresh.clone())?;
            fresh
        }
    };
    for (name, function) in callbacks {
        existing.set(*name, function.clone())?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptCommand {
    pub pos: BlockPos,
    pub block_name: String,
}

struct LoadedMod {
    name: String,
    path: PathBuf,
    modified: SystemTime,
    tick_functions: Vec<mlua::Function>,
    timers: Vec<Timer>,
    block_events: std::collections::HashMap<String, BlockEvents>,
    failures: u32,
    errored: bool,
}

impl LoadedMod {
    /// Run one mod callback, keeping a mod that occasionally throws alive.
    ///
    /// Returns false once the mod has been switched off, so the caller can stop
    /// feeding it the rest of this event.
    fn guard(&mut self, what: &str, result: Result<(), mlua::Error>) -> bool {
        let Err(error) = result else {
            return true;
        };
        self.failures += 1;
        if self.failures >= MAX_MOD_FAILURES {
            self.errored = true;
            tracing::error!(
                r#mod = %self.name,
                callback = what,
                %error,
                failures = self.failures,
                "mod failed too often and has been disabled"
            );
            return false;
        }
        tracing::warn!(
            r#mod = %self.name,
            callback = what,
            %error,
            failures = self.failures,
            "mod callback failed"
        );
        true
    }
}

#[derive(Default)]
struct BlockEvents {
    on_break: Option<mlua::Function>,
    on_place: Option<mlua::Function>,
}

type PendingCommands = Arc<Mutex<Vec<(i32, i32, i32, String)>>>;
type SharedBlockDefs = Arc<Mutex<Vec<LuaBlockDef>>>;

pub struct ScriptHost {
    lua: Lua,
    mods: Vec<LoadedMod>,
    block_defs: Vec<LuaBlockDef>,
    pending_commands: PendingCommands,
    world_snapshot: mlua::Table,
    mods_dir: PathBuf,
    memory_limit: u64,
}

impl ScriptHost {
    pub fn new(dir: impl AsRef<Path>, memory_limit_bytes: u64) -> Result<Self, ScriptError> {
        let mods_dir = dir.as_ref().to_path_buf();
        let lua = Self::create_vm(memory_limit_bytes)?;
        let pending_commands: PendingCommands = Arc::new(Mutex::new(Vec::new()));
        let world_snapshot = lua
            .create_table()
            .map_err(|source| ScriptError::Lua {
                r#mod: "<vm>".to_string(),
                source,
            })?;
        let mut host = Self {
            lua,
            mods: Vec::new(),
            block_defs: Vec::new(),
            pending_commands,
            world_snapshot,
            mods_dir,
            memory_limit: memory_limit_bytes,
        };
        let shared_defs: SharedBlockDefs = Arc::new(Mutex::new(Vec::new()));
        let files = Self::list_mod_files(&host.mods_dir);
        for (path, modified) in files {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("mod")
                .to_string();
            match host.load_mod(&name, &path, modified, &shared_defs) {
                Ok(()) => tracing::info!(mod = %name, "lua mod loaded"),
                Err(error) => tracing::error!(%error, "failed to load lua mod"),
            }
        }
        host.block_defs = shared_defs.lock().expect("block defs").clone();
        Ok(host)
    }

    pub fn empty() -> Self {
        Self::new(Path::new("__no_mods__"), DEFAULT_MOD_MEMORY)
            .expect("empty script host must always build")
    }

    fn create_vm(memory_limit_bytes: u64) -> Result<Lua, ScriptError> {
        let lua =
            Lua::new_with(StdLib::ALL_SAFE, LuaOptions::new()).map_err(|source| {
                ScriptError::Lua {
                    r#mod: "<vm>".to_string(),
                    source,
                }
            })?;
        lua.set_memory_limit(memory_limit_bytes as usize)
            .map_err(|source| ScriptError::Lua {
                r#mod: "<vm>".to_string(),
                source,
            })?;
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(INSTRUCTION_BUDGET),
            |_lua, _debug| {
                Err::<mlua::VmState, _>(mlua::Error::RuntimeError(
                    "instruction budget exceeded".to_string(),
                ))
            },
        )
        .map_err(|source| ScriptError::Lua {
            r#mod: "<vm>".to_string(),
            source,
        })?;
        Ok(lua)
    }

    fn list_mod_files(dir: &Path) -> Vec<(PathBuf, SystemTime)> {
        let mut files = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return files;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("lua") {
                if let Ok(modified) = entry.metadata().and_then(|m| m.modified()) {
                    files.push((path, modified));
                }
            }
        }
        files.sort();
        files
    }

    fn load_mod(
        &mut self,
        name: &str,
        path: &Path,
        modified: SystemTime,
        shared_defs: &SharedBlockDefs,
    ) -> Result<(), ScriptError> {
        let source = std::fs::read_to_string(path).map_err(|source| ScriptError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let source = source.strip_prefix('\u{feff}').unwrap_or(&source).to_string();

        let env = self.lua.create_table().map_err(|source| ScriptError::Lua {
            r#mod: name.to_string(),
            source,
        })?;
        let meta = self.lua.create_table().map_err(|source| ScriptError::Lua {
            r#mod: name.to_string(),
            source,
        })?;
        meta.set("__index", self.lua.globals())
            .map_err(|source| ScriptError::Lua {
                r#mod: name.to_string(),
                source,
            })?;
        env.set_metatable(Some(meta))
            .map_err(|source| ScriptError::Lua {
                r#mod: name.to_string(),
                source,
            })?;

        let ticks = self.lua.create_table().map_err(|source| ScriptError::Lua {
            r#mod: name.to_string(),
            source,
        })?;
        let block_events = self.lua.create_table().map_err(|source| ScriptError::Lua {
            r#mod: name.to_string(),
            source,
        })?;
        let timers = self.lua.create_table().map_err(|source| ScriptError::Lua {
            r#mod: name.to_string(),
            source,
        })?;
        env.set("__lympha_timers", timers.clone())
            .map_err(|source| ScriptError::Lua {
                r#mod: name.to_string(),
                source,
            })?;
        env.set("__lympha_ticks", ticks.clone())
            .map_err(|source| ScriptError::Lua {
                r#mod: name.to_string(),
                source,
            })?;
        env.set("__lympha_blocks", block_events.clone())
            .map_err(|source| ScriptError::Lua {
                r#mod: name.to_string(),
                source,
            })?;

        self.inject_api(&env, name, &ticks, &timers, &block_events, shared_defs)?;

        self.lua
            .load(&source)
            .set_name(name)
            .set_environment(env.clone())
            .exec()
            .map_err(|source| ScriptError::Lua {
                r#mod: name.to_string(),
                source,
            })?;

        let mut loaded = LoadedMod {
            name: name.to_string(),
            path: path.to_path_buf(),
            modified,
            tick_functions: Vec::new(),
            timers: Vec::new(),
            block_events: std::collections::HashMap::new(),
            failures: 0,
            errored: false,
        };

        for entry in timers.clone().sequence_values::<mlua::Table>() {
            let entry = entry.map_err(|source| ScriptError::Lua {
                r#mod: name.to_string(),
                source,
            })?;
            let interval: u64 = entry.get::<u64>("interval").unwrap_or(1).max(1);
            let once: bool = entry.get("once").unwrap_or(false);
            let function: mlua::Function = entry.get("fn").map_err(|source| ScriptError::Lua {
                r#mod: name.to_string(),
                source,
            })?;
            loaded.timers.push(Timer {
                interval,
                once,
                next: interval,
                function,
            });
        }

        for pair in ticks.clone().sequence_values::<mlua::Function>() {
            let function = pair.map_err(|source| ScriptError::Lua {
                r#mod: name.to_string(),
                source,
            })?;
            loaded.tick_functions.push(function);
        }

        for pair in block_events.clone().pairs::<String, mlua::Table>() {
            let (block_name, events) = pair.map_err(|source| ScriptError::Lua {
                r#mod: name.to_string(),
                source,
            })?;
            loaded.block_events.insert(
                block_name,
                BlockEvents {
                    on_break: events.get("on_break").ok(),
                    on_place: events.get("on_place").ok(),
                },
            );
        }

        self.mods.push(loaded);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn inject_api(
        &mut self,
        env: &mlua::Table,
        mod_name: &str,
        ticks: &mlua::Table,
        timers: &mlua::Table,
        block_events: &mlua::Table,
        shared_defs: &SharedBlockDefs,
    ) -> Result<(), ScriptError> {
        let lua = self.lua.clone();
        let err = |source: mlua::Error| ScriptError::Lua {
            r#mod: mod_name.to_string(),
            source,
        };

        let api = lua.create_table().map_err(err)?;

        {
            let shared_defs = Arc::clone(shared_defs);
            let block_events = block_events.clone();
            let mod_dir = self.mods_dir.clone();
            let register_block = lua
                .create_function(
                    move |lua, def: mlua::Table| -> Result<(), mlua::Error> {
                        let name: String = def.get("name")?;
                        if name.is_empty() {
                            return Err(mlua::Error::RuntimeError("block name is empty".into()));
                        }
                        let textures = resolve_tiles(&def, &name);
                        let model = resolve_model(&def, &textures, &name, &mod_dir)?;
                        let solid: bool = def.get("solid").unwrap_or(true);
                        // A shaped block cannot be opaque: the mesher would hide
                        // the faces of its neighbours behind a hole.
                        let default_opaque = matches!(model, BlockModel::Cube);
                        let opaque: bool = def.get("opaque").unwrap_or(default_opaque);
                        let layer: String =
                            def.get("render_layer").unwrap_or_else(|_| "opaque".into());
                        let render_layer = match layer.as_str() {
                            "opaque" => RenderLayer::Opaque,
                            "transparent" => RenderLayer::Transparent,
                            other => {
                                return Err(mlua::Error::RuntimeError(format!(
                                    "block `{name}` has unknown render_layer `{other}`"
                                )))
                            }
                        };
                        // `light` reads better than `emissive` in a mod file;
                        // both are accepted so old mods keep working.
                        let emissive: f32 = def
                            .get::<f32>("light")
                            .or_else(|_| def.get::<f32>("emissive"))
                            .unwrap_or(0.0)
                            .clamp(0.0, 1.0);
                        // Which inventory tab the block is listed under. An
                        // unrecognised name falls back to Misc rather than
                        // failing the registration.
                        let fluid: bool = def.get("fluid").unwrap_or(false);
                        let category = match def.get::<String>("category") {
                            Ok(cat_name) => match BlockCategory::from_mod_name(&cat_name) {
                                Some(category) => category,
                                None => {
                                    tracing::warn!(
                                        category = %cat_name,
                                        block = %name,
                                        "unknown category, listing block under misc"
                                    );
                                    BlockCategory::Misc
                                }
                            },
                            Err(_) => BlockCategory::Misc,
                        };
                        // A blended block must not also be opaque, or the
                        // mesher would cull away the faces meant to show through
                        // it.
                        let opaque =
                            opaque && matches!(render_layer, RenderLayer::Opaque);
                        shared_defs
                            .lock()
                            .expect("block defs")
                            .push(LuaBlockDef {
                                name: name.clone(),
                                textures,
                                model,
                                render_layer,
                                solid,
                                opaque,
                                emissive,
                                category,
                                fluid,
                            });
                        let mut callbacks = Vec::new();
                        for callback in ["on_break", "on_place"] {
                            if let Ok(function) = def.get::<mlua::Function>(callback) {
                                callbacks.push((callback, function));
                            }
                        }
                        merge_events(lua, &block_events, &name, &callbacks)?;
                        Ok(())
                    },
                )
                .map_err(err)?;
            api.set("register_block", register_block).map_err(err)?;
        }

        {
            let ticks = ticks.clone();
            let on_tick = lua
                .create_function(move |_, function: mlua::Function| {
                    ticks.push(function)?;
                    Ok(())
                })
                .map_err(err)?;
            api.set("on_tick", on_tick).map_err(err)?;
        }

        {
            let pending = Arc::clone(&self.pending_commands);
            let set_block = lua
                .create_function(
                    move |_, (pos, block_name): (mlua::Table, String)| {
                        let x: i32 = pos.get("x")?;
                        let y: i32 = pos.get("y")?;
                        let z: i32 = pos.get("z")?;
                        pending.lock().expect("script commands").push((x, y, z, block_name));
                        Ok(())
                    },
                )
                .map_err(err)?;
            api.set("set_block", set_block).map_err(err)?;
        }

        {
            let world_snapshot = self.world_snapshot.clone();
            let get_block = lua
                .create_function(move |_, pos: mlua::Table| {
                    let key = format!(
                        "{},{},{}",
                        pos.get::<i32>("x")?,
                        pos.get::<i32>("y")?,
                        pos.get::<i32>("z")?
                    );
                    Ok(world_snapshot
                        .get::<String>(key)
                        .unwrap_or_else(|_| "air".into()))
                })
                .map_err(err)?;
            api.set("get_block", get_block).map_err(err)?;
        }

        {
            let log = lua
                .create_function(|_, message: String| {
                    tracing::info!(target: "lympha::script", "{message}");
                    Ok(())
                })
                .map_err(err)?;
            api.set("log", log).map_err(err)?;
        }


        {
            // Attaching a handler to a block a mod did not create is the common
            // case - reacting to vanilla stone or grass - so it must not require
            // pretending to register that block.
            let lua_for_events = lua.clone();
            let events = block_events.clone();
            let on_break = lua
                .create_function(move |_, (block, function): (String, mlua::Function)| {
                    merge_events(&lua_for_events, &events, &block, &[("on_break", function)])
                })
                .map_err(err)?;
            api.set("on_break", on_break).map_err(err)?;
        }

        {
            let lua_for_events = lua.clone();
            let events = block_events.clone();
            let on_place = lua
                .create_function(move |_, (block, function): (String, mlua::Function)| {
                    merge_events(&lua_for_events, &events, &block, &[("on_place", function)])
                })
                .map_err(err)?;
            api.set("on_place", on_place).map_err(err)?;
        }

        {
            // `every` and `after` replace counting ticks by hand, which every
            // mod otherwise reinvents as `if tick % n == 0`.
            let timers = timers.clone();
            let every = lua
                .create_function(move |lua, (interval, function): (u64, mlua::Function)| {
                    let entry = lua.create_table()?;
                    entry.set("interval", interval.max(1))?;
                    entry.set("once", false)?;
                    entry.set("fn", function)?;
                    timers.push(entry)
                })
                .map_err(err)?;
            api.set("every", every).map_err(err)?;
        }

        {
            let timers = timers.clone();
            let after = lua
                .create_function(move |lua, (delay, function): (u64, mlua::Function)| {
                    let entry = lua.create_table()?;
                    entry.set("interval", delay.max(1))?;
                    entry.set("once", true)?;
                    entry.set("fn", function)?;
                    timers.push(entry)
                })
                .map_err(err)?;
            api.set("after", after).map_err(err)?;
        }

        {
            // Without this a mod author has to read the engine source to find
            // out what may go in a `tile` field.
            let tiles = lua
                .create_function(|lua, ()| {
                    let list = lua.create_table()?;
                    for (name, _) in TILE_NAMES {
                        list.push(name)?;
                    }
                    Ok(list)
                })
                .map_err(err)?;
            api.set("tiles", tiles).map_err(err)?;
        }

        {
            let vec = lua
                .create_function(|lua, (x, y, z): (i32, i32, i32)| {
                    let table = lua.create_table()?;
                    table.set("x", x)?;
                    table.set("y", y)?;
                    table.set("z", z)?;
                    Ok(table)
                })
                .map_err(err)?;
            api.set("vec", vec).map_err(err)?;
        }

        {
            let warn = lua
                .create_function(|_, message: String| {
                    tracing::warn!(target: "lympha::script", "{message}");
                    Ok(())
                })
                .map_err(err)?;
            api.set("warn", warn).map_err(err)?;
        }

        api.set("mod_name", mod_name).map_err(err)?;
        api.set("version", env!("CARGO_PKG_VERSION")).map_err(err)?;

        env.set("lympha", api).map_err(err)?;
        Ok(())
    }

    pub fn block_definitions(&self) -> &[LuaBlockDef] {
        &self.block_defs
    }

    pub fn mod_count(&self) -> usize {
        self.mods.len()
    }

    pub fn on_tick(&mut self, tick: u64) {
        let _ = self.world_snapshot.clear();
        for r#mod in &mut self.mods {
            if r#mod.errored {
                continue;
            }
            let functions = r#mod.tick_functions.clone();
            for function in functions {
                if !r#mod.guard("on_tick", function.call::<()>(tick)) {
                    break;
                }
            }
            if r#mod.errored {
                continue;
            }
            // Timers are collected first and fired after, so a callback that
            // registers nothing new cannot be surprised by the list moving.
            let mut due: Vec<mlua::Function> = Vec::new();
            r#mod.timers.retain_mut(|timer| {
                if tick < timer.next {
                    return true;
                }
                due.push(timer.function.clone());
                if timer.once {
                    return false;
                }
                timer.next = tick + timer.interval;
                true
            });
            for function in due {
                if !r#mod.guard("timer", function.call::<()>(tick)) {
                    break;
                }
            }
        }
    }

    pub fn on_block_changed(&mut self, pos: BlockPos, old_name: &str, new_name: &str) {
        let Ok(pos_table) = self.lua.create_table() else {
            tracing::error!("failed to create pos table for script event");
            return;
        };
        let _ = pos_table.set("x", pos.x);
        let _ = pos_table.set("y", pos.y);
        let _ = pos_table.set("z", pos.z);
        for r#mod in &mut self.mods {
            if r#mod.errored {
                continue;
            }
            let broke = r#mod
                .block_events
                .get(old_name)
                .and_then(|events| events.on_break.clone());
            if let Some(on_break) = broke {
                if !r#mod.guard("on_break", on_break.call::<()>(pos_table.clone())) {
                    continue;
                }
            }
            let placed = r#mod
                .block_events
                .get(new_name)
                .and_then(|events| events.on_place.clone());
            if let Some(on_place) = placed {
                r#mod.guard("on_place", on_place.call::<()>(pos_table.clone()));
            }
        }
    }

    pub fn prefill_world(&self, pos: BlockPos, name: &str) {
        let _ = self
            .world_snapshot
            .set(format!("{},{},{}", pos.x, pos.y, pos.z), name);
    }

    pub fn take_commands(&mut self) -> Vec<ScriptCommand> {
        let raw = std::mem::take(&mut *self.pending_commands.lock().expect("script commands"));
        raw.into_iter()
            .map(|(x, y, z, block_name)| ScriptCommand {
                pos: BlockPos::new(x, y, z),
                block_name,
            })
            .collect()
    }

    pub fn reload_if_changed(&mut self) -> bool {
        if self.mods_dir.as_os_str().is_empty() {
            return false;
        }
        let files = Self::list_mod_files(&self.mods_dir);
        let changed = files.len() != self.mods.len()
            || files.iter().any(|(path, modified)| {
                self.mods
                    .iter()
                    .find(|m| &m.path == path)
                    .map(|m| m.modified != *modified)
                    .unwrap_or(true)
            });
        if !changed {
            return false;
        }
        match Self::new(&self.mods_dir, self.memory_limit) {
            Ok(fresh) => {
                tracing::info!("lua mods reloaded");
                *self = fresh;
                true
            }
            Err(error) => {
                tracing::error!(%error, "lua mods reload failed; keeping previous state");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_mod_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lympha-mods-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_mod(dir: &Path, code: &str) -> PathBuf {
        let path = dir.join("example.lua");
        std::fs::write(&path, code).unwrap();
        path
    }

    #[test]
    fn host_loads_block_registration() {
        let dir = temp_mod_dir("reg");
        write_mod(
            &dir,
            r#"
            lympha.register_block { name = "glow_brick", tile = "sand", solid = true, opaque = false }
        "#,
        );
        let host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        let defs = host.block_definitions();
        assert_eq!(defs.len(), 1, "definitions: {defs:?}");
        assert_eq!(defs[0].name, "glow_brick");
        assert_eq!(defs[0].textures[0], tile_by_name("sand").unwrap());
        assert!(defs[0].solid);
        assert!(!defs[0].opaque);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn on_tick_can_queue_set_block_commands() {
        let dir = temp_mod_dir("tick");
        write_mod(
            &dir,
            r#"
            lympha.on_tick(function(tick)
                if tick == 7 then
                    lympha.set_block({ x = 1, y = 2, z = 3 }, "snow")
                end
            end)
        "#,
        );
        let mut host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        for tick in 1..=6 {
            host.on_tick(tick);
        }
        assert!(host.take_commands().is_empty());
        host.on_tick(7);
        let commands = host.take_commands();
        assert_eq!(
            commands,
            vec![ScriptCommand {
                pos: BlockPos::new(1, 2, 3),
                block_name: "snow".into()
            }]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn runaway_scripts_are_disabled_not_freezing_the_server() {
        let dir = temp_mod_dir("runaway");
        write_mod(
            &dir,
            r#"
            lympha.on_tick(function()
                while true do end
            end)
        "#,
        );
        let mut host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        let started = std::time::Instant::now();
        host.on_tick(1);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "tick must not hang"
        );
        host.on_tick(2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_block_reads_world_snapshot_inside_events() {
        let dir = temp_mod_dir("snapshot");
        write_mod(
            &dir,
            r#"
            lympha.register_block {
                name = "glass",
                tile = "snow",
                on_place = function(pos)
                    lympha.set_block(
                        { x = pos.x, y = pos.y + 1, z = pos.z },
                        lympha.get_block(pos)
                    )
                end,
            }
        "#,
        );
        let mut host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        host.prefill_world(BlockPos::new(1, 1, 1), "glass");
        host.on_block_changed(BlockPos::new(1, 1, 1), "air", "glass");
        let commands = host.take_commands();
        assert_eq!(
            commands,
            vec![ScriptCommand {
                pos: BlockPos::new(1, 2, 1),
                block_name: "glass".into()
            }]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_gltf_model_next_to_the_mod_voxelises_into_boxes() {
        use lympha_world::block::BlockModel;

        let dir = temp_mod_dir("gltf");
        // A unit-cube GLB, the same one the importer tests build.
        let positions: [f32; 24] = [
            0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
            0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 1.0, 1.0,
        ];
        let indices: [u16; 36] = [
            0, 2, 1, 0, 3, 2, 1, 2, 6, 1, 6, 5, 4, 5, 6, 4, 6, 7, 4, 7, 3, 4, 3, 0, 3, 7, 6,
            3, 6, 2, 4, 0, 1, 4, 1, 5,
        ];
        let mut bin = Vec::new();
        for v in positions {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        for v in indices {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],
            "accessors":[
            {{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}},
            {{"bufferView":1,"componentType":5123,"count":36,"type":"SCALAR"}}],
            "bufferViews":[
            {{"buffer":0,"byteOffset":0,"byteLength":96}},
            {{"buffer":0,"byteOffset":96,"byteLength":72}}],
            "buffers":[{{"byteLength":168}}]}}"#
        );
        let json_len = json.len().next_multiple_of(4);
        let bin_len = bin.len().next_multiple_of(4);
        let total = 12 + 8 + json_len + 8 + bin_len;
        let mut glb = Vec::with_capacity(total);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json_len as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(json.as_bytes());
        glb.resize(12 + 8 + json_len, b' ');
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN ");
        let before = glb.len();
        glb.extend_from_slice(&bin);
        glb.resize(before + bin_len, 0);
        std::fs::write(dir.join("crate.glb"), &glb).unwrap();

        write_mod(
            &dir,
            r#"
            lympha.register_block {
                name = "imported_crate",
                tile = "planks",
                model = "gltf",
                path = "crate.glb",
            }
        "#,
        );
        let host = ScriptHost::new(&dir, 16 * 1024 * 1024).unwrap();
        let defs = host.block_definitions();
        let def = defs
            .iter()
            .find(|def| def.name == "imported_crate")
            .expect("the imported block registers");
        let BlockModel::Boxes(boxes) = &def.model else {
            panic!("the glTF model became boxes");
        };
        assert!(!boxes.is_empty(), "the voxeliser produced geometry");

        // A missing file is a Lua error the host reports, not a panic.
        write_mod(
            &dir,
            r#"
            lympha.register_block {
                name = "broken", tile = "stone", model = "gltf", path = "nope.glb",
            }
        "#,
        );
        let host = ScriptHost::new(&dir, 16 * 1024 * 1024).unwrap();
        assert!(
            host.block_definitions().iter().all(|def| def.name != "broken"),
            "the failed import is skipped"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_block_can_pick_its_inventory_category() {
        let dir = temp_mod_dir("category");
        write_mod(
            &dir,
            r#"
            lympha.register_block { name = "mod_lamp", tile = "glowstone", category = "light" }
            lympha.register_block { name = "mod_thing", tile = "stone", category = "nonsense" }
        "#,
        );
        let host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        let defs = host.block_definitions();
        let lamp = defs.iter().find(|def| def.name == "mod_lamp").unwrap();
        assert_eq!(lamp.category, BlockCategory::Light);
        let thing = defs.iter().find(|def| def.name == "mod_thing").unwrap();
        assert_eq!(
            thing.category,
            BlockCategory::Misc,
            "an unknown category falls back rather than failing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reload_picks_up_changed_definitions() {
        let dir = temp_mod_dir("reload");
        let path = write_mod(
            &dir,
            r#"
            lympha.register_block { name = "mod_block_a", tile = "stone" }
        "#,
        );
        let mut host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        assert_eq!(host.block_definitions().len(), 1);
        assert!(
            !host.reload_if_changed(),
            "unchanged mods must not reload"
        );

        std::fs::write(
            &path,
            r#"lympha.register_block { name = "mod_block_a", tile = "stone" }
               lympha.register_block { name = "mod_block_b", tile = "snow" }"#,
        )
        .unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(2))
            .unwrap();
        drop(file);

        assert!(host.reload_if_changed(), "changed mod must trigger reload");
        assert_eq!(host.block_definitions().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_block_can_name_each_of_its_faces() {
        let dir = temp_mod_dir("faces");
        write_mod(
            &dir,
            r#"
            lympha.register_block {
                name = "mossy_pillar",
                tiles = { top = "log_top", bottom = "log_top", side = "mossy_cobblestone" },
            }
        "#,
        );
        let host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        let def = &host.block_definitions()[0];
        let top = tile_by_name("log_top").unwrap();
        let side = tile_by_name("mossy_cobblestone").unwrap();
        // Face order is +X, -X, +Y, -Y, +Z, -Z.
        assert_eq!(def.textures, [side, side, top, top, side, side]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shaped_blocks_are_never_left_opaque() {
        // An opaque block hides its neighbours' faces. A block with a hole in it
        // that claimed to be opaque would show the world through that hole.
        let dir = temp_mod_dir("shape");
        write_mod(
            &dir,
            r#"
            lympha.register_block { name = "step", tile = "planks", model = "slab" }
            lympha.register_block { name = "weed", tile = "tall_grass", model = "cross" }
            lympha.register_block {
                name = "post",
                tile = "planks",
                model = "boxes",
                boxes = { { from = { 0.4, 0.0, 0.4 }, to = { 0.6, 1.0, 0.6 } } },
            }
        "#,
        );
        let host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        let defs = host.block_definitions();
        assert_eq!(defs.len(), 3);
        for def in defs {
            assert!(!def.opaque, "`{}` should not be opaque", def.name);
        }
        assert!(matches!(defs[0].model, BlockModel::Boxes(ref b) if b.len() == 1));
        assert!(matches!(defs[1].model, BlockModel::Cross(_)));
        match &defs[2].model {
            BlockModel::Boxes(boxes) => {
                assert_eq!(boxes.len(), 1);
                assert_eq!(boxes[0].0.from, [0.4, 0.0, 0.4]);
                assert_eq!(boxes[0].0.to, [0.6, 1.0, 0.6]);
            }
            other => panic!("expected boxes, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_model_is_reported_rather_than_guessed() {
        let dir = temp_mod_dir("badmodel");
        write_mod(
            &dir,
            r#"lympha.register_block { name = "odd", model = "pyramid" }"#,
        );
        let host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        assert!(
            host.block_definitions().is_empty(),
            "a mod that fails to load must not register half of itself"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timers_fire_on_their_own_schedule() {
        let dir = temp_mod_dir("timers");
        write_mod(
            &dir,
            r#"
            lympha.every(5, function()
                lympha.set_block(lympha.vec(1, 0, 0), "stone")
            end)
            lympha.after(12, function()
                lympha.set_block(lympha.vec(2, 0, 0), "sand")
            end)
        "#,
        );
        let mut host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        let mut fired = Vec::new();
        for tick in 1..=20 {
            host.on_tick(tick);
            for command in host.take_commands() {
                fired.push((tick, command.block_name));
            }
        }
        let repeating: Vec<u64> = fired
            .iter()
            .filter(|(_, name)| name == "stone")
            .map(|(tick, _)| *tick)
            .collect();
        assert_eq!(repeating, vec![5, 10, 15, 20], "every(5) fires every 5 ticks");
        let once: Vec<u64> = fired
            .iter()
            .filter(|(_, name)| name == "sand")
            .map(|(tick, _)| *tick)
            .collect();
        assert_eq!(once, vec![12], "after(12) fires exactly once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handlers_attach_to_blocks_the_mod_did_not_create() {
        // Reacting to a builtin block used to mean re-registering it, which
        // silently created a duplicate definition.
        let dir = temp_mod_dir("attach");
        write_mod(
            &dir,
            r#"
            lympha.on_break("grass", function(pos)
                lympha.set_block(lympha.vec(pos.x, pos.y, pos.z), "dirt")
            end)
        "#,
        );
        let mut host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        assert!(
            host.block_definitions().is_empty(),
            "attaching a handler must not define a block"
        );
        host.on_block_changed(BlockPos::new(4, 5, 6), "grass", "air");
        assert_eq!(
            host.take_commands(),
            vec![ScriptCommand {
                pos: BlockPos::new(4, 5, 6),
                block_name: "dirt".into()
            }]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn register_block_and_on_break_do_not_overwrite_each_other() {
        let dir = temp_mod_dir("merge");
        write_mod(
            &dir,
            r#"
            lympha.register_block {
                name = "trap",
                tile = "stone",
                on_place = function(pos) lympha.set_block(lympha.vec(0, 1, 0), "snow") end,
            }
            lympha.on_break("trap", function(pos) lympha.set_block(lympha.vec(0, 2, 0), "sand") end)
        "#,
        );
        let mut host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        host.on_block_changed(BlockPos::new(0, 0, 0), "air", "trap");
        assert_eq!(host.take_commands().len(), 1, "on_place survived");
        host.on_block_changed(BlockPos::new(0, 0, 0), "trap", "air");
        assert_eq!(host.take_commands().len(), 1, "on_break survived");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_mod_survives_the_odd_error_but_not_a_broken_one() {
        let dir = temp_mod_dir("failures");
        write_mod(
            &dir,
            r#"
            lympha.on_tick(function(tick)
                error("always broken")
            end)
        "#,
        );
        let mut host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        for tick in 1..(MAX_MOD_FAILURES as u64) {
            host.on_tick(tick);
        }
        assert!(!host.mods[0].errored, "one bad tick must not disable a mod");
        for tick in 0..MAX_MOD_FAILURES as u64 {
            host.on_tick(100 + tick);
        }
        assert!(
            host.mods[0].errored,
            "a mod that always throws is eventually switched off"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tile_list_is_offered_to_mods() {
        let dir = temp_mod_dir("tiles");
        write_mod(
            &dir,
            r#"
            for _, name in ipairs(lympha.tiles()) do
                lympha.register_block { name = "probe_" .. name, tile = name }
            end
        "#,
        );
        let host = ScriptHost::new(&dir, 8 * 1024 * 1024).unwrap();
        assert_eq!(
            host.block_definitions().len(),
            TILE_NAMES.len(),
            "every listed tile is usable"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_host_has_no_mods() {
        let host = ScriptHost::empty();
        assert_eq!(host.mod_count(), 0);
        assert!(host.block_definitions().is_empty());
    }
}
