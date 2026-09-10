use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use lympha_core::config::EngineConfig;
use lympha_core::worlds::{DEFAULT_PLAYER_HEALTH, PlayerState, WorldMeta, WorldStore};
use fluid::FluidSim;
use lympha_protocol::{ClientMessage, ServerMessage};
use lympha_script::ScriptHost;
use lympha_world::block::{BlockId, BlockRegistry};
use lympha_world::chunk::{Chunk, World};
use lympha_world::terrain::{TerrainBlocks, TerrainGenerator};
use lympha_world::{BlockPos, ChunkPos, WorldHeight};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const SAVE_MAGIC: &[u8; 4] = b"LYCH";
/// v1 stored bare block ids; v2 stores `id << 4 | state` cells (A4). The
/// migration on load is a shift: old ids are all state-zero cells.
const SAVE_VERSION: u32 = 2;
const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);
const MODS_SCAN_INTERVAL: Duration = Duration::from_secs(1);
const SCRIPT_COMMAND_DEPTH: u32 = 4;
/// Column a brand new world spawns the player in. The height comes from the
/// generator, so the player lands on the surface instead of inside it.
const SPAWN_X: i32 = 8;
const SPAWN_Z: i32 = 8;

/// The world the server currently has open, if any.
///
/// Between worlds the server keeps running and simply has nothing to simulate:
/// the client sits in the main menu, and opening a world swaps this in without
/// tearing down the connection.
struct OpenWorld {
    slug: String,
    meta: WorldMeta,
    world: World,
    generator: TerrainGenerator,
    requested: HashSet<ChunkPos>,
    dirty: HashSet<ChunkPos>,
    /// Seconds into the current day. Persisted as a fraction.
    day_secs: f32,
    /// Flowing-water simulation state.
    fluid: FluidSim,
}

pub struct Server {
    config: EngineConfig,
    worlds: WorldStore,
    open: Option<OpenWorld>,
    registry: Arc<BlockRegistry>,
    host: ScriptHost,
    from_client: Receiver<ClientMessage>,
    to_client: Sender<ServerMessage>,
    generation_tx: crossbeam_channel::Sender<(ChunkPos, Chunk)>,
    generation_rx: crossbeam_channel::Receiver<(ChunkPos, Chunk)>,
    last_autosave: Instant,
    last_mods_scan: Instant,
    tick: u64,
    running: bool,
}

impl Server {
    pub fn new(
        config: EngineConfig,
        registry: Arc<BlockRegistry>,
        host: ScriptHost,
        from_client: Receiver<ClientMessage>,
        to_client: Sender<ServerMessage>,
    ) -> Self {
        let (generation_tx, generation_rx) = crossbeam_channel::unbounded();
        let worlds = WorldStore::new(&config.world.save_dir).with_default_seed(config.world.seed);
        Self {
            config,
            worlds,
            open: None,
            registry,
            host,
            from_client,
            to_client,
            generation_tx,
            generation_rx,
            last_autosave: Instant::now(),
            last_mods_scan: Instant::now(),
            tick: 0,
            running: true,
        }
    }

    fn world_height(&self) -> WorldHeight {
        WorldHeight::new(self.config.world.height).unwrap_or_else(|| {
            tracing::warn!(height = self.config.world.height, "invalid world height, using 256");
            WorldHeight::new(256).expect("256 is a valid height")
        })
    }

    /// Load a world and tell the client where to stand.
    ///
    /// Any world already open is saved and closed first, so switching worlds
    /// from the menu cannot leave half of one behind in memory.
    fn open_world(&mut self, slug: &str) {
        self.close_world();
        let Some(meta) = self.worlds.read_meta(slug) else {
            tracing::warn!(world = %slug, "no such world");
            self.notify(format!("world `{slug}` not found"));
            return;
        };
        let height = self.world_height();
        let terrain_blocks =
            TerrainBlocks::from_registry(&self.registry).expect("registry is complete");
        let generator = TerrainGenerator::new(meta.seed, height, terrain_blocks);
        // A world with no stored player position is a new one; drop the player
        // on the surface the generator promises rather than at a fixed height,
        // which is how spawning inside a hill used to happen.
        let (spawn, yaw, pitch) = match meta.player {
            Some(state) => (state.position, state.yaw, state.pitch),
            None => {
                let surface = generator.surface_height(SPAWN_X, SPAWN_Z);
                (
                    [SPAWN_X as f32 + 0.5, surface as f32 + 2.0, SPAWN_Z as f32 + 0.5],
                    2.35,
                    -0.15,
                )
            }
        };
        let day_secs = meta.day_fraction.rem_euclid(1.0) * self.config.day_length_secs.max(1) as f32;
        tracing::info!(
            world = %slug,
            name = %meta.name,
            seed = meta.seed,
            mode = %meta.game_mode,
            "world opened"
        );
        // A player who quit while dead comes back alive rather than loading
        // into the death screen; anything else resumes at its saved health.
        let health = match meta.player {
            Some(state) if state.health > 0.0 => state.health,
            _ => DEFAULT_PLAYER_HEALTH,
        };
        let ready = ServerMessage::WorldReady {
            slug: slug.to_string(),
            name: meta.name.clone(),
            seed: meta.seed,
            game_mode: meta.game_mode,
            spawn,
            yaw,
            pitch,
            day_fraction: meta.day_fraction,
            health,
        };
        self.open = Some(OpenWorld {
            slug: slug.to_string(),
            meta,
            world: World::new(height),
            generator,
            requested: HashSet::new(),
            dirty: HashSet::new(),
            fluid: FluidSim::new(),
            day_secs,
        });
        self.worlds.touch(slug);
        if self.to_client.send(ready).is_err() {
            self.running = false;
        }
    }

    /// Save the open world, write its descriptor and let it go.
    fn close_world(&mut self) {
        if self.open.is_none() {
            return;
        }
        self.save_dirty_columns(usize::MAX);
        if let Some(open) = self.open.take() {
            let mut meta = open.meta;
            let day_len = self.config.day_length_secs.max(1) as f32;
            meta.day_fraction = (open.day_secs / day_len).rem_euclid(1.0);
            meta.played_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if let Err(error) = self.worlds.write_meta(&open.slug, &meta) {
                tracing::error!(world = %open.slug, %error, "failed to write world descriptor");
            }
            tracing::info!(world = %open.slug, columns = open.world.column_count(), "world closed");
        }
        if self.to_client.send(ServerMessage::WorldClosed).is_err() {
            self.running = false;
        }
    }

    fn notify(&mut self, text: impl Into<String>) {
        if self
            .to_client
            .send(ServerMessage::Notice { text: text.into() })
            .is_err()
        {
            self.running = false;
        }
    }

    pub fn run(&mut self) {
        #[cfg(windows)]
        let _timer_resolution = windows_timer::TimerResolution::new();

        tracing::info!(
            tick_rate = self.config.tick_rate,
            height = self.config.world.height,
            saves = %self.config.world.save_dir,
            "server started"
        );
        let mut next_tick = Instant::now();
        let mut window_start = Instant::now();
        let mut window_ticks = 0u32;
        let mut last_late_warn = Instant::now();
        while self.running {
            let period = Duration::from_secs_f64(1.0 / f64::from(self.config.tick_rate.max(1)));
            next_tick += period;
            let wake_at = next_tick.checked_sub(SPIN_MARGIN).unwrap_or(next_tick);
            while self.running {
                let Some(timeout) = wake_at.checked_duration_since(Instant::now()) else {
                    break;
                };
                match self.from_client.recv_timeout(timeout) {
                    Ok(ClientMessage::Ping { id, sent_at }) => {
                        if self
                            .to_client
                            .send(ServerMessage::Pong { id, sent_at })
                            .is_err()
                        {
                            self.running = false;
                        }
                    }
                    Ok(ClientMessage::RequestChunk { pos }) => self.request_chunk(pos),
                    Ok(ClientMessage::SetBlock { pos, block }) => self.apply_set_block(pos, block),
                    Ok(ClientMessage::SetTickRate { tps }) => {
                        self.config.tick_rate = tps.clamp(1, 250);
                        tracing::info!(tps = self.config.tick_rate, "tick rate updated");
                    }
                    Ok(ClientMessage::OpenWorld { slug }) => self.open_world(&slug),
                    Ok(ClientMessage::LeaveWorld) => self.close_world(),
                    Ok(ClientMessage::PlayerMoved {
                        position,
                        yaw,
                        pitch,
                        game_mode,
                        health,
                    }) => {
                        if let Some(open) = &mut self.open {
                            open.meta.player = Some(PlayerState {
                                position,
                                yaw,
                                pitch,
                                health,
                            });
                            open.meta.game_mode = game_mode;
                        }
                    }
                    Ok(ClientMessage::SetTime { fraction }) => {
                        let day_len = self.config.day_length_secs.max(1) as f32;
                        if let Some(open) = &mut self.open {
                            open.day_secs = fraction.rem_euclid(1.0) * day_len;
                        }
                    }
                    Ok(ClientMessage::SaveNow) => {
                        let saved = self.save_dirty_columns(usize::MAX);
                        self.notify(format!("saved {saved} column(s)"));
                    }
                    Ok(ClientMessage::Shutdown) => self.running = false,
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => self.running = false,
                }
            }
            self.collect_generated_columns();
            if !self.running {
                break;
            }
            self.fluid_tick();
            // Mods keep ticking between worlds so timers and hot reload survive
            // a trip back to the menu; only world simulation pauses.
            self.host.on_tick(self.tick);
            self.drain_script_commands(SCRIPT_COMMAND_DEPTH);
            if self.last_mods_scan.elapsed() >= MODS_SCAN_INTERVAL {
                self.last_mods_scan = Instant::now();
                self.poll_mods_reload();
            }
            if self.last_autosave.elapsed() >= AUTOSAVE_INTERVAL {
                self.last_autosave = Instant::now();
                self.save_dirty_columns(8);
            }
            if let Some(remaining) = next_tick.checked_duration_since(Instant::now()) {
                if remaining > SPIN_MARGIN {
                    thread::sleep(remaining - SPIN_MARGIN);
                }
                while Instant::now() < next_tick {
                    std::hint::spin_loop();
                }
            } else {
                if last_late_warn.elapsed() >= Duration::from_secs(1) {
                    tracing::warn!(tick = self.tick, "server behind schedule, resyncing");
                    last_late_warn = Instant::now();
                }
                next_tick = Instant::now();
            }
            self.tick = self.tick.wrapping_add(1);
            window_ticks += 1;
            if let Some(open) = &mut self.open {
                open.day_secs += period.as_secs_f32();
            }
            let elapsed = window_start.elapsed();
            if elapsed >= Duration::from_secs(1) {
                let tps = window_ticks as f32 / elapsed.as_secs_f32();
                window_ticks = 0;
                window_start = Instant::now();
                let day_len = self.config.day_length_secs.max(1) as f32;
                if let Some(open) = &self.open {
                    let fraction = (open.day_secs / day_len) % 1.0;
                    if self
                        .to_client
                        .send(ServerMessage::TimeOfDay { fraction })
                        .is_err()
                    {
                        break;
                    }
                }
                if self
                    .to_client
                    .send(ServerMessage::TickReport {
                        tick: self.tick,
                        tps,
                    })
                    .is_err()
                {
                    break;
                }
            }
        }
        self.close_world();
        tracing::info!(ticks = self.tick, "server stopped");
    }

    fn request_chunk(&mut self, pos: ChunkPos) {
        // A request that arrives while no world is open is not an error: the
        // client may still be draining the queue from the world it just left.
        let Some(open) = &mut self.open else {
            return;
        };
        if open.world.contains_column(pos) {
            self.send_column(pos);
            return;
        }
        let dir = self.worlds.dir(&open.slug);
        if let Some(chunk) = load_column(&dir, pos, open.world.height().sections()) {
            tracing::debug!(x = pos.x, z = pos.z, "column loaded from disk");
            open.world.insert_column(pos, chunk);
            self.send_column(pos);
            return;
        }
        if !open.requested.insert(pos) {
            return;
        }
        let generator = open.generator.clone();
        let generation_tx = self.generation_tx.clone();
        rayon::spawn(move || {
            let chunk = generator.generate(pos);
            let _ = generation_tx.send((pos, chunk));
        });
    }

    fn send_column(&mut self, pos: ChunkPos) {
        let Some(open) = &self.open else {
            return;
        };
        let Some(column) = open.world.column(pos) else {
            return;
        };
        let blocks = column.blocks_flat();
        if self
            .to_client
            .send(ServerMessage::ChunkData { pos, blocks })
            .is_err()
        {
            self.running = false;
        }
    }

    fn collect_generated_columns(&mut self) {
        while let Ok((pos, chunk)) = self.generation_rx.try_recv() {
            // Columns generated for a world that has since been closed are
            // dropped rather than pushed into whatever is open now.
            let Some(open) = &mut self.open else {
                continue;
            };
            if open.requested.remove(&pos) {
                open.world.insert_column(pos, chunk);
                self.send_column(pos);
            }
        }
    }

    fn apply_set_block(&mut self, pos: BlockPos, block: u16) {
        self.apply_set_block_internal(pos, block, SCRIPT_COMMAND_DEPTH);
    }

    fn apply_set_block_internal(&mut self, pos: BlockPos, block: u16, depth: u32) {
        if depth == 0 {
            tracing::warn!(?pos, "script command depth limit reached, dropping");
            return;
        }
        let Some(open) = &mut self.open else {
            return;
        };
        if pos.y < 0 || pos.y >= open.world.height().blocks() as i32 {
            tracing::warn!(?pos, "rejected block update out of vertical range");
            return;
        }
        let chunk_pos = pos.chunk();
        if !open.world.contains_column(chunk_pos) {
            tracing::warn!(?pos, "rejected block update in unloaded column");
            return;
        }
        let old = open.world.get_block(pos);
        if old == block {
            return;
        }
        open.world.set_block(pos, block);
        open.dirty.insert(chunk_pos);
        // Water reads its neighbourhood: an edit next to the sea lets it in,
        // an edit walling the sea off lets the spill drain.
        open.fluid.schedule_neighbours(pos);
        let old_name = self.registry.name_of(BlockId(old)).to_string();
        let new_name = self.registry.name_of(BlockId(block)).to_string();
        tracing::info!(x = pos.x, y = pos.y, z = pos.z, block = %new_name, "block updated");
        self.host.prefill_world(pos, &old_name);
        self.host.on_block_changed(pos, &old_name, &new_name);
        if self
            .to_client
            .send(ServerMessage::BlockUpdate { pos, block, state: 0 })
            .is_err()
        {
            self.running = false;
            return;
        }
        self.drain_script_commands(depth - 1);
    }

    /// One step of the flowing-water simulation, with client notification.
    fn fluid_tick(&mut self) {
        let Some(open) = &mut self.open else {
            return;
        };
        let water_id = self.registry.by_name("water").map_or(u16::MAX, |id| id.0);
        let changes = open.fluid.tick(&mut open.world, water_id);
        if changes.is_empty() {
            return;
        }
        for (pos, block, state) in changes {
            open.dirty.insert(pos.chunk());
            // The level rides along: without it the client would draw every
            // flow as a full source cell.
            if self
                .to_client
                .send(ServerMessage::BlockUpdate { pos, block, state })
                .is_err()
            {
                self.running = false;
                return;
            }
        }
    }

    fn drain_script_commands(&mut self, depth: u32) {
        for command in self.host.take_commands() {
            let Some(block) = self.registry.by_name(&command.block_name) else {
                tracing::warn!(block = %command.block_name, "script tried to set unknown block");
                continue;
            };
            self.apply_set_block_internal(command.pos, block.0, depth);
        }
    }

    fn poll_mods_reload(&mut self) {
        if !self.host.reload_if_changed() {
            return;
        }
        for def in self.host.block_definitions() {
            if self.registry.by_name(&def.name).is_none() {
                tracing::warn!(
                    block = %def.name,
                    "mod registered a new block; restart required for it to appear"
                );
            }
        }
    }

    /// Write changed columns to disk, newest first, up to a budget.
    ///
    /// Returns how many were written, which is what `/save` reports back.
    fn save_dirty_columns(&mut self, max_columns: usize) -> usize {
        let Some(open) = &mut self.open else {
            return 0;
        };
        if open.dirty.is_empty() {
            return 0;
        }
        let dir = self.worlds.dir(&open.slug);
        let mut saved = 0usize;
        let mut failed = Vec::new();
        let mut remaining = max_columns;
        let candidates: Vec<ChunkPos> = open.dirty.drain().collect();
        for pos in candidates {
            if remaining == 0 {
                open.dirty.insert(pos);
                continue;
            }
            let Some(chunk) = open.world.column(pos) else {
                continue;
            };
            match save_column(&dir, pos, &chunk) {
                Ok(()) => {
                    saved += 1;
                    remaining -= 1;
                }
                Err(error) => {
                    tracing::error!(x = pos.x, z = pos.z, %error, "failed to save column");
                    failed.push(pos);
                }
            }
        }
        open.dirty.extend(failed);
        if saved > 0 {
            tracing::info!(saved, dir = %dir.display(), "world saved");
        }
        saved
    }
}

fn column_file(dir: &std::path::Path, pos: ChunkPos) -> PathBuf {
    dir.join(format!("col_{}_{}.bin.gz", pos.x, pos.z))
}

fn save_column(dir: &std::path::Path, pos: ChunkPos, chunk: &Chunk) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let flat = chunk.blocks_flat();
    let mut raw = Vec::with_capacity(12 + flat.len() * 2);
    raw.extend_from_slice(SAVE_MAGIC);
    raw.extend_from_slice(&SAVE_VERSION.to_le_bytes());
    raw.extend_from_slice(&(flat.len() as u32).to_le_bytes());
    for value in &flat {
        raw.extend_from_slice(&value.to_le_bytes());
    }
    let file = std::fs::File::create(column_file(dir, pos))?;
    let mut encoder = GzEncoder::new(file, Compression::default());
    encoder.write_all(&raw)?;
    encoder.finish()?;
    Ok(())
}

fn load_column(
    dir: &std::path::Path,
    pos: ChunkPos,
    section_count: usize,
) -> Option<Chunk> {
    let path = column_file(dir, pos);
    let file = std::fs::File::open(path).ok()?;
    let mut raw = Vec::new();
    GzDecoder::new(file).read_to_end(&mut raw).ok()?;
    if raw.len() < 12 || &raw[0..4] != SAVE_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(raw[4..8].try_into().ok()?);
    if version > SAVE_VERSION {
        return None;
    }
    let len = u32::from_le_bytes(raw[8..12].try_into().ok()?) as usize;
    if raw.len() != 12 + len * 2 || len != section_count * 4096 {
        return None;
    }
    let mut blocks = Vec::with_capacity(len);
    for value in raw[12..].chunks_exact(2) {
        let word = u16::from_le_bytes([value[0], value[1]]);
        // v1 cells are bare ids: shift them into the packed layout, state 0.
        blocks.push(if version == 1 { word << 4 } else { word });
    }
    Chunk::from_flat(section_count, &blocks)
}

pub mod fluid;

#[cfg(windows)]
mod windows_timer {
    use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};

    pub struct TimerResolution(u32);

    impl TimerResolution {
        pub fn new() -> Option<Self> {
            let result = unsafe { timeBeginPeriod(1) };
            (result == 0).then_some(Self(1))
        }
    }

    impl Drop for TimerResolution {
        fn drop(&mut self) {
            unsafe { timeEndPeriod(self.0) };
        }
    }
}

const SPIN_MARGIN: Duration = Duration::from_millis(2);

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::bounded;
    use lympha_core::worlds::GameMode;
    use lympha_protocol::ServerMessage as Msg;
    use std::path::Path;

    #[test]
    fn flowing_water_announces_its_level() {
        let root = temp_root("fluid-level");
        let mut harness = Harness::start(&root);
        let world = {
            let store = WorldStore::new(&root);
            store
                .create("Levels", 42, GameMode::Creative)
                .expect("create world")
        };
        harness.send(ClientMessage::OpenWorld {
            slug: world.slug.clone(),
        });
        harness.wait_for("world ready", |m| matches!(m, Msg::WorldReady { .. }).then_some(()));
        harness.send(ClientMessage::RequestChunk {
            pos: ChunkPos::new(0, 0),
        });
        harness.wait_for("column", |m| matches!(m, Msg::ChunkData { .. }).then_some(()));

        // Drop a source in the air; the cell under it must receive level 1,
        // and the update must say so instead of a bare id.
        harness.send(ClientMessage::SetBlock {
            pos: BlockPos::new(8, 80, 8),
            block: 7,
        });
        // wait_for panics on timeout, so reaching this line means a flowing
        // update carrying its level arrived.
        let level = harness.wait_for("flow update", |m| match m {
            Msg::BlockUpdate { pos, block, state } => {
                if *block == 7 && *state >= 1 && pos.y < 80 {
                    Some(*state)
                } else {
                    None
                }
            }
            _ => None,
        });
        assert_eq!(level, 1, "the first flow under a source is level 1");
        harness.stop();
    }

    #[test]
    fn v1_saves_load_with_every_block_at_state_zero() {
        let dir = std::env::temp_dir().join(format!("lympha_v1_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pos = ChunkPos::new(2, -3);
        let section_count = 4;
        let len = section_count * 4096;
        let mut raw = Vec::with_capacity(12 + len * 2);
        raw.extend_from_slice(SAVE_MAGIC);
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&(len as u32).to_le_bytes());
        for i in 0..len {
            raw.extend_from_slice(&(if i == 777 { 7u16 } else { 0u16 }).to_le_bytes());
        }
        let file = std::fs::File::create(column_file(&dir, pos)).unwrap();
        let mut encoder = GzEncoder::new(file, Compression::default());
        std::io::Write::write_all(&mut encoder, &raw).unwrap();
        encoder.finish().unwrap();

        let chunk = load_column(&dir, pos, section_count).expect("v1 save loads");
        let water = BlockPos::new(
            pos.block_origin().x + 777 % 16,
            777 / 256,
            pos.block_origin().z + (777 / 16) % 16,
        );
        assert_eq!(chunk.get_block(water), 7);
        assert_eq!(chunk.get_state(water), 0, "v1 ids are state-zero cells");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_roundtrip_through_v2_with_states() {
        let dir = std::env::temp_dir().join(format!("lympha_v2_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pos = ChunkPos::new(1, 1);
        let mut chunk = lympha_world::chunk::Chunk::filled_air(2);
        chunk.set_block_state(BlockPos::new(5, 30, 5), 7, 3);
        save_column(&dir, pos, &chunk).unwrap();
        let loaded = load_column(&dir, pos, 2).expect("v2 save loads");
        assert_eq!(loaded.get_block(BlockPos::new(5, 30, 5)), 7);
        assert_eq!(loaded.get_state(BlockPos::new(5, 30, 5)), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn test_config(saves_root: &str) -> EngineConfig {
        EngineConfig {
            tick_rate: 50,
            world: lympha_core::config::WorldConfig {
                save_dir: saves_root.to_string(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lympha-server-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A running server plus the ends of its two channels.
    struct Harness {
        to_server: Sender<ClientMessage>,
        from_server: Receiver<Msg>,
        handle: thread::JoinHandle<()>,
    }

    impl Harness {
        fn start(root: &Path) -> Self {
            let (to_server, from_client) = bounded::<ClientMessage>(64);
            let (to_client, from_server) = bounded::<Msg>(256);
            let mut server = Server::new(
                test_config(root.to_str().unwrap()),
                Arc::new(BlockRegistry::builtin()),
                ScriptHost::empty(),
                from_client,
                to_client,
            );
            let handle = thread::spawn(move || server.run());
            Self {
                to_server,
                from_server,
                handle,
            }
        }

        fn send(&self, message: ClientMessage) {
            self.to_server.send(message).expect("server is listening");
        }

        /// Pump messages until `want` returns something, or give up.
        fn wait_for<T>(&self, what: &str, mut want: impl FnMut(&Msg) -> Option<T>) -> T {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                match self.from_server.recv_timeout(Duration::from_millis(200)) {
                    Ok(message) => {
                        if let Some(found) = want(&message) {
                            return found;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(_) => panic!("server hung up while waiting for {what}"),
                }
            }
            panic!("timed out waiting for {what}");
        }

        fn stop(self) {
            self.send(ClientMessage::Shutdown);
            self.handle.join().expect("server thread");
        }
    }

    #[test]
    fn a_world_opens_with_the_player_above_ground() {
        // Spawning at a fixed height put the player inside a hill whenever the
        // terrain there was tall enough, so the spawn comes from the generator.
        let root = temp_root("spawn");
        let store = WorldStore::new(&root);
        let world = store.create("Spawn Test", 20260830, GameMode::Survival).unwrap();
        let harness = Harness::start(&root);
        harness.send(ClientMessage::OpenWorld {
            slug: world.slug.clone(),
        });
        let (spawn, mode) = harness.wait_for("world ready", |message| match message {
            Msg::WorldReady {
                spawn, game_mode, ..
            } => Some((*spawn, *game_mode)),
            _ => None,
        });
        assert_eq!(mode, GameMode::Survival, "the world's mode is reported back");

        let height = WorldHeight::new(256).unwrap();
        let blocks = TerrainBlocks::from_registry(&BlockRegistry::builtin()).unwrap();
        let generator = TerrainGenerator::new(20260830, height, blocks);
        let surface = generator.surface_height(SPAWN_X, SPAWN_Z) as f32;
        assert!(
            spawn[1] > surface,
            "spawn {} is not above the surface {surface}",
            spawn[1]
        );
        harness.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edits_persist_and_the_descriptor_remembers_the_player() {
        let root = temp_root("persist");
        let store = WorldStore::new(&root);
        let world = store.create("Persist", 4242, GameMode::Creative).unwrap();

        let harness = Harness::start(&root);
        harness.send(ClientMessage::OpenWorld {
            slug: world.slug.clone(),
        });
        harness.wait_for("world ready", |m| matches!(m, Msg::WorldReady { .. }).then_some(()));
        harness.send(ClientMessage::RequestChunk {
            pos: ChunkPos::new(0, 0),
        });
        harness.wait_for("first column", |m| {
            matches!(m, Msg::ChunkData { .. }).then_some(())
        });

        let target = BlockPos::new(5, 70, 5);
        harness.send(ClientMessage::SetBlock {
            pos: target,
            block: 4,
        });
        harness.wait_for("block update", |m| match m {
            Msg::BlockUpdate { pos, block, .. } if *pos == target && *block == 4 => Some(()),
            _ => None,
        });
        harness.send(ClientMessage::PlayerMoved {
            position: [1.0, 90.0, 2.0],
            yaw: 0.5,
            pitch: -0.25,
            health: 20.0,
            game_mode: GameMode::Survival,
        });
        harness.stop();

        assert!(
            store.dir(&world.slug).join("col_0_0.bin.gz").exists(),
            "the edited column was written"
        );
        let meta = store.read_meta(&world.slug).expect("descriptor survives");
        let player = meta.player.expect("the player's position was recorded");
        assert_eq!(player.position, [1.0, 90.0, 2.0]);
        assert_eq!(
            meta.game_mode,
            GameMode::Survival,
            "a mode changed in game is what the world reopens in"
        );

        // Reopening must hand back the edited block, not a freshly generated one.
        let harness = Harness::start(&root);
        harness.send(ClientMessage::OpenWorld {
            slug: world.slug.clone(),
        });
        let spawn = harness.wait_for("world ready", |m| match m {
            Msg::WorldReady { spawn, .. } => Some(*spawn),
            _ => None,
        });
        assert_eq!(spawn, [1.0, 90.0, 2.0], "reopening resumes where we left off");
        harness.send(ClientMessage::RequestChunk {
            pos: ChunkPos::new(0, 0),
        });
        harness.wait_for("reloaded column", |m| match m {
            Msg::ChunkData { blocks, .. } => {
                let index = (70 / 16) * 4096 + (70 % 16) * 256 + 5 * 16 + 5;
                let cell = blocks[index];
                assert_eq!(
                    (lympha_world::chunk::cell_id(cell), lympha_world::chunk::cell_state(cell)),
                    (4, 0),
                    "the edit survived a restart"
                );
                Some(())
            }
            _ => None,
        });
        harness.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn worlds_can_be_swapped_without_restarting_the_server() {
        let root = temp_root("swap");
        let store = WorldStore::new(&root);
        let first = store.create("First", 11, GameMode::Creative).unwrap();
        let second = store.create("Second", 22, GameMode::Survival).unwrap();

        let harness = Harness::start(&root);
        harness.send(ClientMessage::OpenWorld {
            slug: first.slug.clone(),
        });
        let seed = harness.wait_for("first world", |m| match m {
            Msg::WorldReady { seed, .. } => Some(*seed),
            _ => None,
        });
        assert_eq!(seed, 11);

        harness.send(ClientMessage::OpenWorld {
            slug: second.slug.clone(),
        });
        // Closing the old world must come before the new one is announced, or a
        // client would apply the new spawn and then be told the world went away.
        harness.wait_for("first world closed", |m| {
            matches!(m, Msg::WorldClosed).then_some(())
        });
        let seed = harness.wait_for("second world", |m| match m {
            Msg::WorldReady { seed, .. } => Some(*seed),
            _ => None,
        });
        assert_eq!(seed, 22, "the second world's seed is in force");

        harness.send(ClientMessage::LeaveWorld);
        harness.wait_for("left", |m| matches!(m, Msg::WorldClosed).then_some(()));
        harness.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn opening_a_world_that_is_not_there_is_reported_not_fatal() {
        let root = temp_root("missing");
        let harness = Harness::start(&root);
        harness.send(ClientMessage::OpenWorld {
            slug: "nowhere".to_string(),
        });
        let text = harness.wait_for("notice", |m| match m {
            Msg::Notice { text } => Some(text.clone()),
            _ => None,
        });
        assert!(text.contains("nowhere"), "the notice names the world: {text}");
        // The server has to still be alive and able to open a real world.
        let world = WorldStore::new(&root)
            .create("Real", 7, GameMode::Creative)
            .unwrap();
        harness.send(ClientMessage::OpenWorld { slug: world.slug });
        harness.wait_for("world ready", |m| {
            matches!(m, Msg::WorldReady { .. }).then_some(())
        });
        harness.stop();
        let _ = std::fs::remove_dir_all(&root);
    }
}
