pub mod entities;
pub mod health;
pub mod render_world;
pub mod ui;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender};
use egui_wgpu::ScreenDescriptor;
use glam::Vec3;
use lympha_core::config::EngineConfig;
use lympha_core::localization::Localization;
use lympha_phys::RaycastHit;
use lympha_protocol::{ClientMessage, ServerMessage};
use lympha_render::camera::Camera;
use lympha_render::{Renderer, UiFrame, UiLayer};
use lympha_world::block::BlockRegistry;
use lympha_world::{BlockPos, WorldHeight};
use render_world::RenderWorld;
use lympha_core::worlds::{GameMode, WorldStore, random_seed};
use entities::{MobKind, Mobs};
use health::Vitals;
use ui::{Screen, Settings, StatsSnapshot, UiAction, UiState};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

const BASE_SENSITIVITY: f32 = 0.0022;
const CHUNK_REQUEST_BUDGET: usize = 12;
const UNLOAD_INTERVAL: Duration = Duration::from_millis(500);
const GRAVITY: f32 = 28.0;
const JUMP_SPEED: f32 = 8.4;
const TERMINAL_VELOCITY: f32 = 60.0;
const EYE_HEIGHT: f32 = 1.62;
const REACH: f32 = 5.0;
const PLAYER_SPAWN: Vec3 = Vec3::new(8.5, 200.0, 8.5);

struct Player {
    body: lympha_phys::KinematicBody,
    on_ground: bool,
}

pub struct Client {
    base_title: String,
    window_size: (u32, u32),
    world_seed: u64,
    world_height_blocks: u32,
    settings: Settings,
    /// Interface state: open screens, inventory, theme.
    ui: UiState,
    /// Block icons for the interface; ready once the egui context exists.
    icons: Option<ui::BlockIcons>,
    /// Block registry, shared with the world and read by the interface.
    registry: Arc<BlockRegistry>,
    /// Mouse grabbed by the world. Derived from the screen stack every frame.
    captured: bool,
    water_id: u16,
    to_server: Sender<ClientMessage>,
    from_server: Receiver<ServerMessage>,
    started: Instant,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    ui_layer: Option<UiLayer>,
    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,
    transparent_cursor: egui::CustomCursorImage,
    loc: Arc<Localization>,
    camera: Camera,
    player: Player,
    current_hit: Option<RaycastHit>,
    render_world: RenderWorld,
    keys: HashSet<PhysicalKey>,
    cursor_delta: (f64, f64),
    last_frame: Instant,
    frames: u32,
    stats_window: Instant,
    fps: f32,
    tps: f32,
    tick: u64,
    day_fraction: f32,
    rtt: Duration,
    next_ping_id: u64,
    last_ping: Instant,
    last_unload: Instant,
    stats_log: Instant,
    auto_close: Option<Instant>,
    auto_dig_at_ms: Option<u64>,
    auto_dig_done: bool,
    atlas_rgba: Option<Vec<u8>>,
    /// Saved worlds on disk. The menu reads it; the server owns their contents.
    worlds: WorldStore,
    /// Where the open world says the player starts, for `/spawn`.
    world_spawn: Vec3,
    /// Survival vitals: health, air, fall tracking. Creative never touches it.
    vitals: Vitals,
    /// Loose item drops lying in the world.
    drops: entities::DroppedItems,
    /// Mobs wandering the loaded window.
    mobs: Mobs,
    /// Seconds until the next mob-spawn attempt.
    mob_spawn_timer: f32,
    /// Deterministic scatter for spawn positions and timings.
    spawn_rng: u64,
    /// Bedrock, which survival refuses to break.
    bedrock_id: Option<u16>,
    /// Last position reported to the server, so it is not told every frame.
    last_position_report: Instant,
}

impl Client {
    pub fn run(
        config: EngineConfig,
        registry: std::sync::Arc<BlockRegistry>,
        loc: Arc<Localization>,
        atlas_rgba: Option<Vec<u8>>,
        to_server: Sender<ClientMessage>,
        from_server: Receiver<ServerMessage>,
    ) -> Result<()> {
        let event_loop =
            EventLoop::builder().build().context("failed to create event loop")?;
        event_loop.set_control_flow(ControlFlow::Poll);
        let mut client =
            Client::new(config, registry, loc, atlas_rgba, to_server, from_server);
        event_loop
            .run_app(&mut client)
            .context("event loop terminated with error")?;
        Ok(())
    }

    fn new(
        config: EngineConfig,
        registry: std::sync::Arc<BlockRegistry>,
        loc: Arc<Localization>,
        atlas_rgba: Option<Vec<u8>>,
        to_server: Sender<ClientMessage>,
        from_server: Receiver<ServerMessage>,
    ) -> Self {
        let auto_close = std::env::var("LYMPHA_AUTOCLOSE_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        let height = WorldHeight::new(config.world.height).unwrap_or_else(|| {
            tracing::warn!(height = config.world.height, "invalid world height, using 256");
            WorldHeight::new(256).unwrap()
        });
        let settings = Settings::from_config(&config);
        let mut ui = UiState::new(&registry, settings.tick_rate);
        let water_id = registry.by_name("water").map_or(u16::MAX, |id| id.0);
        let bedrock_id = registry.by_name("bedrock").map(|id| id.0);
        let auto_dig_at_ms = std::env::var("LYMPHA_AUTO_DIG_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok());
        // Test hook: drop straight into a world (the newest one, or a fresh
        // "Smoke" world when none exist), so an automated run exercises the
        // in-world path without driving the menus.
        if std::env::var("LYMPHA_AUTO_WORLD").map_or(false, |value| !value.is_empty()) {
            let store =
                WorldStore::new(&config.world.save_dir).with_default_seed(config.world.seed);
            match store.list().first().map(|entry| entry.slug.clone()) {
                Some(slug) => ui.request(UiAction::OpenWorld { slug }),
                None => ui.request(UiAction::CreateWorld {
                    name: "Smoke".into(),
                    seed: Some(random_seed()),
                    game_mode: GameMode::Creative,
                }),
            }
        }
        Self {
            base_title: config.window.title.clone(),
            window_size: (config.window.width, config.window.height),
            world_seed: config.world.seed,
            world_height_blocks: height.blocks(),
            water_id,
            settings,
            ui,
            icons: None,
            registry: Arc::clone(&registry),
            captured: false,
            to_server,
            from_server,
            started: Instant::now(),
            window: None,
            renderer: None,
            ui_layer: None,
            vitals: Vitals::full(),
            drops: entities::DroppedItems::new(),
            mobs: Mobs::new(),
            mob_spawn_timer: 3.0,
            spawn_rng: 0x853C_49E6_748F_EA9B,
            egui_ctx: egui::Context::default(),
            egui_state: None,
            transparent_cursor: egui::CustomCursorImage {
                rgba: std::sync::Arc::from(vec![0u8; 8 * 8 * 4].into_boxed_slice()),
                size: [8, 8],
                hotspot: [0, 0],
            },
            loc,
            camera: Camera::default(),
            player: Player {
                body: lympha_phys::KinematicBody::new(PLAYER_SPAWN, 0.3, 1.8),
                on_ground: false,
            },
            current_hit: None,
            render_world: RenderWorld::new(height, registry),
            keys: HashSet::new(),
            cursor_delta: (0.0, 0.0),
            last_frame: Instant::now(),
            frames: 0,
            stats_window: Instant::now(),
            fps: 0.0,
            tps: 0.0,
            tick: 0,
            day_fraction: 0.25,
            rtt: Duration::ZERO,
            next_ping_id: 0,
            last_ping: Instant::now(),
            last_unload: Instant::now(),
            stats_log: Instant::now(),
            auto_close,
            auto_dig_at_ms,
            auto_dig_done: false,
            atlas_rgba,
            worlds: WorldStore::new(&config.world.save_dir).with_default_seed(config.world.seed),
            world_spawn: PLAYER_SPAWN,
            bedrock_id: bedrock_id,
            last_position_report: Instant::now(),
        }
    }

    /// Forget the loaded world on both sides of the renderer.
    fn drop_world(&mut self) {
        let height = WorldHeight::new(self.world_height_blocks)
            .unwrap_or_else(|| WorldHeight::new(256).expect("256 is valid"));
        self.render_world = RenderWorld::new(height, Arc::clone(&self.registry));
        self.drops.clear();
        self.mobs.clear();
        if let Some(renderer) = &mut self.renderer {
            renderer.clear_sections();
        }
    }

    /// Put the player somewhere and stop them falling from the last place.
    fn place_player(&mut self, position: Vec3) {
        self.player.body.position = position;
        self.player.body.velocity = Vec3::ZERO;
        self.player.on_ground = false;
        self.camera.position = position + Vec3::new(0.0, EYE_HEIGHT, 0.0);
    }

    /// Carry out one thing the interface asked for.
    ///
    /// Returns false when the client should stop, which is the only case the
    /// caller has to treat differently.
    fn apply_action(&mut self, action: UiAction) -> bool {
        match action {
            UiAction::Quit => return false,
            UiAction::OpenWorld { slug } => {
                self.drop_world();
                let _ = self.to_server.send(ClientMessage::OpenWorld { slug });
            }
            UiAction::CreateWorld {
                name,
                seed,
                game_mode,
            } => {
                let seed = seed.unwrap_or_else(random_seed);
                match self.worlds.create(&name, seed, game_mode) {
                    Ok(entry) => {
                        self.ui.worlds_dirty = true;
                        self.drop_world();
                        let _ = self.to_server.send(ClientMessage::OpenWorld { slug: entry.slug });
                    }
                    Err(error) => {
                        tracing::error!(%error, "failed to create world");
                        self.ui.chat.error(format!("could not create world: {error}"));
                        self.ui.pop();
                    }
                }
            }
            UiAction::DeleteWorld { slug } => {
                if let Err(error) = self.worlds.delete(&slug) {
                    tracing::error!(world = %slug, %error, "failed to delete world");
                }
                self.ui.worlds_dirty = true;
            }
            UiAction::LeaveWorld => {
                self.report_position();
                let _ = self.to_server.send(ClientMessage::LeaveWorld);
            }
            UiAction::RefreshWorlds => self.ui.worlds_dirty = true,
            UiAction::SetTime(fraction) => {
                self.day_fraction = fraction;
                let _ = self.to_server.send(ClientMessage::SetTime { fraction });
            }
            UiAction::SaveWorld => {
                let _ = self.to_server.send(ClientMessage::SaveNow);
            }
            UiAction::Teleport(target) => {
                self.place_player(Vec3::new(target[0], target[1], target[2]));
            }
            UiAction::GoToSpawn => {
                let spawn = self.world_spawn;
                self.place_player(spawn);
            }
            UiAction::SetGameMode(mode) => {
                self.ui.game_mode = mode;
                if !mode.allows_flight() {
                    self.settings.flying = false;
                } else {
                    // Creative shrugs off whatever was killing the player.
                    self.vitals = Vitals::full();
                }
                self.report_position();
            }
            UiAction::Respawn => {
                // Fresh body at the world's spawn point; the server hears
                // about it through the position report below.
                self.vitals = Vitals::full();
                let spawn = self.world_spawn;
                self.place_player(spawn);
                self.ui.close_all();
                self.report_position();
            }
            UiAction::Give { block, count } => {
                let left = self.ui.inventory.add(block, count);
                if left > 0 {
                    self.ui.chat.error(format!("{left} did not fit"));
                }
            }
            UiAction::ClearChat => self.ui.chat = ui::Chat::new(),
        }
        true
    }

    /// Break the block being looked at.
    ///
    /// In survival the block pops out as a drop the player walks over to
    /// collect, rather than teleporting into the inventory. The drop lives on
    /// the client, like the inventory it feeds.
    fn break_block(&mut self, pos: BlockPos) {
        if self.vitals.is_dead() {
            return;
        }
        let block = self.render_world.block_at(pos);
        if block == 0 {
            return;
        }
        if self.ui.game_mode.uses_inventory() {
            if Some(block) == self.bedrock_id {
                self.ui.chat.error(self.loc.t("ui.unbreakable").to_string());
                return;
            }
            // A scatter burst up and sideways, steered deterministically by
            // the block position so the same break always scatters the same way.
            let angle = (pos.x as f32 * 12.9898 + pos.z as f32 * 78.233 + pos.y as f32 * 3.71)
                .fract()
                * std::f32::consts::TAU;
            let velocity = Vec3::new(angle.sin() * 1.4, 2.4, angle.cos() * 1.4);
            let center =
                Vec3::new(pos.x as f32 + 0.5, pos.y as f32 + 0.375, pos.z as f32 + 0.5);
            self.drops.spawn(block, 1, center, velocity);
        }
        let _ = self.to_server.send(ClientMessage::SetBlock { pos, block: 0 });
    }

    /// Place the selected block, spending it in survival.
    fn place_block(&mut self, pos: BlockPos) {
        if self.vitals.is_dead() {
            return;
        }
        let block = self.ui.inventory.selected_block();
        if block == 0 || self.player.body.intersects_block(pos) {
            return;
        }
        if self.ui.game_mode.uses_inventory() {
            if self.ui.inventory.selected_count() == 0 {
                return;
            }
            self.ui.inventory.consume_selected();
        }
        let _ = self.to_server.send(ClientMessage::SetBlock { pos, block });
    }

    /// Tell the server where the player is, so the world resumes there.
    fn report_position(&mut self) {
        if !self.ui.in_world {
            return;
        }
        let position = self.player.body.position;
        let _ = self.to_server.send(ClientMessage::PlayerMoved {
            position: [position.x, position.y, position.z],
            yaw: self.camera.yaw,
            pitch: self.camera.pitch,
            game_mode: self.ui.game_mode,
            health: self.vitals.health(),
        });
        self.last_position_report = Instant::now();
    }

    fn drain_server_messages(&mut self) {
        while let Ok(message) = self.from_server.try_recv() {
            match message {
                ServerMessage::Pong { sent_at, .. } => {
                    self.rtt = self.started.elapsed().saturating_sub(sent_at);
                }
                ServerMessage::TickReport { tick, tps } => {
                    self.tick = tick;
                    self.tps = tps;
                }
                ServerMessage::ChunkData { pos, blocks } => {
                    self.render_world.set_column(pos, blocks);
                    self.render_world.rt_on_column_loaded(pos);
                }
                ServerMessage::BlockUpdate { pos, block, state } => {
                    tracing::info!(x = pos.x, y = pos.y, z = pos.z, block, state, "block update applied");
                    self.render_world.set_block_state(pos, block, state);
                    if let Some(renderer) = &mut self.renderer {
                        let opacity = self.render_world.shadow_opacity_at(pos);
                        renderer.write_voxels([pos.x, pos.y, pos.z], [1, 1, 1], &[opacity]);
                    }
                }
                ServerMessage::TimeOfDay { fraction } => {
                    self.day_fraction = fraction;
                }
                ServerMessage::WorldReady {
                    slug,
                    name,
                    seed,
                    game_mode,
                    spawn,
                    yaw,
                    pitch,
                    day_fraction,
                    health,
                } => {
                    tracing::info!(world = %slug, name = %name, seed, "entering world");
                    self.world_seed = seed;
                    self.day_fraction = day_fraction;
                    self.ui.world_name = name;
                    self.ui.game_mode = game_mode;
                    self.ui.in_world = true;
                    if !game_mode.allows_flight() {
                        self.settings.flying = false;
                    }
                    // A world left while dead resurrects the player rather
                    // than dumping the death screen on a fresh session.
                    self.vitals = Vitals::new(if health > 0.0 {
                        health
                    } else {
                        health::MAX_HEALTH
                    });
                    self.world_spawn = Vec3::new(spawn[0], spawn[1], spawn[2]);
                    let spawn = self.world_spawn;
                    self.place_player(spawn);
                    self.camera.yaw = yaw;
                    self.camera.pitch = pitch;
                    self.ui.close_all();
                    self.ui.chat.system(format!(
                        "{} · {game_mode}",
                        self.ui.world_name
                    ));
                }
                ServerMessage::WorldClosed => {
                    tracing::info!("world closed");
                    self.ui.in_world = false;
                    self.ui.world_name.clear();
                    self.drop_world();
                    self.ui.close_all();
                    self.ui.push(Screen::MainMenu);
                }
                ServerMessage::Notice { text } => self.ui.chat.system(text),
            }
        }
    }

    fn update_player(&mut self, dt: f32) {
        let sensitivity = BASE_SENSITIVITY * self.settings.sensitivity;
        self.camera.yaw += (self.cursor_delta.0 as f32) * sensitivity;
        self.camera.pitch -= (self.cursor_delta.1 as f32) * sensitivity;
        self.camera.pitch = self.camera.pitch.clamp(-1.55, 1.55);
        self.cursor_delta = (0.0, 0.0);
        self.camera.fov_y_degrees = self.settings.fov;
        if self.vitals.is_dead() {
            // The dead do not walk; the look direction still drains so the
            // cursor does not spin the camera the moment they respawn.
            return;
        }

        let pressed =
            |keys: &HashSet<PhysicalKey>, code: KeyCode| keys.contains(&PhysicalKey::Code(code));
        let yaw = self.camera.yaw;
        let forward = Vec3::new(yaw.sin(), 0.0, -yaw.cos());
        let right = Vec3::new(yaw.cos(), 0.0, yaw.sin());
        let mut wish = Vec3::ZERO;
        if pressed(&self.keys, KeyCode::KeyW) {
            wish += forward;
        }
        if pressed(&self.keys, KeyCode::KeyS) {
            wish -= forward;
        }
        if pressed(&self.keys, KeyCode::KeyD) {
            wish += right;
        }
        if pressed(&self.keys, KeyCode::KeyA) {
            wish -= right;
        }
        let boost = if pressed(&self.keys, KeyCode::ControlLeft) {
            self.settings.boost
        } else {
            1.0
        };
        let jump = pressed(&self.keys, KeyCode::Space);
        let descend =
            pressed(&self.keys, KeyCode::ShiftLeft) || pressed(&self.keys, KeyCode::ShiftRight);

        let submerged = self.is_submerged();
        // Flight is a creative-mode privilege; the setting stays but has no
        // effect in survival.
        let flying = self.settings.flying && self.ui.game_mode.allows_flight();
        if flying {
            if jump {
                wish += Vec3::Y;
            }
            if descend {
                wish -= Vec3::Y;
            }
            self.player.body.velocity = if wish.length_squared() > 0.0 {
                wish.normalize() * self.settings.fly_speed * boost
            } else {
                Vec3::ZERO
            };
        } else {
            if wish.length_squared() > 0.0 {
                wish = wish.normalize();
            }
            let speed = self.settings.walk_speed * boost.min(2.0) * if submerged { 0.6 } else { 1.0 };
            self.player.body.velocity.x = wish.x * speed;
            self.player.body.velocity.z = wish.z * speed;
            let water_gravity = if submerged { GRAVITY * 0.25 } else { GRAVITY };
            self.player.body.velocity.y -= water_gravity * dt;
            let terminal = if submerged { -4.0 } else { -TERMINAL_VELOCITY };
            if self.player.body.velocity.y < terminal {
                self.player.body.velocity.y = terminal;
            }
            if jump {
                if submerged {
                    self.player.body.velocity.y = 3.2;
                } else if self.player.on_ground {
                    self.player.body.velocity.y = JUMP_SPEED;
                }
            }
        }

        let outcome = self.player.body.sweep(dt, &self.render_world);
        self.player.on_ground = outcome.on_ground;
        self.camera.position = self.player.body.position + Vec3::new(0.0, EYE_HEIGHT, 0.0);

        // Survival-only body bookkeeping: falls hurt, water catches them, a
        // head underwater starts the drowning clock. Creative is untouchable.
        if self.ui.game_mode == GameMode::Survival {
            self.vitals.observe(
                self.player.body.position.y,
                self.player.on_ground,
                self.is_submerged(),
            );
            self.vitals.tick(dt, self.is_head_submerged());
            if self.vitals.is_dead() {
                tracing::info!("player died");
                self.ui.push(Screen::Death);
            }
        }

        self.current_hit = lympha_phys::raycast(
            self.camera.position,
            self.camera.forward(),
            REACH,
            |pos| self.is_targetable(pos),
        );

        if let Some(delay_ms) = self.auto_dig_at_ms {
            if !self.auto_dig_done && self.started.elapsed().as_millis() as u64 >= delay_ms {
                self.auto_dig_done = true;
                if let Some(hit) =
                    lympha_phys::raycast(self.camera.position, Vec3::NEG_Y, 300.0, |pos| {
                        self.is_targetable(pos)
                    })
                {
                    tracing::info!(
                        x = hit.block.x,
                        y = hit.block.y,
                        z = hit.block.z,
                        "auto dig: sending"
                    );
                    let _ = self
                        .to_server
                        .send(ClientMessage::SetBlock { pos: hit.block, block: 0 });
                } else {
                    tracing::warn!("auto dig: no block below spawn");
                }
            }
        }
    }

    /// Advance the loose drops and collect whatever reached the player.
    fn update_drops(&mut self, dt: f32) {
        // Field-disjoint borrows: the inventory is read by the magnet, the
        // drops are advanced, the world is read for collisions.
        let wants = |block: u16| {
            self.ui.game_mode.uses_inventory() && self.ui.inventory.has_room(block)
        };
        let player = self.player.body.position;
        let collected = self
            .drops
            .update(dt, &self.render_world, player, wants);
        for (block, count) in collected {
            let left = self.ui.inventory.add(block, count);
            if left > 0 {
                // The inventory filled up between the magnet check and now;
                // toss the remainder back out rather than destroying it.
                self.drops.spawn(
                    block,
                    left,
                    player + Vec3::new(0.0, 0.6, 0.0),
                    Vec3::new(0.0, 1.5, 0.0),
                );
            }
        }
    }

    /// Advance the mobs, roll new spawns, and apply whatever they did to the
    /// player.
    fn update_mobs(&mut self, dt: f32) {
        self.mob_spawn_timer -= dt;
        if self.mob_spawn_timer <= 0.0 {
            self.mob_spawn_timer = 2.0;
            self.try_spawn_mobs();
        }
        let targetable = self.ui.game_mode == GameMode::Survival && !self.vitals.is_dead();
        let player = self.player.body.position;
        let tick = self.mobs.update(dt, &self.render_world, player, targetable);
        if tick.damage > 0.0 {
            self.vitals.damage(tick.damage);
            if self.vitals.is_dead() {
                tracing::info!("player died to a mob");
                self.ui.push(Screen::Death);
            }
        }
        // Dawn clears the hostiles; anything left behind by a flying player
        // stops being simulated.
        let night = lympha_world::daylight::compute(self.day_fraction).is_night;
        if !night {
            self.mobs.despawn_kind(MobKind::Hostile);
        }
        self.mobs.despawn_far(player, 64.0);
    }

    /// A few spawn attempts per cadence tick: passive critters on open grass
    /// by day, hostile husks on any dry surface at night. Biome rules are
    /// approximated by the ground block (grass) and the sky state (night);
    /// caves are left for a later pass.
    fn try_spawn_mobs(&mut self) {
        let night = lympha_world::daylight::compute(self.day_fraction).is_night;
        let grass = self.registry.by_name("grass").map_or(u16::MAX, |id| id.0);
        let player = self.player.body.position;
        for _ in 0..4 {
            self.spawn_rng = self
                .spawn_rng
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add(0xB7);
            let angle = ((self.spawn_rng >> 32) as f32 / (1u64 << 32) as f32)
                * std::f32::consts::TAU;
            let radius = 14.0 + ((self.spawn_rng >> 48) as f32 / 65536.0) * 30.0;
            let x = player.x + angle.sin() * radius;
            let z = player.z + angle.cos() * radius;
            let Some((ground_y, ground_block)) = self.find_spawn_ground(x, z) else {
                continue;
            };
            let kind = if !night && ground_block == grass {
                MobKind::Passive
            } else if night {
                MobKind::Hostile
            } else {
                continue;
            };
            if !self.mobs.can_spawn(kind) {
                continue;
            }
            let y = ground_y as f32 + 1.01;
            self.mobs.spawn(kind, Vec3::new(x, y, z));
            tracing::debug!(kind = ?kind, x, z, "mob spawned");
        }
    }

    /// Scan a column top down for the first standable spot: solid ground with
    /// two blocks of air above, and not the sea. Unloaded columns read as air
    /// everywhere and return `None`, which keeps spawns inside the loaded
    /// window for free.
    fn find_spawn_ground(&self, x: f32, z: f32) -> Option<(i32, u16)> {
        let bx = x.floor() as i32;
        let bz = z.floor() as i32;
        let top = (self.player.body.position.y as i32 + 24)
            .min(self.world_height_blocks as i32 - 2);
        let bottom = (self.player.body.position.y as i32 - 32).max(1);
        let mut y = top;
        while y >= bottom {
            let here = self.render_world.block_at(BlockPos::new(bx, y, bz));
            if here != 0 {
                if here != self.water_id {
                    let above = self.render_world.block_at(BlockPos::new(bx, y + 1, bz));
                    let headroom = self.render_world.block_at(BlockPos::new(bx, y + 2, bz));
                    if above == 0 && headroom == 0 {
                        return Some((y, here));
                    }
                }
                // The first solid layer from the top is the surface; if it is
                // not standable (water, a dense canopy), the column is passed.
                return None;
            }
            y -= 1;
        }
        None
    }

    /// Swing at a mob if the crosshair ray reaches one before any block.
    /// Returns whether the swing connected, so the click is not also spent on
    /// digging whatever stands behind it.
    fn attack_mob(&mut self) -> bool {
        if self.vitals.is_dead() {
            return true;
        }
        let origin = self.camera.position;
        let dir = self.camera.forward();
        let mut cap: f32 = 3.2;
        // Walls count: the block the crosshair rests on bounds the swing, so
        // a mob behind it cannot be hit through the stone.
        if let Some(hit) = self.current_hit {
            let min = Vec3::new(hit.block.x as f32, hit.block.y as f32, hit.block.z as f32);
            if let Some(t) = lympha_phys::ray_box_entry(origin, dir, min, min + Vec3::splat(1.0)) {
                cap = cap.min(t);
            }
        }
        self.mobs.strike(origin, dir, cap, 4.0)
    }

    fn is_submerged(&self) -> bool {
        let feet = self.player.body.position;
        let head = feet + Vec3::new(0.0, EYE_HEIGHT, 0.0);
        let feet_block = BlockPos::new(
            feet.x.floor() as i32,
            feet.y.floor() as i32,
            feet.z.floor() as i32,
        );
        let head_block = BlockPos::new(
            head.x.floor() as i32,
            head.y.floor() as i32,
            head.z.floor() as i32,
        );
        self.render_world.block_at(feet_block) == self.water_id
            || self.render_world.block_at(head_block) == self.water_id
    }

    /// Whether the head's own block is water: the drowning clock runs on the
    /// head, while the feet decide whether the body is swimming.
    fn is_head_submerged(&self) -> bool {
        let head = self.player.body.position + Vec3::new(0.0, EYE_HEIGHT, 0.0);
        let head_block = BlockPos::new(
            head.x.floor() as i32,
            head.y.floor() as i32,
            head.z.floor() as i32,
        );
        self.render_world.block_at(head_block) == self.water_id
    }

    fn is_targetable(&self, pos: BlockPos) -> bool {
        let block = self.render_world.block_at(pos);
        block != 0 && block != self.water_id
    }

    fn stream_chunks(&mut self) {
        // With no world open there is nothing to stream, and asking anyway would
        // fill the server's queue with requests it is right to ignore.
        if !self.ui.in_world {
            return;
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.set_shadows(self.settings.shadows, self.settings.soft_shadows);
            let radius = self.settings.render_distance;
            self.render_world.rt_update(&self.camera, radius, renderer);
        }
        self.render_world.request_missing_chunks(
            &self.camera,
            self.settings.render_distance,
            CHUNK_REQUEST_BUDGET,
            &self.to_server,
        );
        let mesh_jobs = (self.render_world.dirty_count() / 4).clamp(4, 32);
        self.render_world
            .schedule_meshes(self.camera.position, mesh_jobs);
        for (pos, mesh) in self.render_world.drain_mesh_results() {
            if let Some(renderer) = &mut self.renderer {
                renderer.upload_section(pos, &mesh);
            }
        }
        if self.last_unload.elapsed() >= UNLOAD_INTERVAL {
            self.last_unload = Instant::now();
            for pos in self
                .render_world
                .unload_distant(&self.camera, self.settings.render_distance)
            {
                if let Some(renderer) = &mut self.renderer {
                    renderer.remove_column(pos);
                }
            }
        }
    }

    fn recenter_cursor(&self, window: &Window) {
        let size = window.inner_size();
        let _ = window.set_cursor_position(PhysicalPosition::new(
            (size.width / 2) as f64,
            (size.height / 2) as f64,
        ));
    }

    fn set_captured(&mut self, captured: bool) {
        if captured == self.captured {
            return;
        }
        tracing::info!(captured, "mouse capture changed");
        self.captured = captured;
        if !captured {
            // Keys held while a menu opens must not stay pressed underneath it.
            self.keys.clear();
        }
        let Some(window) = &self.window else {
            return;
        };
        let mode = if captured {
            CursorGrabMode::Confined
        } else {
            CursorGrabMode::None
        };
        if let Err(error) = window.set_cursor_grab(mode) {
            tracing::warn!(%error, "failed to set cursor grab");
        }
        // РљСѓСЂСЃРѕСЂ РѕСЃС‚Р°С‘С‚СЃСЏ РІРёРґРёРјС‹Рј: РІ winit 0.30 Confined+Hidden Р·Р°Р¶РёРјР°РµС‚ РєСѓСЂСЃРѕСЂ
        // РІ РїРёРєСЃРµР»СЊ 1x1 РІ С†РµРЅС‚СЂРµ, РёР·-Р·Р° С‡РµРіРѕ CursorMoved РїРµСЂРµСЃС‚Р°С‘С‚ РїСЂРёС…РѕРґРёС‚СЊ.
        // Р¦РµРЅС‚СЂРёСЂРѕРІР°РЅРёРµ РІС‹РїРѕР»РЅСЏРµС‚СЃСЏ РІСЂСѓС‡РЅСѓСЋ РЅР° РєР°Р¶РґРѕРµ СЃРѕР±С‹С‚РёРµ РјС‹С€Рё.
        if captured {
            self.recenter_cursor(window);
        }
    }

    fn update_title(&mut self, window: &Window) {
        if self.stats_window.elapsed() < Duration::from_millis(500) {
            return;
        }
        let elapsed = self.stats_window.elapsed().as_secs_f32();
        self.fps = self.frames as f32 / elapsed;
        self.frames = 0;
        self.stats_window = Instant::now();
        window.set_title(&format!(
            "{} | {:5.1} fps | {:4.1} tps | tick {} | rtt {:.2} ms",
            self.base_title,
            self.fps,
            self.tps,
            self.tick,
            self.rtt.as_secs_f64() * 1000.0,
        ));
    }

    fn log_stats(&mut self) {
        if self.stats_log.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.stats_log = Instant::now();
        tracing::info!(
            fps = format!("{:.1}", self.fps),
            tps = format!("{:.1}", self.tps),
            render_distance = self.settings.render_distance,
            chunks = self.render_world.column_count(),
            pending = self.render_world.pending_count(),
            dirty = self.render_world.dirty_count(),
            sections = self.renderer.as_ref().map_or(0, |r| r.section_count()),
            drawn = self.renderer.as_ref().map_or(0, |r| r.drawn_sections()),
            position = ?self.camera.position,
            yaw_deg = format!("{:.1}", self.camera.yaw.to_degrees()),
            pitch_deg = format!("{:.1}", self.camera.pitch.to_degrees()),
            "client stats"
        );
    }

    fn shutdown(&mut self, event_loop: &ActiveEventLoop) {
        tracing::info!("client requested shutdown");
        let _ = self.to_server.send(ClientMessage::Shutdown);
        event_loop.exit();
    }
}

impl ApplicationHandler for Client {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title(&self.base_title)
            .with_inner_size(PhysicalSize::new(
                self.window_size.0,
                self.window_size.1,
            ));
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .expect("failed to create window"),
        );
        let renderer = Renderer::new(
            window.clone(),
            window.inner_size().width,
            window.inner_size().height,
            self.settings.vsync,
            self.atlas_rgba.clone(),
        )
        .expect("failed to initialize renderer");
        let ui_layer = UiLayer::new(&renderer.device, renderer.surface_format());
        let static_window: &'static Window = Box::leak(Box::new(window.clone()));
        let egui_state = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            static_window,
            None,
            None,
            None,
        );
        self.ui.theme.apply(&self.egui_ctx);
        self.icons = self
            .atlas_rgba
            .as_deref()
            .and_then(|rgba| ui::BlockIcons::new(&self.egui_ctx, rgba));
        tracing::info!(icons = self.icons.is_some(), "client window, renderer and ui ready");
        self.window = Some(window);
        self.renderer = Some(renderer);
        self.ui_layer = Some(ui_layer);
        self.egui_state = Some(egui_state);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let mut egui_consumed = false;
        if let (Some(window), Some(state)) = (self.window.clone(), self.egui_state.as_mut()) {
            let response = state.on_window_event(&window, &event);
            egui_consumed = response.consumed;
        }
        if let WindowEvent::MouseInput { state: ElementState::Pressed, .. } = &event {
            tracing::debug!(
                captured = self.captured,
                egui_consumed,
                "mouse press received"
            );
        }
        match event {
            WindowEvent::CloseRequested => self.shutdown(event_loop),
            WindowEvent::Focused(false) => {
                self.keys.clear();
                if self.ui.is_gameplay() {
                    self.ui.push(Screen::Pause);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => match event.state {
                ElementState::Pressed => {
                    // Esc is forwarded from gameplay and from open chat. While a
                    // screen is open the modal consumes Esc itself, and handling
                    // it here too would close two levels at once.
                    if event.logical_key == Key::Named(NamedKey::Escape) {
                        if self.ui.is_gameplay() {
                            self.ui.on_escape();
                        }
                    } else if self.ui.chat.open {
                        // The text field has the keyboard, so the history keys
                        // have to be read before egui swallows them.
                        match event.physical_key {
                            PhysicalKey::Code(KeyCode::ArrowUp) => self.ui.chat.recall(true),
                            PhysicalKey::Code(KeyCode::ArrowDown) => self.ui.chat.recall(false),
                            _ => {}
                        }
                    } else if self.ui.world_has_input()
                        && matches!(
                            event.physical_key,
                            PhysicalKey::Code(KeyCode::KeyT) | PhysicalKey::Code(KeyCode::Slash)
                        )
                    {
                        // Slash opens chat with the slash already typed, which is
                        // how a command is started everywhere else.
                        let prefill =
                            if event.physical_key == PhysicalKey::Code(KeyCode::Slash) {
                                "/"
                            } else {
                                ""
                            };
                        self.ui.chat.open_with(prefill);
                        self.keys.clear();
                    } else if !egui_consumed {
                        let hotbar_slot = match event.physical_key {
                            PhysicalKey::Code(KeyCode::Digit1) => Some(0),
                            PhysicalKey::Code(KeyCode::Digit2) => Some(1),
                            PhysicalKey::Code(KeyCode::Digit3) => Some(2),
                            PhysicalKey::Code(KeyCode::Digit4) => Some(3),
                            PhysicalKey::Code(KeyCode::Digit5) => Some(4),
                            PhysicalKey::Code(KeyCode::Digit6) => Some(5),
                            PhysicalKey::Code(KeyCode::Digit7) => Some(6),
                            PhysicalKey::Code(KeyCode::Digit8) => Some(7),
                            PhysicalKey::Code(KeyCode::Digit9) => Some(8),
                            _ => None,
                        };
                        if let Some(slot) = hotbar_slot {
                            self.ui.inventory.select(slot);
                        } else {
                            match event.physical_key {
                                PhysicalKey::Code(KeyCode::KeyE) => {
                                    self.ui.toggle(Screen::Inventory);
                                }
                                PhysicalKey::Code(KeyCode::F3) => {
                                    self.ui.show_debug = !self.ui.show_debug;
                                }
                                // Movement keys reach the world only when nothing
                                // else has the keyboard, or the player walks
                                // around behind a menu or while typing.
                                _ if self.ui.world_has_input() => {
                                    self.keys.insert(event.physical_key);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                ElementState::Released => {
                    self.keys.remove(&event.physical_key);
                }
            },
            WindowEvent::MouseInput { button, state: ElementState::Pressed, .. } => {
                if self.captured {
                    let Some(hit) = self.current_hit else {
                        return;
                    };
                    match button {
                        // A swing that connects spends the click; otherwise
                        // the left button digs.
                        MouseButton::Left => {
                            if !self.attack_mob() {
                                self.break_block(hit.block);
                            }
                        }
                        MouseButton::Right => self.place_block(hit.adjacent),
                        _ => {}
                    }
                } else if !egui_consumed && self.ui.is_gameplay() {
                    self.set_captured(true);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.captured {
                    let steps = match delta {
                        winit::event::MouseScrollDelta::LineDelta(_, y) => -y,
                        winit::event::MouseScrollDelta::PixelDelta(pos) => {
                            -(pos.y as f32) / 40.0
                        }
                    };
                    let steps = steps.round() as i32;
                    if steps != 0 {
                        self.ui.inventory.cycle(steps);
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.captured {
                    if let Some(window) = &self.window {
                        let size = window.inner_size();
                        let center_x = (size.width / 2) as f64;
                        let center_y = (size.height / 2) as f64;
                        let dx = position.x - center_x;
                        let dy = position.y - center_y;
                        if dx.abs() > 0.5 || dy.abs() > 0.5 {
                            self.cursor_delta.0 += dx;
                            self.cursor_delta.1 += dy;
                            self.recenter_cursor(window);
                        }
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                if self.auto_close.is_some_and(|deadline| Instant::now() >= deadline) {
                    self.shutdown(event_loop);
                    return;
                }
                let dt = self.last_frame.elapsed().as_secs_f32().clamp(0.0, 0.1);
                self.last_frame = Instant::now();
                self.drain_server_messages();
                // With no world open there is nothing to walk on; simulating the
                // player anyway would have them falling through empty space for
                // as long as the menu is up.
                if self.ui.in_world {
                    self.update_player(dt);
                    self.update_drops(dt);
                    self.update_mobs(dt);
                }
                self.stream_chunks();

                let snapshot = StatsSnapshot {
                    fps: self.fps,
                    tps: self.tps,
                    tick: self.tick,
                    chunks: self.render_world.column_count(),
                    pending: self.render_world.pending_count(),
                    sections: self.renderer.as_ref().map_or(0, |r| r.section_count()),
                    drawn: self.renderer.as_ref().map_or(0, |r| r.drawn_sections()),
                    position: [
                        self.camera.position.x,
                        self.camera.position.y,
                        self.camera.position.z,
                    ],
                    yaw_degrees: self.camera.yaw.to_degrees(),
                    pitch_degrees: self.camera.pitch.to_degrees(),
                    seed: self.world_seed,
                    world_height: self.world_height_blocks,
                    day_fraction: self.day_fraction,
                };

                let Some(window) = self.window.clone() else {
                    return;
                };
                let Some(renderer) = &mut self.renderer else {
                    return;
                };
                let Some(ui_layer) = &mut self.ui_layer else {
                    return;
                };
                let Some(egui_state) = &mut self.egui_state else {
                    return;
                };

                if renderer.section_count() != 0 {
                    renderer.set_vsync(self.settings.vsync);
                }

                let raw_input = egui_state.take_egui_input(&window);
                let ui_state = &mut self.ui;
                let icons = self.icons.as_ref();
                let registry = self.registry.as_ref();
                let loc = self.loc.as_ref();
                let to_server = &self.to_server;
                let vitals = &self.vitals;
                let settings = &mut self.settings;
                let mut full_output = self.egui_ctx.run_ui(raw_input, |ui| {
                    let cx = ui::UiContext {
                        loc,
                        registry,
                        icons,
                        stats: &snapshot,
                        to_server,
                        vitals: Some(vitals),
                    };
                    ui::draw(ui, &cx, ui_state, settings);
                });
                if self.captured {
                    full_output.platform_output.cursor_image =
                        Some(self.transparent_cursor.clone());
                }
                egui_state.handle_platform_output_with_event_loop(
                    &window,
                    event_loop,
                    full_output.platform_output,
                );
                let primitives = self
                    .egui_ctx
                    .tessellate(full_output.shapes, full_output.pixels_per_point);
                for (id, deltas) in &full_output.textures_delta.set {
                    for delta in deltas {
                        ui_layer.update_texture(&renderer.device, &renderer.queue, *id, delta);
                    }
                }
                for id in &full_output.textures_delta.free {
                    ui_layer.free_texture(*id);
                }
                full_output.textures_delta.clear();

                let screen = ScreenDescriptor {
                    size_in_pixels: [window.inner_size().width, window.inner_size().height],
                    pixels_per_point: full_output.pixels_per_point,
                };
                let ui_frame = UiFrame {
                    layer: ui_layer,
                    prims: &primitives,
                    screen,
                };
                let highlight = self
                    .current_hit
                    .map(|hit| [hit.block.x as f32, hit.block.y as f32, hit.block.z as f32]);
                // Rebuild the drop cubes for this frame; a few hundred
                // vertices at most.
                {
                    let (mut verts, mut inds) = self.render_world.drop_mesh(&self.drops);
                    let (mob_verts, mob_inds) = self.render_world.mob_mesh(&self.mobs);
                    verts.extend(mob_verts);
                    inds.extend(mob_inds);
                    renderer.upload_entities(&verts, &inds);
                }
                let daylight = lympha_world::daylight::compute(self.day_fraction);
                let eye_block = BlockPos::new(
                    self.camera.position.x.floor() as i32,
                    self.camera.position.y.floor() as i32,
                    self.camera.position.z.floor() as i32,
                );
                let underwater = self.render_world.block_at(eye_block) == self.water_id;
                let frame = lympha_render::FrameParams {
                    camera: &self.camera,
                    ui: Some(ui_frame),
                    highlight,
                    sky_horizon: daylight.sky,
                    sky_zenith: daylight.zenith,
                    sun_color: daylight.sun_color,
                    ambient_color: daylight.ambient_color,
                    sun_dir: [
                        daylight.sun_dir.x,
                        daylight.sun_dir.y,
                        daylight.sun_dir.z,
                    ],
                    light_intensity: daylight.intensity,
                    ambient: daylight.ambient,
                    underwater,
                    exposure: self.settings.exposure,
                    lantern: self.settings.lantern,
                    bloom: if self.settings.bloom { 0.55 } else { 0.0 },
                    reflections: self.settings.reflections,
                    shadow_spread: self.settings.shadow_softness,
                    shadow_distance: self.settings.shadow_distance as f32,
                    view_distance: (self.settings.render_distance
                        * lympha_world::SECTION_SIZE as i32)
                        as f32,
                };
                if let Err(error) = renderer.render(frame) {
                    tracing::error!(%error, "render failed");
                }

                // The mouse follows the screen stack, and chat takes it back
                // even though the world is still visible behind the input line.
                let wants_capture = self.ui.world_has_input();
                self.set_captured(wants_capture);

                // A line typed into chat is run here rather than while drawing:
                // the command context borrows fields of the very state the
                // drawing code holds mutably.
                if let Some(line) = self.ui.pending_chat.take() {
                    // The context borrows only locals, so the state it reports on
                    // is still free to be written to while the command runs.
                    let registry = Arc::clone(&self.registry);
                    let world_name = self.ui.world_name.clone();
                    let context = ui::commands::CommandContext {
                        registry: &registry,
                        game_mode: self.ui.game_mode,
                        world_name: &world_name,
                        seed: self.world_seed,
                        position: snapshot.position,
                        day_fraction: self.day_fraction,
                        fps: self.fps,
                        tps: self.tps,
                        in_world: self.ui.in_world,
                    };
                    for action in self.ui.run_chat_line(&line, &context) {
                        self.ui.request(action);
                    }
                }

                for action in self.ui.take_actions() {
                    if !self.apply_action(action) {
                        self.shutdown(event_loop);
                        return;
                    }
                }

                // The world list is read from disk only when it may have moved.
                if self.ui.worlds_dirty {
                    self.ui.worlds_dirty = false;
                    self.ui.worlds = self.worlds.list();
                }
                // The server keeps the player's position so the world resumes
                // where it was left, but it only needs it now and then.
                if self.ui.in_world
                    && self.last_position_report.elapsed() >= Duration::from_secs(5)
                {
                    self.report_position();
                }

                self.frames += 1;
                self.update_title(&window);
                window.request_redraw();
                self.log_stats();
                if self.last_ping.elapsed() >= Duration::from_secs(1) {
                    self.last_ping = Instant::now();
                    let id = self.next_ping_id;
                    self.next_ping_id += 1;
                    let _ = self.to_server.send(ClientMessage::Ping {
                        id,
                        sent_at: self.started.elapsed(),
                    });
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}
