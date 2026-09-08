//! Reusable interface building blocks.
//!
//! Anything used by more than one screen lives here. Screens in
//! [`super::screens`] only assemble these bricks; they carry neither their own
//! colours nor their own geometry.
//!
//! Convention: a widget function returns an [`egui::Response`] or a `bool`
//! ("clicked this frame") and takes state by `&mut`. No command queues — this
//! is immediate mode, values change in place.

use egui::{Align, Layout, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};

use super::theme::Theme;

/// Button width in vertical menus.
pub const MENU_BUTTON_WIDTH: f32 = 260.0;
/// Button height in vertical menus.
pub const MENU_BUTTON_HEIGHT: f32 = 38.0;

// ----------------------------------------------------------------- containers

/// Full-screen layer over the world: dims the frame and yields a centred column.
///
/// Used by the main menu. Takes the root `ui` from `Context::run_ui`, because in
/// egui 0.36 panels work with an [`egui::Ui`] rather than with the context.
pub fn fullscreen<R>(ui: &mut Ui, theme: &Theme, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = egui::Frame::new().fill(theme.backdrop);
    egui::CentralPanel::default()
        .frame(frame)
        .show(ui, |ui| centered_column(ui, width, add))
        .inner
}

/// A fixed-width column centred in the available space.
///
/// egui has no built-in vertical centring: eat half of the free height with a
/// spacer and hand the rest to the content.
pub fn centered_column<R>(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let available = ui.available_height();
    ui.vertical_centered(|ui| {
        ui.set_max_width(width);
        ui.add_space((available * 0.5 - 200.0).max(0.0));
        add(ui)
    })
    .inner
}

/// What happened to the modal window this frame.
pub struct OverlayResponse<R> {
    /// Value returned by the content.
    pub inner: R,
    /// The user clicked outside the window or pressed Esc.
    pub dismissed: bool,
}

/// A centred modal window with a dimmed backdrop.
///
/// Input under the backdrop is blocked, so the world below never sees the clicks.
pub struct Overlay {
    id: egui::Id,
    width: f32,
}

impl Overlay {
    pub fn new(id: impl std::hash::Hash + std::fmt::Debug) -> Self {
        Self {
            id: egui::Id::new(id),
            width: 380.0,
        }
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn show<R>(
        self,
        ctx: &egui::Context,
        theme: &Theme,
        add: impl FnOnce(&mut Ui) -> R,
    ) -> OverlayResponse<R> {
        // Shrink the window on a small screen rather than spilling it over the
        // edges; what the content then does with the narrower column is its
        // own business (scroll areas, wrapping rows).
        let screen_width = ctx.content_rect().width();
        let width = self.width.min((screen_width - 32.0).max(180.0));
        let response = egui::Modal::new(self.id)
            .backdrop_color(theme.backdrop)
            .frame(theme.panel_frame())
            .show(ctx, |ui| {
                ui.set_width(width);
                add(ui)
            });
        // `should_close` must be read before the response is destructured.
        let dismissed = response.should_close();
        OverlayResponse {
            inner: response.inner,
            dismissed,
        }
    }
}

// ---------------------------------------------------------------------- text

/// Large screen title.
pub fn title(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(RichText::new(text).size(30.0).color(theme.text).strong());
}

/// Section subheading with space above it.
pub fn heading(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).size(15.0).color(theme.accent).strong());
    ui.add_space(2.0);
}

/// Dimmed hint text.
pub fn hint(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(theme.text_dim));
}

// ------------------------------------------------------------------- buttons

/// Vertical-menu button spanning the column width.
pub fn menu_button(ui: &mut Ui, label: &str) -> bool {
    button_sized(
        ui,
        Vec2::new(MENU_BUTTON_WIDTH, MENU_BUTTON_HEIGHT),
        label,
        None,
    )
}

/// Accent-coloured menu button, for the primary action of a screen.
pub fn menu_button_primary(ui: &mut Ui, theme: &Theme, label: &str) -> bool {
    button_sized(
        ui,
        Vec2::new(MENU_BUTTON_WIDTH, MENU_BUTTON_HEIGHT),
        label,
        Some(theme.accent.gamma_multiply(0.75)),
    )
}

/// Menu button in the destructive colour: quit, reset, delete.
pub fn menu_button_danger(ui: &mut Ui, theme: &Theme, label: &str) -> bool {
    button_sized(
        ui,
        Vec2::new(MENU_BUTTON_WIDTH, MENU_BUTTON_HEIGHT),
        label,
        Some(theme.danger.gamma_multiply(0.7)),
    )
}

fn button_sized(ui: &mut Ui, size: Vec2, label: &str, fill: Option<egui::Color32>) -> bool {
    let mut button = egui::Button::new(RichText::new(label).size(15.0));
    if let Some(fill) = fill {
        button = button.fill(fill);
    }
    ui.add_sized(size, button).clicked()
}

// -------------------------------------------------------------- setting rows

/// A "label left, widget right" row, uniform across the whole interface.
///
/// Returns whatever `add` returned, usually the widget's [`Response`].
pub fn row<R>(ui: &mut Ui, theme: &Theme, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut inner = None;
    ui.horizontal(|ui| {
        ui.set_min_height(24.0);
        ui.label(RichText::new(label).color(theme.text_dim));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            inner = Some(add(ui));
        });
    });
    inner.expect("row body always runs")
}

/// Numeric setting on a slider. Works with any number (`f32`, `i32`, `u32`, …).
pub fn slider_row<T: egui::emath::Numeric>(
    ui: &mut Ui,
    theme: &Theme,
    label: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
) -> Response {
    row(ui, theme, label, |ui| {
        ui.add(egui::Slider::new(value, range))
    })
}

/// Boolean toggle setting.
pub fn toggle_row(ui: &mut Ui, theme: &Theme, label: &str, value: &mut bool) -> Response {
    row(ui, theme, label, |ui| ui.checkbox(value, ""))
}

/// Read-only row: seed, world height, statistics counters.
pub fn info_row(ui: &mut Ui, theme: &Theme, label: &str, value: impl Into<String>) {
    row(ui, theme, label, |ui| {
        ui.label(RichText::new(value.into()).color(theme.text).monospace())
    });
}

/// The setting change is finished and may now be applied.
///
/// A slider changes dozens of times per second while dragged. Expensive effects
/// (chunk rebuilds, server requests) must fire once — on release or on a
/// keyboard edit, never mid-drag.
pub fn committed(response: &Response) -> bool {
    response.drag_stopped() || (response.changed() && !response.dragged())
}

// --------------------------------------------------------------------- slots

/// Slot size for a `columns`-wide grid: the base size, shrunk on narrow
/// screens so the grid never runs off the edge.
pub fn grid_slot_size(ctx: &egui::Context, base: f32, columns: usize) -> f32 {
    let fits = (ctx.content_rect().width() - 56.0) / columns.max(1) as f32;
    fits.min(base).max(24.0)
}

/// An item cell: background, border, block icon, count and hotkey number.
///
/// Shared by the hotbar, the backpack and the block palette, hence the options.
pub struct Slot<'a> {
    size: f32,
    selected: bool,
    hovered: bool,
    icon: Option<egui::Image<'a>>,
    count: Option<u16>,
    hotkey: Option<usize>,
}

impl<'a> Slot<'a> {
    pub fn new(size: f32) -> Self {
        Self {
            size,
            selected: false,
            hovered: false,
            icon: None,
            count: None,
            hotkey: None,
        }
    }

    /// Highlight as selected.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Highlight as hovered, decided by the caller.
    ///
    /// The cell's own response cannot be trusted for this: inside a drag
    /// source, the outer drag interaction steals the hover from the inner
    /// widget, so the caller passes what it knows (one frame of latency is
    /// invisible on a highlight).
    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    /// Block image; `None` means an empty cell.
    pub fn icon(mut self, icon: Option<egui::Image<'a>>) -> Self {
        self.icon = icon;
        self
    }

    /// Stack size; shown from two upwards.
    pub fn count(mut self, count: u16) -> Self {
        self.count = Some(count);
        self
    }

    /// Hotkey digit in the corner (1..=9).
    pub fn hotkey(mut self, slot_index: usize) -> Self {
        self.hotkey = Some(slot_index + 1);
        self
    }

    pub fn show(self, ui: &mut Ui, theme: &Theme) -> Response {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::splat(self.size), Sense::click_and_drag());
        if !ui.is_rect_visible(rect) {
            return response;
        }

        let hovered = response.hovered() || self.hovered;
        let fill = if self.selected {
            theme.accent.gamma_multiply(0.3)
        } else if hovered {
            theme.slot_hover
        } else {
            theme.slot
        };
        let stroke = if self.selected {
            Stroke::new(2.0, theme.accent)
        } else if hovered {
            // A visible hover ring: the fill shift alone is too subtle over a
            // dark panel, and this is what tells "this cell is listening".
            Stroke::new(1.5, theme.text.gamma_multiply(0.65))
        } else {
            Stroke::new(1.0, theme.panel_border)
        };

        let painter = ui.painter().clone();
        painter.rect_filled(rect, theme.corner(), fill);
        painter.rect_stroke(rect, theme.corner(), stroke, StrokeKind::Inside);

        if let Some(icon) = self.icon {
            let inner = rect.shrink(self.size * 0.16);
            ui.put(inner, icon.fit_to_exact_size(inner.size()));
        }
        if let Some(count) = self.count.filter(|count| *count > 1) {
            painter.text(
                rect.right_bottom() + Vec2::new(-3.0, -2.0),
                egui::Align2::RIGHT_BOTTOM,
                count.to_string(),
                egui::FontId::monospace(11.0),
                theme.text,
            );
        }
        if let Some(hotkey) = self.hotkey {
            painter.text(
                rect.left_top() + Vec2::new(3.0, 1.0),
                egui::Align2::LEFT_TOP,
                hotkey.to_string(),
                egui::FontId::monospace(10.0),
                theme.text_dim,
            );
        }
        response
    }
}
