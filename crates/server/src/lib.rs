use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use lympha_core::config::EngineConfig;
use lympha_protocol::{ClientMessage, ServerMessage};
use lympha_world::block::BlockRegistry;
use lympha_world::chunk::{Chunk, World};
use lympha_world::terrain::{TerrainBlocks, TerrainGenerator};
use lympha_world::{ChunkPos, WorldHeight};
use std::thread;
use std::time::{Duration, Instant};

pub struct Server {
    config: EngineConfig,
    from_client: Receiver<ClientMessage>,
    to_client: Sender<ServerMessage>,
    world: World,
    generator: TerrainGenerator,
    generation_tx: crossbeam_channel::Sender<(ChunkPos, Chunk)>,
    generation_rx: crossbeam_channel::Receiver<(ChunkPos, Chunk)>,
    requested: std::collections::HashSet<ChunkPos>,
    tick: u64,
    running: bool,
}

impl Server {
    pub fn new(
        config: EngineConfig,
        from_client: Receiver<ClientMessage>,
        to_client: Sender<ServerMessage>,
    ) -> Self {
        let height = WorldHeight::new(config.world.height).unwrap_or_else(|| {
            tracing::warn!(height = config.world.height, "invalid world height, using 256");
            WorldHeight::new(256).unwrap()
        });
        let registry = BlockRegistry::builtin();
        let terrain_blocks = TerrainBlocks::from_registry(&registry)
            .expect("builtin registry is complete");
        let generator = TerrainGenerator::new(config.world.seed, height, terrain_blocks);
        let (generation_tx, generation_rx) = crossbeam_channel::unbounded();
        Self {
            config,
            from_client,
            to_client,
            world: World::new(height),
            generator,
            generation_tx,
            generation_rx,
            requested: std::collections::HashSet::new(),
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
            "server started"
        );
        let mut next_tick = Instant::now();
        let mut window_start = Instant::now();
        let mut window_ticks = 0u32;
        let mut last_late_warn = Instant::now();
        while self.running {
            let period =
                Duration::from_secs_f64(1.0 / f64::from(self.config.tick_rate.max(1)));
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
            let elapsed = window_start.elapsed();
            if elapsed >= Duration::from_secs(1) {
                let tps = window_ticks as f32 / elapsed.as_secs_f32();
                window_ticks = 0;
                window_start = Instant::now();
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
        tracing::info!(
            ticks = self.tick,
            columns = self.world.column_count(),
            "server stopped"
        );
    }

    fn request_chunk(&mut self, pos: ChunkPos) {
        if self.world.contains_column(pos) {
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

    fn collect_generated_columns(&mut self) {
        while let Ok((pos, chunk)) = self.generation_rx.try_recv() {
            self.requested.remove(&pos);
            let blocks = chunk.blocks_flat();
            self.world.insert_column(pos, chunk);
            if self
                .to_client
                .send(ServerMessage::ChunkData { pos, blocks })
                .is_err()
            {
                self.running = false;
                break;
            }
        }
    }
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

    #[test]
    fn server_streams_requested_chunks() {
        let (to_server, from_client) = bounded::<ClientMessage>(8);
        let (to_client, from_server) = bounded::<ServerMessage>(8);
        let config = EngineConfig {
            tick_rate: 50,
            ..Default::default()
        };
        let mut server = Server::new(config, from_client, to_client);
        let handle = thread::spawn(move || server.run());

        to_server
            .send(ClientMessage::RequestChunk {
                pos: ChunkPos::new(0, 0),
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got_chunk = false;
        while Instant::now() < deadline {
            match from_server.recv_timeout(Duration::from_millis(200)) {
                Ok(ServerMessage::ChunkData { pos, blocks }) => {
                    assert_eq!(pos, ChunkPos::new(0, 0));
                    assert_eq!(blocks.len(), 16 * 4096);
                    assert!(blocks.iter().any(|b| *b != 0));
                    got_chunk = true;
                    break;
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => panic!("server hung up early"),
            }
        }
        assert!(got_chunk, "no chunk data received");

        to_server.send(ClientMessage::Shutdown).unwrap();
        handle.join().unwrap();
    }
}
