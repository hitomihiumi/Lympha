//! The screens themselves.
//!
//! Every screen is a plain function: it reads [`UiContext`], writes into
//! [`UiState`]/[`Settings`] and draws itself out of [`widgets`]. None of them
//! owns state and none of them picks its own colours, so a new screen is a new
//! function here plus one arm in [`super::draw`].

use egui::{Context, Ui};

use lympha_core::worlds::GameMode;
use lympha_world::block::{BlockCategory, BlockId, BlockRegistry};

use super::chat::Source;
use super::inventory::{BACKPACK_COLUMNS, BACKPACK_SLOTS, DragPayload, HOTBAR_SLOTS, SlotRef};
use super::widgets::{self, Overlay, Slot};
use super::{PaletteTab, Screen, Settings, UiAction, UiContext, UiState};

/// Cell size in the inventory grids.
const SLOT_SIZE: f32 = 46.0;
/// Cell size in the block palette; smaller, there are many of them.
const PALETTE_SLOT_SIZE: f32 = 38.0;
/// Cell size in the on-screen hotbar.
const HUD_SLOT_SIZE: f32 = 44.0;
/// Longest row the block palette draws, aligned with the 9-slot grids so the
/// whole inventory keeps one column rhythm.
const PALETTE_MAX_COLUMNS: usize = 9;
/// Width of the world list and the world creation form.
const WORLD_PANEL_WIDTH: f32 = 420.0;
/// Chat lines drawn at once while the log is closed.
const CHAT_VISIBLE_LINES: usize = 8;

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
        state.push(Screen::Worlds);
    } else if settings {
        state.push(Screen::Settings);
    } else if quit {
        state.request(UiAction::Quit);
    }
}

// ------------------------------------------------------------------- worlds

fn describe_world(cx: &UiContext<'_>, entry: &lympha_core::worlds::WorldEntry) -> String {
    let mode = match entry.meta.game_mode {
        GameMode::Survival => cx.loc.t("menu.survival"),
        GameMode::Creative => cx.loc.t("menu.creative"),
    };
    format!("{mode} · {} {}", cx.loc.t("ui.seed"), entry.meta.seed)
}

/// The list of saved worlds: pick one, make one, or delete one.
pub fn worlds(ctx: &Context, cx: &UiContext<'_>, state: &mut UiState) {
    let theme = state.theme;
    let mut open: Option<String> = None;
    let mut delete: Option<String> = None;
    let mut create = false;
    let entries = state.worlds.clone();

    let response = Overlay::new("lympha-worlds")
        .width(WORLD_PANEL_WIDTH)
        .show(ctx, &theme, |ui| {
            widgets::heading(ui, &theme, cx.loc.t("menu.worlds"));
            if entries.is_empty() {
                widgets::hint(ui, &theme, cx.loc.t("menu.no_worlds"));
                ui.add_space(8.0);
            }
            egui::ScrollArea::vertical()
                // The list shrinks with the screen before it ever covers it.
                .max_height((ctx.content_rect().height() * 0.55).min(320.0).max(120.0))
                .show(ui, |ui| {
                    for entry in &entries {
                        theme.group_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(&entry.meta.name)
                                            .color(theme.text)
                                            .strong(),
                                    );
                                    widgets::hint(ui, &theme, &describe_world(cx, entry));
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .button(egui::RichText::new("×").color(theme.danger))
                                            .on_hover_text(cx.loc.t("menu.delete"))
                                            .clicked()
                                        {
                                            delete = Some(entry.slug.clone());
                                        }
                                        if ui.button(cx.loc.t("menu.play")).clicked() {
                                            open = Some(entry.slug.clone());
                                        }
                                    },
                                );
                            });
                        });
                        ui.add_space(4.0);
                    }
                });
            ui.add_space(10.0);
            create = widgets::menu_button_primary(ui, &theme, cx.loc.t("menu.new_world"));
        });

    if let Some(slug) = open {
        state.request(UiAction::OpenWorld { slug });
    } else if let Some(slug) = delete {
        state.request(UiAction::DeleteWorld { slug });
    } else if create {
        state.new_world_name = cx.loc.t("menu.default_world_name").to_string();
        state.new_world_seed.clear();
        state.push(Screen::CreateWorld);
    } else if response.dismissed {
        state.pop();
    }
}

/// The form for a new world: a name, an optional seed, and the rules.
pub fn create_world(ctx: &Context, cx: &UiContext<'_>, state: &mut UiState) {
    let theme = state.theme;
    let mut create = false;
    let mut name = std::mem::take(&mut state.new_world_name);
    let mut seed = std::mem::take(&mut state.new_world_seed);
    let mut mode = state.new_world_mode;

    let response = Overlay::new("lympha-create-world")
        .width(WORLD_PANEL_WIDTH)
        .show(ctx, &theme, |ui| {
            widgets::heading(ui, &theme, cx.loc.t("menu.new_world"));
            widgets::row(ui, &theme, cx.loc.t("menu.world_name"), |ui| {
                ui.add(egui::TextEdit::singleline(&mut name).desired_width(200.0));
            });
            widgets::row(ui, &theme, cx.loc.t("menu.world_seed"), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut seed)
                        .hint_text(cx.loc.t("menu.seed_hint"))
                        .desired_width(200.0),
                );
            });
            widgets::row(ui, &theme, cx.loc.t("menu.game_mode"), |ui| {
                ui.selectable_value(&mut mode, GameMode::Survival, cx.loc.t("menu.survival"));
                ui.selectable_value(&mut mode, GameMode::Creative, cx.loc.t("menu.creative"));
            });
            ui.add_space(6.0);
            widgets::hint(
                ui,
                &theme,
                match mode {
                    GameMode::Survival => cx.loc.t("menu.survival_hint"),
                    GameMode::Creative => cx.loc.t("menu.creative_hint"),
                },
            );
            ui.add_space(10.0);
            create = widgets::menu_button_primary(ui, &theme, cx.loc.t("menu.create"));
        });

    state.new_world_name = name;
    state.new_world_seed = seed;
    state.new_world_mode = mode;

    if create {
        // A seed that is not a number is used as text, so "hello" is a seed the
        // same way it is in every other voxel game.
        let typed = state.new_world_seed.trim();
        let seed = if typed.is_empty() {
            None
        } else {
            Some(typed.parse::<u64>().unwrap_or_else(|_| text_seed(typed)))
        };
        state.request(UiAction::CreateWorld {
            name: state.new_world_name.trim().to_string(),
            seed,
            game_mode: state.new_world_mode,
        });
    } else if response.dismissed {
        state.pop();
    }
}

/// Turn a typed seed into a number, so any text is a usable seed.
fn text_seed(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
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
        // The world is saved and closed by the server; the client goes back to
        // the menu when it hears that it happened.
        state.request(UiAction::LeaveWorld);
    }
}

// ---------------------------------------------------------------- death (HP=0)

/// The screen between dying and respawning. Esc counts as asking to respawn:
/// there is nothing else to do here.
pub fn death(ctx: &Context, cx: &UiContext<'_>, state: &mut UiState) {
    let theme = state.theme;
    let mut respawn = false;
    let mut to_main = false;

    let response = Overlay::new("lympha-death")
        .width(widgets::MENU_BUTTON_WIDTH + 24.0)
        .show(ctx, &theme, |ui| {
            ui.vertical_centered(|ui| {
                widgets::title(ui, &theme, cx.loc.t("menu.death_title"));
                ui.add_space(16.0);
                respawn = widgets::menu_button_primary(ui, &theme, cx.loc.t("menu.respawn"));
                to_main = widgets::menu_button_danger(ui, &theme, cx.loc.t("menu.to_main"));
                ui.add_space(8.0);
                widgets::hint(ui, &theme, cx.loc.t("menu.death_hint"));
            });
        });

    if respawn || response.dismissed {
        state.request(UiAction::Respawn);
    } else if to_main {
        state.request(UiAction::LeaveWorld);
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

            // The settings outgrow short screens, so everything between the
            // title and the back button scrolls.
            let scroll_height = (ctx.content_rect().height() - 150.0).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(scroll_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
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
                widgets::slider_row(
                    ui,
                    &theme,
                    cx.loc.t("ui.shadow_distance"),
                    &mut settings.shadow_distance,
                    12..=64,
                );
                widgets::slider_row(
                    ui,
                    &theme,
                    cx.loc.t("ui.shadow_softness"),
                    &mut settings.shadow_softness,
                    0.0..=0.2,
                );
            }
            widgets::toggle_row(ui, &theme, cx.loc.t("ui.bloom"), &mut settings.bloom);
            widgets::toggle_row(
                ui,
                &theme,
                cx.loc.t("ui.reflections"),
                &mut settings.reflections,
            );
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
                });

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

/// The tab a player starts on, from the rules of the world they are in.
///
/// Survival players mostly rearrange what they have mined; creative players
/// mostly come here to browse for blocks.
fn default_tab(game_mode: GameMode) -> PaletteTab {
    match game_mode {
        GameMode::Survival => PaletteTab::Backpack,
        GameMode::Creative => PaletteTab::All,
    }
}

/// Inventory: a tabbed screen over the block palette, the backpack and the
/// hotbar.
///
/// The palette is built from the live registry, so blocks added by Lua mods
/// show up here without touching the client: one that names a category lands
/// on that tab, and anything else is collected under `Mods`.
pub fn inventory(ctx: &Context, cx: &UiContext<'_>, state: &mut UiState) {
    let theme = state.theme;
    let mut close = false;
    let mut tab = state
        .palette_tab
        .unwrap_or_else(|| default_tab(state.game_mode));
    let has_mods = (1..cx.registry.len() as u16).any(|block| cx.registry.is_mod_block(BlockId(block)));
    // Grids shrink before a narrow window cuts them off.
    let grid_slot = widgets::grid_slot_size(ctx, SLOT_SIZE, BACKPACK_COLUMNS);
    let palette_slot = widgets::grid_slot_size(ctx, PALETTE_SLOT_SIZE, PALETTE_MAX_COLUMNS);
    let palette_height = (ctx.content_rect().height() * 0.45).clamp(110.0, 236.0);

    let response = Overlay::new("lympha-inventory")
        .width(9.0 * (SLOT_SIZE + 8.0) + 40.0)
        .show(ctx, &theme, |ui| {
            widgets::title(ui, &theme, cx.loc.t("menu.inventory"));
            ui.horizontal_wrapped(|ui| {
                let tabs = PaletteTab::ROW
                    .into_iter()
                    .chain(has_mods.then_some(PaletteTab::Mods));
                for candidate in tabs {
                    let label = cx.loc.t(candidate.loc_key());
                    if ui.selectable_label(tab == candidate, label).clicked() {
                        tab = candidate;
                    }
                }
            });
            ui.add_space(8.0);

            if tab == PaletteTab::Backpack {
                widgets::hint(ui, &theme, cx.loc.t("ui.palette_hint"));
                for row in 0..(BACKPACK_SLOTS / BACKPACK_COLUMNS) {
                    ui.horizontal(|ui| {
                        for column in 0..BACKPACK_COLUMNS {
                            let index = row * BACKPACK_COLUMNS + column;
                            slot_cell(
                                ui,
                                cx,
                                state,
                                SlotRef::Backpack(index),
                                grid_slot,
                                None,
                            );
                        }
                    });
                }
            } else {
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
                    .max_height(palette_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| palette(ui, cx, state, tab, palette_slot));
            }

            ui.add_space(8.0);
            widgets::heading(ui, &theme, cx.loc.t("ui.hotbar"));
            ui.horizontal(|ui| {
                for index in 0..HOTBAR_SLOTS {
                    slot_cell(
                        ui,
                        cx,
                        state,
                        SlotRef::Hotbar(index),
                        grid_slot,
                        Some(index),
                    );
                }
            });

            ui.add_space(10.0);
            ui.vertical_centered(|ui| {
                close = widgets::menu_button(ui, cx.loc.t("menu.close"));
            });
        });

    state.palette_tab = Some(tab);
    if close || response.dismissed {
        state.pop();
    }
}

/// One inventory cell: a drop target that is also a drag source.
///
/// Left click on a hotbar cell selects it, right click empties the cell.
///
/// Hover state and the tooltip both ride the drag source's union response:
/// its own drag interaction shadows the inner widget's response, which would
/// otherwise never report a hover — and never show a tooltip.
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
    let drag_id = egui::Id::new(("lympha-slot", slot));
    // The hover of the previous pass: the outer drag interaction takes this
    // pass's hover away from the inner cell, so a fresh read is always false.
    let was_hovered = ui
        .ctx()
        .read_response(drag_id)
        .is_some_and(|response| response.hovered());

    let (inner, dropped) = ui.dnd_drop_zone::<DragPayload, _>(egui::Frame::NONE, |ui| {
        ui.dnd_drag_source(drag_id, DragPayload::Slot(slot), |ui| {
            let mut cell = Slot::new(size)
                .selected(selected)
                .hovered(was_hovered)
                .icon(icon);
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

    let response = inner.response;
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

/// Whether a block belongs on the given palette tab.
///
/// The category tabs partition the registry: every block shows up under
/// exactly one of them, whatever registered it. `Mods` collects only the mod
/// blocks that never named a category — the rest already live where they asked
/// to. The hotbar tab and `All` are the two views that are not a partition.
fn tab_shows(tab: PaletteTab, block: u16, registry: &BlockRegistry) -> bool {
    let category = registry.def(BlockId(block)).category;
    match tab {
        PaletteTab::All => true,
        PaletteTab::Mods => {
            registry.is_mod_block(BlockId(block)) && category == BlockCategory::Misc
        }
        PaletteTab::Backpack => false,
        PaletteTab::Nature => category == BlockCategory::Natural,
        PaletteTab::Stone => category == BlockCategory::Stone,
        PaletteTab::Wood => category == BlockCategory::Wood,
        PaletteTab::Building => category == BlockCategory::Building,
        PaletteTab::Plants => category == BlockCategory::Plants,
        PaletteTab::Light => category == BlockCategory::Light,
    }
}

/// Blocks for the current tab. Cells are drag sources only.
///
/// Rows are capped at [`PALETTE_MAX_COLUMNS`] cells and break onto the next
/// line, so a long registry grows downwards instead of sideways. A non-empty
/// query searches every tab at once: whoever is typing is looking for a block
/// by name, not by where it was filed.
fn palette(
    ui: &mut Ui,
    cx: &UiContext<'_>,
    state: &mut UiState,
    tab: PaletteTab,
    slot_size: f32,
) {
    let theme = state.theme;
    let query = state.palette_query.trim().to_lowercase();
    let searching = !query.is_empty();
    let visible: Vec<u16> = (1..cx.registry.len() as u16)
        .filter(|block| {
            searching || tab_shows(tab, *block, cx.registry)
        })
        .filter(|block| {
            if !searching {
                return true;
            }
            let raw = cx
                .registry
                .name_of(lympha_world::block::BlockId(*block))
                .to_lowercase();
            raw.contains(&query) || cx.block_name(*block).to_lowercase().contains(&query)
        })
        .collect();
    for row in visible.chunks(PALETTE_MAX_COLUMNS) {
        ui.horizontal(|ui| {
            for block in row {
                // Block 0 is air: it is not an item and never appears in the palette.
                let localized = cx.block_name(*block);
                let icon = cx.icons.and_then(|icons| icons.block(cx.registry, *block));
                let drag_id = egui::Id::new(("lympha-palette", *block));
                let was_hovered = ui
                    .ctx()
                    .read_response(drag_id)
                    .is_some_and(|response| response.hovered());
                let cell = ui
                    .dnd_drag_source(drag_id, DragPayload::Block(*block), |ui| {
                        Slot::new(slot_size)
                            .icon(icon)
                            .hovered(was_hovered)
                            .show(ui, &theme)
                    })
                    .response;
                // The union response is the only one that reports the hover:
                // the drag interaction takes it from the inner widget.
                cell.on_hover_text(localized);
            }
        });
    }
}

// ------------------------------------------------------------------------ HUD

/// Permanent on-screen elements: hotbar, crosshair and the debug panel.
pub fn hud(ctx: &Context, cx: &UiContext<'_>, state: &mut UiState) {
    vitals_hud(ctx, cx, state);
    hotbar(ctx, cx, state);
    if state.world_has_input() {
        crosshair(ctx, state);
    }
    if state.show_debug {
        debug_panel(ctx, cx, state);
    }
    chat_overlay(ctx, cx, state);
}

/// Hearts and, underwater, air bubbles — the strip above the hotbar.
///
/// Only survival draws it: creative has no health to watch.
fn vitals_hud(ctx: &Context, cx: &UiContext<'_>, state: &UiState) {
    let Some(vitals) = cx.vitals else {
        return;
    };
    if state.game_mode != GameMode::Survival {
        return;
    }
    let theme = state.theme;
    let health = vitals.health();
    // The hotbar below holds nine slots plus its label; this strip rides
    // just over its top edge.
    egui::Area::new(egui::Id::new("lympha-vitals"))
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -100.0])
        .interactable(false)
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                if vitals.air_fraction() < 1.0 {
                    let full = (vitals.air_fraction() * 10.0).round() as usize;
                    ui.label(
                        egui::RichText::new(format!(
                            "{}{}",
                            "\u{25cf}".repeat(full),
                            "\u{25cb}".repeat(10 - full)
                        ))
                        .size(12.0)
                        .color(theme.text),
                    );
                }
                // Bare hearts: a box around them was one dark slab too many
                // over the world.
                ui.horizontal(|ui| {
                    for heart in 0..10usize {
                        let fill = (health - heart as f32 * 2.0).clamp(0.0, 2.0);
                        let color = if fill >= 2.0 {
                            theme.danger
                        } else if fill >= 1.0 {
                            theme.danger.gamma_multiply(0.55)
                        } else {
                            theme.text_dim.gamma_multiply(0.35)
                        };
                        ui.label(egui::RichText::new("\u{2665}").size(15.0).color(color));
                    }
                });
            });
        });
}

/// The chat log, and its input line when open.
///
/// Drawn as an area rather than a panel so it floats over the world without
/// taking a slice of the screen away from it.
fn chat_overlay(ctx: &Context, cx: &UiContext<'_>, state: &mut UiState) {
    let theme = state.theme;
    if !state.chat.open && state.chat.visible().next().is_none() {
        return;
    }
    let mut submitted: Option<String> = None;
    egui::Area::new(egui::Id::new("lympha-chat"))
        .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(14.0, -96.0))
        .interactable(state.chat.open)
        .show(ctx, |ui| {
            ui.set_max_width(560.0f32.min(ctx.content_rect().width() - 28.0).max(180.0));
            let lines: Vec<(String, egui::Color32)> = state
                .chat
                .visible()
                .map(|line| {
                    let color = match line.source {
                        Source::Player => theme.text,
                        Source::Reply => theme.text_dim,
                        Source::Error => theme.danger,
                        Source::System => theme.accent,
                    };
                    (line.text.clone(), color)
                })
                .collect();
            let shown = if state.chat.open {
                lines.as_slice()
            } else {
                let start = lines.len().saturating_sub(CHAT_VISIBLE_LINES);
                &lines[start..]
            };
            if !shown.is_empty() {
                theme.hud_frame().show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for (text, color) in shown {
                                ui.label(egui::RichText::new(text).color(*color).size(13.0));
                            }
                        });
                });
            }
            if state.chat.open {
                ui.add_space(4.0);
                theme.hud_frame().show(ui, |ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut state.chat.input)
                            .desired_width(520.0f32.min(ui.available_width()).max(60.0))
                            .hint_text(cx.loc.t("ui.chat_hint")),
                    );
                    if std::mem::take(&mut state.chat.focus_requested) {
                        field.request_focus();
                    }
                    // A single-line field loses focus on Enter, which is the
                    // only reliable way egui reports a submit.
                    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        submitted = Some(state.chat.input.clone());
                    } else if field.lost_focus() {
                        // Clicking elsewhere closes chat rather than leaving a
                        // dead input line swallowing the keyboard.
                        state.chat.close();
                    }
                });
            }
        });
    if submitted.is_some() {
        if let Some(line) = state.chat.submit() {
            state.pending_chat = Some(line);
        }
        state.chat.close();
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
    // Nine cells must fit even a narrow window, so they shrink on demand.
    let slot = widgets::grid_slot_size(ctx, HUD_SLOT_SIZE, HOTBAR_SLOTS);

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
                theme.hud_frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (index, stack) in state.inventory.hotbar().iter().enumerate() {
                            let icon = stack.and_then(|stack| {
                                cx.icons
                                    .and_then(|icons| icons.block(cx.registry, stack.block))
                            });
                            let mut cell = Slot::new(slot)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_tab_follows_the_game_mode() {
        assert_eq!(default_tab(GameMode::Survival), PaletteTab::Backpack);
        assert_eq!(default_tab(GameMode::Creative), PaletteTab::All);
    }

    #[test]
    fn category_tabs_partition_the_builtin_blocks() {
        let registry = BlockRegistry::builtin();
        let tabs = [
            PaletteTab::Nature,
            PaletteTab::Stone,
            PaletteTab::Wood,
            PaletteTab::Building,
            PaletteTab::Plants,
            PaletteTab::Light,
        ];
        for block in 1..registry.len() as u16 {
            assert!(
                tab_shows(PaletteTab::All, block, &registry),
                "All shows everything"
            );
            assert!(
                !tab_shows(PaletteTab::Mods, block, &registry),
                "builtin block {} is not a mod block",
                registry.name_of(BlockId(block))
            );
            let tabs_showing_it = tabs
                .iter()
                .filter(|tab| tab_shows(**tab, block, &registry))
                .count();
            assert_eq!(
                tabs_showing_it, 1,
                "block {} must land on exactly one category tab",
                registry.name_of(BlockId(block))
            );
        }
    }

    #[test]
    fn mod_blocks_land_where_they_ask_or_under_mods() {
        use lympha_world::block::{BlockDef, FACE_COUNT};

        let mut registry = BlockRegistry::builtin();
        let named = registry
            .register(
                BlockDef::new(0, "mod_lamp", true, true, [0; FACE_COUNT])
                    .with_category(BlockCategory::Light),
            )
            .unwrap();
        let unnamed = registry
            .register(BlockDef::new(0, "mod_widget", true, true, [0; FACE_COUNT]))
            .unwrap();
        assert!(
            tab_shows(PaletteTab::Light, named.0, &registry),
            "a mod block that names a category goes there"
        );
        assert!(
            !tab_shows(PaletteTab::Mods, named.0, &registry),
            "and does not double up under Mods"
        );
        assert!(
            tab_shows(PaletteTab::Mods, unnamed.0, &registry),
            "an unfiled mod block is collected under Mods"
        );
        assert!(!tab_shows(PaletteTab::Stone, unnamed.0, &registry));
    }
}
