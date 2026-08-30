use lympha_world::block::{tile_by_name, BlockDef, TileId, FACE_COUNT};
use lympha_world::BlockPos;
use mlua::{HookTriggers, Lua, LuaOptions, StdLib};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use thiserror::Error;

const INSTRUCTION_BUDGET: u32 = 10_000_000;
const DEFAULT_MOD_MEMORY: u64 = 16 * 1024 * 1024;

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
    pub solid: bool,
    pub opaque: bool,
    pub emissive: f32,
}

impl LuaBlockDef {
    pub fn into_block_def(self) -> BlockDef {
        BlockDef::new(0, self.name, self.opaque, self.solid, self.textures)
            .with_emissive(self.emissive)
    }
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
    block_events: std::collections::HashMap<String, BlockEvents>,
    errored: bool,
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

        self.inject_api(&env, name, &ticks, &block_events, shared_defs)?;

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
            block_events: std::collections::HashMap::new(),
            errored: false,
        };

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
            let register_block = lua
                .create_function(
                    move |lua, def: mlua::Table| -> Result<(), mlua::Error> {
                        let name: String = def.get("name")?;
                        if name.is_empty() {
                            return Err(mlua::Error::RuntimeError("block name is empty".into()));
                        }
                        let tile_name: String =
                            def.get("tile").unwrap_or_else(|_| "stone".into());
                        let tile = tile_by_name(&tile_name).unwrap_or_else(|| {
                            tracing::warn!(
                                tile = %tile_name,
                                block = %name,
                                "unknown tile, falling back to stone"
                            );
                            tile_by_name("stone").expect("stone tile exists")
                        });
                        let solid: bool = def.get("solid").unwrap_or(true);
                        let opaque: bool = def.get("opaque").unwrap_or(true);
                        let emissive: f32 =
                            def.get::<f32>("emissive").unwrap_or(0.0).clamp(0.0, 1.0);
                        shared_defs
                            .lock()
                            .expect("block defs")
                            .push(LuaBlockDef {
                                name: name.clone(),
                                textures: [tile; FACE_COUNT],
                                solid,
                                opaque,
                                emissive,
                            });
                        let callbacks = lua.create_table()?;
                        for callback in ["on_break", "on_place"] {
                            if let Ok(function) = def.get::<mlua::Function>(callback) {
                                callbacks.set(callback, function)?;
                            }
                        }
                        block_events.set(name, callbacks)?;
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
            for function in &r#mod.tick_functions {
                if let Err(error) = function.call::<()>(tick) {
                    tracing::error!(mod = %r#mod.name, %error, "on_tick failed; mod disabled");
                    r#mod.errored = true;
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
            if let Some(events) = r#mod.block_events.get(old_name) {
                if let Some(on_break) = &events.on_break {
                    if let Err(error) = on_break.call::<()>(pos_table.clone()) {
                        tracing::error!(
                            mod = %r#mod.name,
                            %error,
                            "on_break failed; mod disabled"
                        );
                        r#mod.errored = true;
                        continue;
                    }
                }
            }
            if let Some(events) = r#mod.block_events.get(new_name) {
                if let Some(on_place) = &events.on_place {
                    if let Err(error) = on_place.call::<()>(pos_table.clone()) {
                        tracing::error!(
                            mod = %r#mod.name,
                            %error,
                            "on_place failed; mod disabled"
                        );
                        r#mod.errored = true;
                    }
                }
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
    fn empty_host_has_no_mods() {
        let host = ScriptHost::empty();
        assert_eq!(host.mod_count(), 0);
        assert!(host.block_definitions().is_empty());
    }
}
