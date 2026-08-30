pub mod render_world;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender};
use egui_wgpu::ScreenDescriptor;
use glam::Vec3;
use lympha_core::config::EngineConfig;
use lympha_protocol::{ClientMessage, ServerMessage};
use lympha_render::camera::Camera;
use lympha_render::{Renderer, UiFrame, UiLayer};
use lympha_world::block::BlockRegistry;
use lympha_world::WorldHeight;
use render_world::RenderWorld;
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

const BASE_SENSITIVITY: f32 = 0.0022;
const CHUNK_REQUEST_BUDGET: usize = 8;
const MESH_JOBS_PER_FRAME: usize = 6;
const UNLOAD_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
struct Settings {
    captured: bool,
    render_distance: i32,
    fov: f32,
    vsync: bool,
    sensitivity: f32,
    speed: f32,
    boost: f32,
    tick_rate: u32,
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
    to_server: Sender<ClientMessage>,
    from_server: Receiver<ServerMessage>,
    started: Instant,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    ui_layer: Option<UiLayer>,
    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,
    transparent_cursor: egui::CustomCursorImage,
    camera: Camera,
    render_world: RenderWorld,
    keys: HashSet<PhysicalKey>,
    cursor_delta: (f64, f64),
    last_frame: Instant,
    frames: u32,
    stats_window: Instant,
    fps: f32,
    tps: f32,
    tick: u64,
    rtt: Duration,
    next_ping_id: u64,
    last_ping: Instant,
    last_unload: Instant,
    stats_log: Instant,
    auto_close: Option<Instant>,
}

impl Client {
    pub fn run(
        config: EngineConfig,
        to_server: Sender<ClientMessage>,
        from_server: Receiver<ServerMessage>,
    ) -> Result<()> {
        let event_loop =
            EventLoop::builder().build().context("failed to create event loop")?;
        event_loop.set_control_flow(ControlFlow::Poll);
        let mut client = Client::new(config, to_server, from_server);
        event_loop
            .run_app(&mut client)
            .context("event loop terminated with error")?;
        Ok(())
    }

    fn new(
        config: EngineConfig,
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
            sensitivity: 1.0,
            speed: 24.0,
            boost: 3.0,
            tick_rate: config.tick_rate,
        };
        Self {
            base_title: config.window.title.clone(),
            window_size: (config.window.width, config.window.height),
            world_seed: config.world.seed,
            world_height_blocks: height.blocks(),
            sent_tick_rate: settings.tick_rate,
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
            camera: Camera::default(),
            render_world: RenderWorld::new(height, Arc::new(BlockRegistry::builtin())),
            keys: HashSet::new(),
            cursor_delta: (0.0, 0.0),
            last_frame: Instant::now(),
            frames: 0,
            stats_window: Instant::now(),
            fps: 0.0,
            tps: 0.0,
            tick: 0,
            rtt: Duration::ZERO,
            next_ping_id: 0,
            last_ping: Instant::now(),
            last_unload: Instant::now(),
            stats_log: Instant::now(),
            auto_close,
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
                }
            }
        }
    }

    fn update_camera(&mut self, dt: f32) {
        let sensitivity = BASE_SENSITIVITY * self.settings.sensitivity;
        self.camera.yaw += (self.cursor_delta.0 as f32) * sensitivity;
        self.camera.pitch -= (self.cursor_delta.1 as f32) * sensitivity;
        self.camera.pitch = self.camera.pitch.clamp(-1.55, 1.55);
        self.cursor_delta = (0.0, 0.0);
        self.camera.fov_y_degrees = self.settings.fov;

        let mut movement = Vec3::ZERO;
        let forward = self.camera.forward().normalize_or_zero();
        let right = self.camera.right();
        let pressed =
            |keys: &HashSet<PhysicalKey>, code: KeyCode| keys.contains(&PhysicalKey::Code(code));
        if pressed(&self.keys, KeyCode::KeyW) {
            movement += forward;
        }
        if pressed(&self.keys, KeyCode::KeyS) {
            movement -= forward;
        }
        if pressed(&self.keys, KeyCode::KeyD) {
            movement += right;
        }
        if pressed(&self.keys, KeyCode::KeyA) {
            movement -= right;
        }
        if pressed(&self.keys, KeyCode::Space) {
            movement += Vec3::Y;
        }
        if pressed(&self.keys, KeyCode::ShiftLeft) || pressed(&self.keys, KeyCode::ShiftRight) {
            movement -= Vec3::Y;
        }
        if movement.length_squared() > 0.0 {
            let boost = if pressed(&self.keys, KeyCode::ControlLeft) {
                self.settings.boost
            } else {
                1.0
            };
            self.camera.position += movement.normalize() * self.settings.speed * boost * dt;
        }
    }

    fn stream_chunks(&mut self) {
        self.render_world.request_missing_chunks(
            &self.camera,
            self.settings.render_distance,
            CHUNK_REQUEST_BUDGET,
            &self.to_server,
        );
        self.render_world
            .schedule_meshes(self.camera.position, MESH_JOBS_PER_FRAME);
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
        // Курсор остаётся видимым: в winit 0.30 Confined+Hidden зажимает курсор
        // в пиксель 1x1 в центре, из-за чего CursorMoved перестаёт приходить.
        // Центрирование выполняется вручную на каждое событие мыши.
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
        settings: &mut Settings,
        stats: &StatsSnapshot,
        sent_tick_rate: &mut u32,
        to_server: &Sender<ClientMessage>,
    ) {
        egui::Window::new("Lympha — Настройки")
            .anchor(egui::Align2::LEFT_TOP, [16.0, 16.0])
            .default_width(320.0)
            .show(ctx, |ui| {
                let play = !settings.captured;
                let button = if play {
                    egui::Button::new("▶  Играть (захват мыши)")
                } else {
                    egui::Button::new("⏸  Освободить мышь (настройки)")
                };
                if ui.add_sized([ui.available_width(), 34.0], button).clicked() {
                    settings.captured = play;
                }
                ui.add_space(4.0);

                egui::CollapsingHeader::new("Графика")
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Slider::new(&mut settings.render_distance, 2..=16)
                                .text("Прорисовка, чанки"),
                        );
                        ui.add(
                            egui::Slider::new(&mut settings.fov, 30.0..=110.0)
                                .text("Поле зрения, °"),
                        );
                        ui.checkbox(&mut settings.vsync, "VSync");
                    });

                egui::CollapsingHeader::new("Управление")
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Slider::new(&mut settings.sensitivity, 0.2..=5.0)
                                .text("Чувствительность мыши"),
                        );
                        ui.add(
                            egui::Slider::new(&mut settings.speed, 4.0..=100.0)
                                .text("Скорость, блоков/с"),
                        );
                        ui.add(
                            egui::Slider::new(&mut settings.boost, 1.0..=10.0)
                                .text("Ускорение (Ctrl)"),
                        );
                    });

                egui::CollapsingHeader::new("Мир и сервер")
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::Grid::new("world_info")
                            .num_columns(2)
                            .show(ui, |ui| {
                                ui.label("Seed");
                                ui.label(format!("{}", stats.seed));
                                ui.end_row();
                                ui.label("Высота мира");
                                ui.label(format!("{} блоков", stats.world_height));
                                ui.end_row();
                            });
                        let response = ui.add(
                            egui::Slider::new(&mut settings.tick_rate, 1..=120)
                                .text("Тикрейт сервера"),
                        );
                        let committed = response.drag_stopped()
                            || (response.changed() && !response.dragged());
                        if committed && settings.tick_rate != *sent_tick_rate {
                            *sent_tick_rate = settings.tick_rate;
                            let _ = to_server.send(ClientMessage::SetTickRate {
                                tps: settings.tick_rate,
                            });
                        }
                    });

                egui::CollapsingHeader::new("Статистика").show(ui, |ui| {
                    egui::Grid::new("stats_grid")
                        .num_columns(2)
                        .show(ui, |ui| {
                            ui.monospace("FPS");
                            ui.monospace(format!("{:.0}", stats.fps));
                            ui.end_row();
                            ui.monospace("TPS");
                            ui.monospace(format!("{:.1}", stats.tps));
                            ui.end_row();
                            ui.monospace("Тик");
                            ui.monospace(format!("{}", stats.tick));
                            ui.end_row();
                            ui.monospace("Колонок");
                            ui.monospace(format!("{}", stats.chunks));
                            ui.end_row();
                            ui.monospace("Секций (мешей)");
                            ui.monospace(format!("{} (видно {})", stats.sections, stats.drawn));
                            ui.end_row();
                            ui.monospace("Позиция");
                            ui.monospace(format!(
                                "{:.0}, {:.0}, {:.0}",
                                stats.position[0], stats.position[1], stats.position[2]
                            ));
                            ui.end_row();
                            ui.monospace("Взгляд");
                            ui.monospace(format!(
                                "yaw {:.1}°  pitch {:.1}°",
                                stats.yaw_degrees, stats.pitch_degrees
                            ));
                            ui.end_row();
                        });
                });

                ui.add_space(4.0);
                ui.label(egui::RichText::new("ESC — освободить мышь / выход").weak());
            });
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
                    } else if !egui_consumed {
                        self.keys.insert(event.physical_key);
                    }
                }
                ElementState::Released => {
                    self.keys.remove(&event.physical_key);
                }
            },
            WindowEvent::MouseInput { state: ElementState::Pressed, .. } => {
                if !self.settings.captured && !egui_consumed {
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
                self.update_camera(dt);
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
                        &mut self.settings,
                        &snapshot,
                        &mut self.sent_tick_rate,
                        &self.to_server,
                    );
                });
                if self.settings.captured {
                    // Прозрачный bitmap-курсор: скрывает курсор, не активируя
                    // флаг HIDDEN (который в winit 0.30 зажимает мышь в центр).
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
                let mut ui_frame = UiFrame {
                    layer: ui_layer,
                    prims: &primitives,
                    screen,
                };
                if let Err(error) = renderer.render(&self.camera, Some(ui_frame)) {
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
