pub mod render_world;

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
const HOTBAR: [&str; 9] = [
    "stone",
    "dirt",
    "grass",
    "sand",
    "snow",
    "slab_stone",
    "fence_wood",
    "tall_grass",
    "glowstone",
];
const PLAYER_SPAWN: Vec3 = Vec3::new(8.5, 200.0, 8.5);

#[derive(Debug, Clone)]
struct Settings {
    captured: bool,
    render_distance: i32,
    fov: f32,
    vsync: bool,
    shadows: bool,
    sensitivity: f32,
    walk_speed: f32,
    fly_speed: f32,
    boost: f32,
    flying: bool,
    tick_rate: u32,
    hotbar_index: usize,
}

struct Player {
    body: lympha_phys::KinematicBody,
    on_ground: bool,
}

#[derive(Debug, Clone, Copy)]
struct StatsSnapshot {
    fps: f32,
    tps: f32,
    tick: u64,
    chunks: usize,
    pending: usize,
    sections: usize,
    drawn: usize,
    position: [f32; 3],
    yaw_degrees: f32,
    pitch_degrees: f32,
    seed: u64,
    world_height: u32,
}

pub struct Client {
    base_title: String,
    window_size: (u32, u32),
    world_seed: u64,
    world_height_blocks: u32,
    settings: Settings,
    sent_tick_rate: u32,
    hotbar_ids: [u16; HOTBAR.len()],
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
        let settings = Settings {
            captured: false,
            render_distance: config.render_distance.clamp(2, 16) as i32,
            fov: 70.0,
            vsync: config.window.vsync,
            shadows: true,
            sensitivity: 1.0,
            walk_speed: 4.3,
            fly_speed: 24.0,
            boost: 3.0,
            flying: false,
            tick_rate: config.tick_rate,
            hotbar_index: 0,
        };
        let hotbar_ids = {
            let mut ids = [0u16; HOTBAR.len()];
            for (slot, name) in HOTBAR.iter().enumerate() {
                ids[slot] = registry.by_name(name).map_or(0, |id| id.0);
            }
            ids
        };
        let water_id = registry.by_name("water").map_or(u16::MAX, |id| id.0);
        let auto_dig_at_ms = std::env::var("LYMPHA_AUTO_DIG_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok());
        Self {
            base_title: config.window.title.clone(),
            window_size: (config.window.width, config.window.height),
            world_seed: config.world.seed,
            world_height_blocks: height.blocks(),
            sent_tick_rate: settings.tick_rate,
            hotbar_ids,
            water_id,
            settings,
            to_server,
            from_server,
            started: Instant::now(),
            window: None,
            renderer: None,
            ui_layer: None,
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
        }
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
                ServerMessage::BlockUpdate { pos, block } => {
                    tracing::info!(x = pos.x, y = pos.y, z = pos.z, block, "block update applied");
                    self.render_world.set_block(pos, block);
                    if let Some(renderer) = &mut self.renderer {
                        let opaque = self.render_world.is_opaque_voxel(pos) as u8;
                        renderer.write_voxels([pos.x, pos.y, pos.z], [1, 1, 1], &[opaque]);
                    }
                }
                ServerMessage::TimeOfDay { fraction } => {
                    self.day_fraction = fraction;
                }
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
        if self.settings.flying {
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

    fn is_targetable(&self, pos: BlockPos) -> bool {
        let block = self.render_world.block_at(pos);
        block != 0 && block != self.water_id
    }

    fn stream_chunks(&mut self) {
        if let Some(renderer) = &mut self.renderer {
            renderer.set_shadows(self.settings.shadows);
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
        if captured == self.settings.captured {
            return;
        }
        tracing::info!(captured, "mouse capture changed");
        self.settings.captured = captured;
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

    fn show_ui(
        ctx: &egui::Context,
        loc: &Localization,
        settings: &mut Settings,
        stats: &StatsSnapshot,
        sent_tick_rate: &mut u32,
        to_server: &Sender<ClientMessage>,
    ) {
        egui::Window::new(loc.t("ui.settings_title"))
            .anchor(egui::Align2::LEFT_TOP, [16.0, 16.0])
            .default_width(320.0)
            .show(ctx, |ui| {
                let play = !settings.captured;
                let button = if play {
                    egui::Button::new(loc.t("ui.play"))
                } else {
                    egui::Button::new(loc.t("ui.release_mouse"))
                };
                if ui.add_sized([ui.available_width(), 34.0], button).clicked() {
                    settings.captured = play;
                }
                ui.add_space(4.0);

                egui::CollapsingHeader::new(loc.t("ui.section_graphics"))
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Slider::new(&mut settings.render_distance, 2..=16)
                                .text(loc.t("ui.render_distance")),
                        );
                        ui.add(
                            egui::Slider::new(&mut settings.fov, 30.0..=110.0)
                                .text(loc.t("ui.fov")),
                        );
                        ui.checkbox(&mut settings.vsync, loc.t("ui.vsync"));
                        ui.checkbox(&mut settings.shadows, loc.t("ui.shadows"));
                    });

                egui::CollapsingHeader::new(loc.t("ui.section_controls"))
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Slider::new(&mut settings.sensitivity, 0.2..=5.0)
                                .text(loc.t("ui.sensitivity")),
                        );
                        ui.add(
                            egui::Slider::new(&mut settings.walk_speed, 1.0..=20.0)
                                .text(loc.t("ui.walk_speed")),
                        );
                        ui.add(
                            egui::Slider::new(&mut settings.fly_speed, 4.0..=100.0)
                                .text(loc.t("ui.fly_speed")),
                        );
                        ui.add(
                            egui::Slider::new(&mut settings.boost, 1.0..=10.0)
                                .text(loc.t("ui.boost")),
                        );
                        ui.checkbox(&mut settings.flying, loc.t("ui.flight"));
                    });

                egui::CollapsingHeader::new(loc.t("ui.section_world"))
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::Grid::new("world_info")
                            .num_columns(2)
                            .show(ui, |ui| {
                                ui.label(loc.t("ui.seed"));
                                ui.label(format!("{}", stats.seed));
                                ui.end_row();
                                ui.label(loc.t("ui.world_height"));
                                ui.label(format!(
                                    "{} {}",
                                    stats.world_height,
                                    loc.t("ui.world_blocks_suffix")
                                ));
                                ui.end_row();
                            });
                        let response = ui.add(
                            egui::Slider::new(&mut settings.tick_rate, 1..=120)
                                .text(loc.t("ui.tick_rate")),
                        );
                        let committed =
                            response.drag_stopped() || (response.changed() && !response.dragged());
                        if committed && settings.tick_rate != *sent_tick_rate {
                            *sent_tick_rate = settings.tick_rate;
                            let _ = to_server.send(ClientMessage::SetTickRate {
                                tps: settings.tick_rate,
                            });
                        }
                    });

                egui::CollapsingHeader::new(loc.t("ui.section_stats")).show(ui, |ui| {
                    egui::Grid::new("stats_grid")
                        .num_columns(2)
                        .show(ui, |ui| {
                            ui.monospace(loc.t("ui.stat_fps"));
                            ui.monospace(format!("{:.0}", stats.fps));
                            ui.end_row();
                            ui.monospace(loc.t("ui.stat_tps"));
                            ui.monospace(format!("{:.1}", stats.tps));
                            ui.end_row();
                            ui.monospace(loc.t("ui.stat_tick"));
                            ui.monospace(format!("{}", stats.tick));
                            ui.end_row();
                            ui.monospace(loc.t("ui.stat_chunks"));
                            ui.monospace(format!(
                                "{} ({} {})",
                                stats.chunks,
                                stats.pending,
                                loc.t("ui.stat_pending_suffix")
                            ));
                            ui.end_row();
                            ui.monospace(loc.t("ui.stat_sections"));
                            ui.monospace(format!(
                                "{} ({} {})",
                                stats.sections,
                                loc.t("ui.stat_visible_prefix"),
                                stats.drawn
                            ));
                            ui.end_row();
                            ui.monospace(loc.t("ui.stat_position"));
                            ui.monospace(format!(
                                "{:.0}, {:.0}, {:.0}",
                                stats.position[0], stats.position[1], stats.position[2]
                            ));
                            ui.end_row();
                            ui.monospace(loc.t("ui.stat_look"));
                            ui.monospace(format!(
                                "yaw {:.1}\u{00b0}  pitch {:.1}\u{00b0}",
                                stats.yaw_degrees, stats.pitch_degrees
                            ));
                            ui.end_row();
                        });
                });

                ui.add_space(4.0);
                ui.label(egui::RichText::new(loc.t("ui.esc_hint")).weak());
            });

            egui::Area::new(egui::Id::new("hotbar"))
                .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -16.0])
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        for (slot, name) in HOTBAR.iter().enumerate() {
                            let selected = slot == settings.hotbar_index;
                            let label =
                                format!("{}\n{}", slot + 1, loc.t(&format!("blocks.{name}")));
                            let mut button = egui::Button::new(egui::RichText::new(label).small());
                            if selected {
                                button = button.fill(egui::Color32::from_rgb(96, 160, 90));
                            }
                            if ui.add_sized([74.0, 44.0], button).clicked() {
                                settings.hotbar_index = slot;
                            }
                        }
                    });
                });

            if settings.captured {
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Middle,
                    egui::Id::new("crosshair"),
                ));
                let center = ctx
                    .input(|input| input.raw.screen_rect.map(|rect| rect.center()))
                    .unwrap_or(egui::Pos2::ZERO);
                let size = 8.0;
                let stroke = egui::Stroke::new(
                    1.5,
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 210),
                );
                painter.line_segment(
                    [center - egui::vec2(size, 0.0), center + egui::vec2(size, 0.0)],
                    stroke,
                );
                painter.line_segment(
                    [center - egui::vec2(0.0, size), center + egui::vec2(0.0, size)],
                    stroke,
                );
            }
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
        tracing::info!("client window, renderer and ui ready");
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
                captured = self.settings.captured,
                egui_consumed,
                "mouse press received"
            );
        }
        match event {
            WindowEvent::CloseRequested => self.shutdown(event_loop),
            WindowEvent::Focused(false) => {
                self.set_captured(false);
                self.keys.clear();
            }
            WindowEvent::KeyboardInput { event, .. } => match event.state {
                ElementState::Pressed => {
                    if event.logical_key == Key::Named(NamedKey::Escape) {
                        if self.settings.captured {
                            self.set_captured(false);
                        } else {
                            self.shutdown(event_loop);
                        }
                    } else {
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
                            self.settings.hotbar_index = slot;
                        } else if !egui_consumed {
                            self.keys.insert(event.physical_key);
                        }
                    }
                }
                ElementState::Released => {
                    self.keys.remove(&event.physical_key);
                }
            },
            WindowEvent::MouseInput { button, state: ElementState::Pressed, .. } => {
                if self.settings.captured {
                    let Some(hit) = self.current_hit else {
                        return;
                    };
                    match button {
                        MouseButton::Left => {
                            let _ = self.to_server.send(ClientMessage::SetBlock {
                                pos: hit.block,
                                block: 0,
                            });
                        }
                        MouseButton::Right => {
                            let block = self.hotbar_ids[self.settings.hotbar_index];
                            if block != 0 && !self.player.body.intersects_block(hit.adjacent) {
                                let _ = self.to_server.send(ClientMessage::SetBlock {
                                    pos: hit.adjacent,
                                    block,
                                });
                            }
                        }
                        _ => {}
                    }
                } else if !egui_consumed {
                    self.set_captured(true);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.settings.captured {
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
                self.update_player(dt);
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
                let mut full_output = self.egui_ctx.run_ui(raw_input, |ui| {
                    Self::show_ui(
                        ui.ctx(),
                        &self.loc,
                        &mut self.settings,
                        &snapshot,
                        &mut self.sent_tick_rate,
                        &self.to_server,
                    );
                });
                if self.settings.captured {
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
                    sky: daylight.sky,
                    sun_dir: [
                        daylight.sun_dir.x,
                        daylight.sun_dir.y,
                        daylight.sun_dir.z,
                    ],
                    light_intensity: daylight.intensity,
                    ambient: daylight.ambient,
                    underwater,
                };
                if let Err(error) = renderer.render(frame) {
                    tracing::error!(%error, "render failed");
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
