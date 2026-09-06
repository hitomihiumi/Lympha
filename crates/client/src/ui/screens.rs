//! The screens themselves.
//!
//! Every screen is a plain function: it reads [`UiContext`], writes into
//! [`UiState`]/[`Settings`] and draws itself out of [`widgets`]. None of them
//! owns state and none of them picks its own colours, so a new screen is a new
//! function here plus one arm in [`super::draw`].

use egui::{Context, Ui};

use super::inventory::{BACKPACK_COLUMNS, BACKPACK_SLOTS, DragPayload, HOTBAR_SLOTS, SlotRef};
use super::widgets::{self, Overlay, Slot};
use super::{Screen, Settings, UiAction, UiContext, UiState};

/// Cell size in the inventory grids.
const SLOT_SIZE: f32 = 46.0;
/// Cell size in the block palette; smaller, there are many of them.
const PALETTE_SLOT_SIZE: f32 = 38.0;
/// Cell size in the on-screen hotbar.
const HUD_SLOT_SIZE: f32 = 44.0;

// ------------------------------------------------------------------ main menu

/// Start screen. The world is already streaming behind it and serves as a backdrop.
pub fn main_menu(ui: &mut Ui, cx: &UiContext<'_>, state: &mut UiState) {
    let theme = state.theme;
    let mut play = false;
    let mut settings = false;
    let mut quit = false;

    widgets::fullscreen(ui, &theme, widgets::MENU_BUTTON_WIDTH + 40.0, |ui| {
        widgets::title(ui, &theme, cx.loc.t("menu.title"));
        widgets::hint(ui, &theme, cx.loc.t("menu.subtitle"));
        ui.add_space(26.0);
        play = widgets::menu_button_primary(ui, &theme, cx.loc.t("menu.play"));
        settings = widgets::menu_button(ui, cx.loc.t("menu.settings"));
        quit = widgets::menu_button_danger(ui, &theme, cx.loc.t("menu.quit"));
        ui.add_space(18.0);
        widgets::hint(
            ui,
            &theme,
            &format!("{} {}", cx.loc.t("ui.seed"), cx.stats.seed),
        );
    });

    if play {
        state.close_all();
    } else if settings {
        state.push(Screen::Settings);
    } else if quit {
        state.request(UiAction::Quit);
    }
}

// ---------------------------------------------------------------- pause (Esc)

/// Esc menu over a running game.
///
/// Esc and clicks on the backdrop are handled by the modal itself, so the client
/// only forwards Esc while no screen is open — otherwise it would close twice.
pub fn pause(ctx: &Context, cx: &UiContext<'_>, state: &mut UiState) {
    let theme = state.theme;
    let mut resume = false;
    let mut inventory = false;
    let mut settings = false;
    let mut to_main = false;

    let response = Overlay::new("lympha-pause")
        .width(widgets::MENU_BUTTON_WIDTH + 24.0)
        .show(ctx, &theme, |ui| {
            ui.vertical_centered(|ui| {
                widgets::title(ui, &theme, cx.loc.t("menu.paused"));
                ui.add_space(16.0);
                resume = widgets::menu_button_primary(ui, &theme, cx.loc.t("menu.resume"));
                inventory = widgets::menu_button(ui, cx.loc.t("menu.inventory"));
                settings = widgets::menu_button(ui, cx.loc.t("menu.settings"));
                to_main = widgets::menu_button_danger(ui, &theme, cx.loc.t("menu.to_main"));
                ui.add_space(8.0);
                widgets::hint(ui, &theme, cx.loc.t("menu.pause_hint"));
            });
        });

    if resume || response.dismissed {
        state.close_all();
    } else if inventory {
        state.replace(Screen::Inventory);
    } else if settings {
        state.push(Screen::Settings);
    } else if to_main {
        state.close_all();
        state.push(Screen::MainMenu);
    }
}

// ------------------------------------------------------------------- settings

/// Settings screen, shared by the main menu and pause.
///
/// Cheap values are written straight into [`Settings`] and picked up by the next
/// frame. The tick rate goes to the server and is therefore sent only once the
/// change is finished — see [`widgets::committed`].
pub fn settings(ctx: &Context, cx: &UiContext<'_>, state: &mut UiState, settings: &mut Settings) {
    let theme = state.theme;
    let mut back = false;
    let mut sent_tick_rate = state.sent_tick_rate;
    let mut show_debug = state.show_debug;

    let response = Overlay::new("lympha-settings")
        .width(420.0)
        .show(ctx, &theme, |ui| {
            widgets::title(ui, &theme, cx.loc.t("ui.settings_title"));

            widgets::heading(ui, &theme, cx.loc.t("ui.section_graphics"));
            widgets::slider_row(
                ui,
                &theme,
                cx.loc.t("ui.render_distance"),
                &mut settings.render_distance,
                2..=16,
            );
            widgets::slider_row(
                ui,
                &theme,
                cx.loc.t("ui.fov"),
                &mut settings.fov,
                30.0..=110.0,
            );
            widgets::toggle_row(ui, &theme, cx.loc.t("ui.vsync"), &mut settings.vsync);
            widgets::toggle_row(ui, &theme, cx.loc.t("ui.shadows"), &mut settings.shadows);
            if settings.shadows {
                widgets::toggle_row(
                    ui,
                    &theme,
                    cx.loc.t("ui.soft_shadows"),
                    &mut settings.soft_shadows,
                );
            }
            widgets::toggle_row(ui, &theme, cx.loc.t("ui.bloom"), &mut settings.bloom);
            widgets::slider_row(
                ui,
                &theme,
                cx.loc.t("ui.exposure"),
                &mut settings.exposure,
                0.4..=2.0,
            );
            widgets::slider_row(
                ui,
                &theme,
                cx.loc.t("ui.lantern"),
                &mut settings.lantern,
                0.0..=1.5,
            );

            widgets::heading(ui, &theme, cx.loc.t("ui.section_controls"));
            widgets::slider_row(
                ui,
                &theme,
                cx.loc.t("ui.sensitivity"),
                &mut settings.sensitivity,
                0.2..=5.0,
            );
            widgets::slider_row(
                ui,
                &theme,
                cx.loc.t("ui.walk_speed"),
                &mut settings.walk_speed,
                1.0..=20.0,
            );
            widgets::slider_row(
                ui,
                &theme,
                cx.loc.t("ui.fly_speed"),
                &mut settings.fly_speed,
                4.0..=100.0,
            );
            widgets::slider_row(
                ui,
                &theme,
                cx.loc.t("ui.boost"),
                &mut settings.boost,
                1.0..=10.0,
            );
            widgets::toggle_row(ui, &theme, cx.loc.t("ui.flight"), &mut settings.flying);

            widgets::heading(ui, &theme, cx.loc.t("ui.section_world"));
            widgets::info_row(ui, &theme, cx.loc.t("ui.seed"), cx.stats.seed.to_string());
            widgets::info_row(
                ui,
                &theme,
                cx.loc.t("ui.world_height"),
                format!(
                    "{} {}",
                    cx.stats.world_height,
                    cx.loc.t("ui.world_blocks_suffix")
                ),
            );
            let tick_rate = widgets::slider_row(
                ui,
                &theme,
                cx.loc.t("ui.tick_rate"),
                &mut settings.tick_rate,
                1..=120,
            );
            if widgets::committed(&tick_rate) && settings.tick_rate != sent_tick_rate {
                sent_tick_rate = settings.tick_rate;
                let _ = cx
                    .to_server
                    .send(lympha_protocol::ClientMessage::SetTickRate {
                        tps: settings.tick_rate,
                    });
            }

            widgets::heading(ui, &theme, cx.loc.t("ui.section_interface"));
            widgets::toggle_row(ui, &theme, cx.loc.t("ui.show_debug"), &mut show_debug);

            ui.add_space(14.0);
            ui.vertical_centered(|ui| {
                back = widgets::menu_button(ui, cx.loc.t("menu.back"));
            });
        });

    state.sent_tick_rate = sent_tick_rate;
    state.show_debug = show_debug;
    if back || response.dismissed {
        state.pop();
    }
}

// ------------------------------------------------------------------ inventory

/// Inventory: backpack, hotbar and the palette of every registered block.
///
/// The palette is built from the live registry, so blocks added by Lua mods show
/// up here without touching the client.
pub fn inventory(ctx: &Context, cx: &UiContext<'_>, state: &mut UiState) {
    let theme = state.theme;
    let mut close = false;

    let response = Overlay::new("lympha-inventory")
        .width(9.0 * (SLOT_SIZE + 8.0) + 40.0)
        .show(ctx, &theme, |ui| {
            widgets::title(ui, &theme, cx.loc.t("menu.inventory"));

            widgets::heading(ui, &theme, cx.loc.t("ui.backpack"));
            for row in 0..(BACKPACK_SLOTS / BACKPACK_COLUMNS) {
                ui.horizontal(|ui| {
                    for column in 0..BACKPACK_COLUMNS {
                        let index = row * BACKPACK_COLUMNS + column;
                        slot_cell(ui, cx, state, SlotRef::Backpack(index), SLOT_SIZE, None);
                    }
                });
            }

            widgets::heading(ui, &theme, cx.loc.t("ui.hotbar"));
            ui.horizontal(|ui| {
                for index in 0..HOTBAR_SLOTS {
                    slot_cell(
                        ui,
                        cx,
                        state,
                        SlotRef::Hotbar(index),
                        SLOT_SIZE,
                        Some(index),
                    );
                }
            });

            widgets::heading(ui, &theme, cx.loc.t("ui.palette"));
            widgets::hint(ui, &theme, cx.loc.t("ui.palette_hint"));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(cx.loc.t("ui.search"));
                ui.add(
                    egui::TextEdit::singleline(&mut state.palette_query)
                        .desired_width(f32::INFINITY)
                        .hint_text(cx.loc.t("ui.search_hint")),
                );
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(190.0)
                .auto_shrink([false, true])
                .show(ui, |ui| palette(ui, cx, state));

            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                close = widgets::menu_button(ui, cx.loc.t("menu.close"));
            });
        });

    if close || response.dismissed {
        state.pop();
    }
}

/// One inventory cell: a drop target that is also a drag source.
///
/// Left click on a hotbar cell selects it, right click empties the cell.
fn slot_cell(
    ui: &mut Ui,
    cx: &UiContext<'_>,
    state: &mut UiState,
    slot: SlotRef,
    size: f32,
    hotkey: Option<usize>,
) {
    let theme = state.theme;
    let stack = state.inventory.get(slot);
    let selected =
        matches!(slot, SlotRef::Hotbar(index) if index == state.inventory.selected_slot());
    let icon = stack.and_then(|stack| {
        cx.icons
            .and_then(|icons| icons.block(cx.registry, stack.block))
    });

    let (inner, dropped) = ui.dnd_drop_zone::<DragPayload, _>(egui::Frame::NONE, |ui| {
        let drag_id = egui::Id::new(("lympha-slot", slot));
        ui.dnd_drag_source(drag_id, DragPayload::Slot(slot), |ui| {
            let mut cell = Slot::new(size).selected(selected).icon(icon);
            if let Some(stack) = stack {
                cell = cell.count(stack.count);
            }
            if let Some(hotkey) = hotkey {
                cell = cell.hotkey(hotkey);
            }
            cell.show(ui, &theme)
        })
        .inner
    });

    if let Some(payload) = dropped {
        state.inventory.apply_drag(*payload, slot);
        return;
    }

    let response = inner.inner;
    if response.clicked() {
        if let SlotRef::Hotbar(index) = slot {
            state.inventory.select(index);
        }
    }
    if response.secondary_clicked() {
        state.inventory.clear(slot);
    }
    if let Some(stack) = stack {
        response.on_hover_text(cx.block_name(stack.block));
    }
}

/// Every registered block, filtered by the search query. Cells are drag sources only.
fn palette(ui: &mut Ui, cx: &UiContext<'_>, state: &mut UiState) {
    let theme = state.theme;
    let query = state.palette_query.trim().to_lowercase();
    ui.horizontal_wrapped(|ui| {
        // Block 0 is air: it is not an item and never appears in the palette.
        for block in 1..cx.registry.len() as u16 {
            let raw = cx
                .registry
                .name_of(lympha_world::block::BlockId(block))
                .to_string();
            let localized = cx.block_name(block);
            if !query.is_empty()
                && !raw.to_lowercase().contains(&query)
                && !localized.to_lowercase().contains(&query)
            {
                continue;
            }
            let icon = cx.icons.and_then(|icons| icons.block(cx.registry, block));
            let drag_id = egui::Id::new(("lympha-palette", block));
            let response = ui
                .dnd_drag_source(drag_id, DragPayload::Block(block), |ui| {
                    Slot::new(PALETTE_SLOT_SIZE).icon(icon).show(ui, &theme)
                })
                .inner;
            response.on_hover_text(localized);
        }
    });
}

// ------------------------------------------------------------------------ HUD

/// Permanent on-screen elements: hotbar, crosshair and the debug panel.
pub fn hud(ctx: &Context, cx: &UiContext<'_>, state: &UiState) {
    hotbar(ctx, cx, state);
    if state.is_gameplay() {
        crosshair(ctx, state);
    }
    if state.show_debug {
        debug_panel(ctx, cx, state);
    }
}

/// The hotbar at the bottom of the screen.
///
/// Deliberately non-interactive: a clickable strip at the bottom of the screen
/// would swallow digging clicks. Selection is by digit keys, the mouse wheel or
/// the inventory screen.
fn hotbar(ctx: &Context, cx: &UiContext<'_>, state: &UiState) {
    let theme = state.theme;
    let selected_block = state.inventory.selected_block();

    egui::Area::new(egui::Id::new("lympha-hotbar"))
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -14.0])
        .interactable(false)
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                if selected_block != 0 {
                    ui.label(
                        egui::RichText::new(cx.block_name(selected_block))
                            .size(13.0)
                            .color(theme.text),
                    );
                }
                theme.panel_frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (index, stack) in state.inventory.hotbar().iter().enumerate() {
                            let icon = stack.and_then(|stack| {
                                cx.icons
                                    .and_then(|icons| icons.block(cx.registry, stack.block))
                            });
                            let mut cell = Slot::new(HUD_SLOT_SIZE)
                                .selected(index == state.inventory.selected_slot())
                                .icon(icon)
                                .hotkey(index);
                            if let Some(stack) = stack {
                                cell = cell.count(stack.count);
                            }
                            cell.show(ui, &theme);
                        }
                    });
                });
            });
        });
}

/// Crosshair in the centre of the screen, drawn straight into a layer.
fn crosshair(ctx: &Context, state: &UiState) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::new("lympha-crosshair"),
    ));
    let center = ctx.content_rect().center();
    let size = 8.0;
    let stroke = egui::Stroke::new(1.5, state.theme.text.gamma_multiply(0.85));
    painter.line_segment(
        [
            center - egui::vec2(size, 0.0),
            center + egui::vec2(size, 0.0),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center - egui::vec2(0.0, size),
            center + egui::vec2(0.0, size),
        ],
        stroke,
    );
}

/// F3 panel: frame timings and streaming counters.
fn debug_panel(ctx: &Context, cx: &UiContext<'_>, state: &UiState) {
    let theme = state.theme;
    let stats = cx.stats;
    egui::Area::new(egui::Id::new("lympha-debug"))
        .anchor(egui::Align2::LEFT_TOP, [12.0, 12.0])
        .interactable(false)
        .show(ctx, |ui| {
            theme.panel_frame().show(ui, |ui| {
                ui.set_width(250.0);
                widgets::info_row(
                    ui,
                    &theme,
                    cx.loc.t("ui.stat_fps"),
                    format!("{:.0}", stats.fps),
                );
                widgets::info_row(
                    ui,
                    &theme,
                    cx.loc.t("ui.stat_tps"),
                    format!("{:.1}", stats.tps),
                );
                widgets::info_row(ui, &theme, cx.loc.t("ui.stat_tick"), stats.tick.to_string());
                widgets::info_row(
                    ui,
                    &theme,
                    cx.loc.t("ui.stat_chunks"),
                    format!(
                        "{} ({} {})",
                        stats.chunks,
                        stats.pending,
                        cx.loc.t("ui.stat_pending_suffix")
                    ),
                );
                widgets::info_row(
                    ui,
                    &theme,
                    cx.loc.t("ui.stat_sections"),
                    format!(
                        "{} ({} {})",
                        stats.sections,
                        cx.loc.t("ui.stat_visible_prefix"),
                        stats.drawn
                    ),
                );
                widgets::info_row(
                    ui,
                    &theme,
                    cx.loc.t("ui.stat_position"),
                    format!(
                        "{:.0}, {:.0}, {:.0}",
                        stats.position[0], stats.position[1], stats.position[2]
                    ),
                );
                widgets::info_row(
                    ui,
                    &theme,
                    cx.loc.t("ui.stat_look"),
                    format!(
                        "{:.0}\u{00b0} / {:.0}\u{00b0}",
                        stats.yaw_degrees, stats.pitch_degrees
                    ),
                );
            });
        });
}
