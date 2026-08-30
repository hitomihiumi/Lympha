use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use lympha_core::config::EngineConfig;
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
const SAVE_VERSION: u32 = 1;
const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);
const MODS_SCAN_INTERVAL: Duration = Duration::from_secs(1);
const SCRIPT_COMMAND_DEPTH: u32 = 4;

pub struct Server {
    config: EngineConfig,
    registry: Arc<BlockRegistry>,
    host: ScriptHost,
    from_client: Receiver<ClientMessage>,
    to_client: Sender<ServerMessage>,
    world: World,
    generator: TerrainGenerator,
    generation_tx: crossbeam_channel::Sender<(ChunkPos, Chunk)>,
    generation_rx: crossbeam_channel::Receiver<(ChunkPos, Chunk)>,
    requested: HashSet<ChunkPos>,
    dirty: HashSet<ChunkPos>,
    day_secs: f32,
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
        let day_secs_start = 0.15 * config.day_length_secs.max(1) as f32;
        let height = WorldHeight::new(config.world.height).unwrap_or_else(|| {
            tracing::warn!(height = config.world.height, "invalid world height, using 256");
            WorldHeight::new(256).unwrap()
        });
        let terrain_blocks =
            TerrainBlocks::from_registry(&registry).expect("registry is complete");
        let generator = TerrainGenerator::new(config.world.seed, height, terrain_blocks);
        let (generation_tx, generation_rx) = crossbeam_channel::unbounded();
        Self {
            config,
            registry,
            host,
            from_client,
            to_client,
            world: World::new(height),
            generator,
            generation_tx,
            generation_rx,
            requested: HashSet::new(),
            dirty: HashSet::new(),
            day_secs: day_secs_start,
            last_autosave: Instant::now(),
            last_mods_scan: Instant::now(),
            tick: 0,
            running: true,
        }
    }

    pub fn run(&mut self) {
        #[cfg(windows)]
        let _timer_resolution = windows_timer::TimerResolution::new();

        tracing::info!(
            tick_rate = self.config.tick_rate,
            seed = self.config.world.seed,
            height = self.world.height().blocks(),
            save_dir = %self.config.world.save_dir,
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
                    Ok(ClientMessage::Shutdown) => self.running = false,
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => self.running = false,
                }
            }
            self.collect_generated_columns();
            if !self.running {
                break;
            }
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
            self.day_secs += period.as_secs_f32();
            let elapsed = window_start.elapsed();
            if elapsed >= Duration::from_secs(1) {
                let tps = window_ticks as f32 / elapsed.as_secs_f32();
                window_ticks = 0;
                window_start = Instant::now();
                let day_len = self.config.day_length_secs.max(1) as f32;
                let fraction = (self.day_secs / day_len) % 1.0;
                if self
                    .to_client
                    .send(ServerMessage::TimeOfDay { fraction })
                    .is_err()
                {
                    break;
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
        self.save_dirty_columns(usize::MAX);
        tracing::info!(
            ticks = self.tick,
            columns = self.world.column_count(),
            "server stopped"
        );
    }

    fn request_chunk(&mut self, pos: ChunkPos) {
        if self.world.contains_column(pos) {
            self.send_column(pos);
            return;
        }
        if let Some(chunk) = load_column(&self.save_path(), pos, self.world.height().sections()) {
            tracing::info!(x = pos.x, z = pos.z, "column loaded from disk");
            self.world.insert_column(pos, chunk);
            self.send_column(pos);
            return;
        }
        if !self.requested.insert(pos) {
            return;
        }
        let generator = self.generator.clone();
        let generation_tx = self.generation_tx.clone();
        rayon::spawn(move || {
            let chunk = generator.generate(pos);
            let _ = generation_tx.send((pos, chunk));
        });
    }

    fn send_column(&mut self, pos: ChunkPos) {
        let blocks = self
            .world
            .column(pos)
            .expect("column present")
            .blocks_flat();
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
            self.requested.remove(&pos);
            self.world.insert_column(pos, chunk);
            self.send_column(pos);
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
        if pos.y < 0 || pos.y >= self.world.height().blocks() as i32 {
            tracing::warn!(?pos, "rejected block update out of vertical range");
            return;
        }
        let chunk_pos = pos.chunk();
        if !self.world.contains_column(chunk_pos) {
            tracing::warn!(?pos, "rejected block update in unloaded column");
            return;
        }
        let old = self.world.get_block(pos);
        if old == block {
            return;
        }
        self.world.set_block(pos, block);
        self.dirty.insert(chunk_pos);
        let old_name = self.registry.name_of(BlockId(old)).to_string();
        let new_name = self.registry.name_of(BlockId(block)).to_string();
        tracing::info!(x = pos.x, y = pos.y, z = pos.z, block = %new_name, "block updated");
        self.host.prefill_world(pos, &old_name);
        self.host.on_block_changed(pos, &old_name, &new_name);
        if self
            .to_client
            .send(ServerMessage::BlockUpdate { pos, block })
            .is_err()
        {
            self.running = false;
            return;
        }
        self.drain_script_commands(depth - 1);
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

    fn save_path(&self) -> PathBuf {
        PathBuf::from(&self.config.world.save_dir)
    }

    fn save_dirty_columns(&mut self, max_columns: usize) {
        if self.dirty.is_empty() {
            return;
        }
        let dir = self.save_path();
        let mut saved = 0usize;
        let mut failed = Vec::new();
        let mut remaining = max_columns;
        let candidates: Vec<ChunkPos> = self.dirty.drain().collect();
        for pos in candidates {
            if remaining == 0 {
                self.dirty.insert(pos);
                continue;
            }
            let Some(chunk) = self.world.column(pos) else {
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
        self.dirty.extend(failed);
        if saved > 0 {
            tracing::info!(saved, dir = %dir.display(), "world saved");
        }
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
    if version != SAVE_VERSION {
        return None;
    }
    let len = u32::from_le_bytes(raw[8..12].try_into().ok()?) as usize;
    if raw.len() != 12 + len * 2 || len != section_count * 4096 {
        return None;
    }
    let mut blocks = Vec::with_capacity(len);
    for value in raw[12..].chunks_exact(2) {
        blocks.push(u16::from_le_bytes([value[0], value[1]]));
    }
    Chunk::from_flat(section_count, &blocks)
}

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
    use lympha_protocol::ServerMessage as Msg;

    fn test_config(save_dir: &str) -> EngineConfig {
        EngineConfig {
            tick_rate: 50,
            world: lympha_core::config::WorldConfig {
                save_dir: save_dir.to_string(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn server_edits_blocks_and_persists_them() {
        let dir = std::env::temp_dir().join(format!("lympha-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (to_server, from_client) = bounded::<ClientMessage>(32);
        let (to_client, from_server) = bounded::<Msg>(64);
        let registry = Arc::new(BlockRegistry::builtin());
        let mut server = Server::new(
            test_config(dir.to_str().unwrap()),
            registry,
            ScriptHost::empty(),
            from_client,
            to_client,
        );
        let handle = thread::spawn(move || server.run());

        to_server
            .send(ClientMessage::RequestChunk { pos: ChunkPos::new(0, 0) })
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut columns = 0;
        while columns < 1 && Instant::now() < deadline {
            match from_server.recv_timeout(Duration::from_millis(200)) {
                Ok(Msg::ChunkData { .. }) => columns += 1,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(_) => panic!("server hung up"),
            }
        }
        assert!(columns >= 1, "no chunk streamed");

        let target = BlockPos::new(5, 70, 5);
        to_server
            .send(ClientMessage::SetBlock { pos: target, block: 4 })
            .unwrap();
        let mut confirmed = false;
        while Instant::now() < deadline && !confirmed {
            match from_server.recv_timeout(Duration::from_millis(200)) {
                Ok(Msg::BlockUpdate { pos, block }) => {
                    assert_eq!(pos, target);
                    assert_eq!(block, 4);
                    confirmed = true;
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(_) => panic!("server hung up"),
            }
        }
        assert!(confirmed, "no block update received");

        to_server.send(ClientMessage::Shutdown).unwrap();
        handle.join().unwrap();

        let saved = dir.join("col_0_0.bin.gz");
        assert!(saved.exists(), "column save file missing");

        let (to_server2, from_client2) = bounded::<ClientMessage>(32);
        let (to_client2, from_server2) = bounded::<Msg>(64);
        let registry = Arc::new(BlockRegistry::builtin());
        let mut server2 = Server::new(
            test_config(dir.to_str().unwrap()),
            registry,
            ScriptHost::empty(),
            from_client2,
            to_client2,
        );
        let handle2 = thread::spawn(move || server2.run());
        to_server2
            .send(ClientMessage::RequestChunk { pos: ChunkPos::new(0, 0) })
            .unwrap();
        let deadline2 = Instant::now() + Duration::from_secs(10);
        let mut verified = false;
        while Instant::now() < deadline2 && !verified {
            match from_server2.recv_timeout(Duration::from_millis(200)) {
                Ok(Msg::ChunkData { blocks, .. }) => {
                    let index = (70 / 16) * 4096 + (70 % 16) * 256 + 5 * 16 + 5;
                    assert_eq!(blocks[index], 4, "edited block must survive reload");
                    verified = true;
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(_) => panic!("server hung up"),
            }
        }
        assert!(verified, "chunk not reloaded");
        to_server2.send(ClientMessage::Shutdown).unwrap();
        handle2.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
