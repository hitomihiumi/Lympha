//! Temporary probe: the real inventory screen, a real palette cell, a real hover.

use egui::{Event, RawInput, Rect, Vec2};
use lympha_client::ui::{self, UiState};
use lympha_world::block::BlockRegistry;

#[test]
fn tooltip_probe_real_inventory() {
    let ctx = egui::Context::default();
    ui::theme::Theme::DARK.apply(&ctx);
    let registry = BlockRegistry::builtin();
    let loc = lympha_core::localization::Localization::empty();
    let (to_server, _rx) = crossbeam_channel::unbounded();
    let stats = ui::StatsSnapshot {
        fps: 60.0,
        tps: 20.0,
        tick: 0,
        chunks: 0,
        pending: 0,
        sections: 0,
        drawn: 0,
        position: [0.0; 3],
        yaw_degrees: 0.0,
        pitch_degrees: 0.0,
        seed: 1,
        world_height: 256,
        day_fraction: 0.25,
    };
    let mut state = UiState::new(&registry, 20);
    state.close_all();
    state.push(ui::Screen::Inventory);
    state.palette_tab = Some(ui::PaletteTab::All);
    let mut settings = ui::Settings::from_config(&lympha_core::config::EngineConfig::default());

    let mut saw_tooltip = false;
    let mut cell_rect: Option<egui::Rect> = None;

    for frame in 0..14i32 {
        // Frames 0-2: warm the layout up (fonts arrive, the modal settles).
        // Frame 3: park the pointer on the now-stable stone cell.
        let (events, time) = match frame {
            0..=2 => (vec![], frame as f64 * 0.1),
            3 => {
                let rect = cell_rect.expect("cell rect known after warmup");
                (vec![Event::PointerMoved(rect.center())], 1.0)
            }
            _ => (vec![], 1.0 + frame as f64 * 0.1),
        };
        let mut output = ctx.run_ui(
            RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    Vec2::new(1280.0, 720.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let c = ui.ctx().clone();
                let cx = ui::UiContext {
                    loc: &loc,
                    registry: &registry,
                    icons: None,
                    stats: &stats,
                    to_server: &to_server,
                    vitals: None,
                };
                ui::draw(ui, &cx, &mut state, &mut settings);
                let pointer = ui.input(|i| {
                    (
                        i.pointer.hover_pos(),
                        i.pointer.is_still(),
                        i.pointer.time_since_last_movement(),
                        i.time_since_last_scroll(),
                        i.pointer.time_since_last_click(),
                    )
                });
                let cell = c.read_response(egui::Id::new(("lympha-palette", 1u16)));
                let modal = c.read_response(egui::Id::new("lympha-inventory"));
                println!(
                    "frame {frame}: since_scroll={:?} since_click={:?} pointer={pointer:?} cell={:?} hovered={} tooltip_open={} modal={:?}",
                    pointer.3,
                    pointer.4,
                    cell.as_ref().map(|r| r.rect),
                    cell.as_ref().map_or(false, |r| r.hovered()),
                    cell.as_ref().map_or(false, |r| r.is_tooltip_open()),
                    modal.as_ref().map(|r| r.rect),
                );
            },
        );
        if frame == 2 {
            cell_rect = ctx
                .read_response(egui::Id::new(("lympha-palette", 1u16)))
                .map(|r| r.rect);
            println!("warm cell rect: {cell_rect:?}");
        }
        for clipped in &output.shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                // The tooltip text is the localized block name; with an empty
                // locale it falls back to the registry name "stone". The HUD
                // hotbar label also says "stone", so count only frames after
                // the pointer was parked.
                if frame >= 4 && text.galley.text() == "stone" {
                    saw_tooltip = true;
                }
            }
        }
        output.textures_delta.clear();
    }
    println!("saw_tooltip={saw_tooltip}");
    assert!(saw_tooltip, "no tooltip ever appeared over the cell");
}
