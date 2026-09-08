//! Interface palette and style.
//!
//! The theme is applied to the [`egui::Context`] once at startup ([`Theme::apply`])
//! and afterwards serves as the colour source for widgets we paint ourselves —
//! inventory slots, frames, selection highlights.

use egui::{Color32, CornerRadius, Margin, Stroke};

/// Colours and metrics for the whole interface.
///
/// Change it here and it changes everywhere. Screens must not hardcode colours.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    /// Dimming behind modal screens.
    pub backdrop: Color32,
    /// Panel and window fill.
    pub panel: Color32,
    /// Panel outline.
    pub panel_border: Color32,
    /// Button background at rest.
    pub widget: Color32,
    /// Button background under the cursor.
    pub widget_hover: Color32,
    /// Background of a pressed button.
    pub widget_active: Color32,
    /// Accent: selection, sliders, active slot.
    pub accent: Color32,
    /// Primary text.
    pub text: Color32,
    /// Secondary text: labels, hints.
    pub text_dim: Color32,
    /// Destructive actions: quit, delete.
    pub danger: Color32,
    /// Background of an empty inventory slot.
    pub slot: Color32,
    /// Slot background under the cursor.
    pub slot_hover: Color32,
    /// Corner radius, pixels.
    pub radius: u8,
    /// Panel inner padding, pixels.
    pub padding: i8,
}

impl Default for Theme {
    fn default() -> Self {
        Self::DARK
    }
}

impl Theme {
    /// Default dark theme.
    pub const DARK: Self = Self {
        backdrop: Color32::from_rgba_premultiplied(0, 0, 0, 168),
        panel: Color32::from_rgb(24, 26, 31),
        panel_border: Color32::from_rgb(52, 57, 66),
        widget: Color32::from_rgb(38, 42, 50),
        widget_hover: Color32::from_rgb(52, 58, 69),
        widget_active: Color32::from_rgb(64, 72, 86),
        accent: Color32::from_rgb(104, 168, 96),
        text: Color32::from_rgb(228, 231, 236),
        text_dim: Color32::from_rgb(146, 152, 163),
        danger: Color32::from_rgb(188, 92, 84),
        slot: Color32::from_rgb(31, 34, 41),
        slot_hover: Color32::from_rgb(62, 72, 88),
        radius: 5,
        padding: 14,
    };

    /// Corner radius in the shape egui expects.
    pub fn corner(&self) -> CornerRadius {
        CornerRadius::same(self.radius)
    }

    /// Frame for large panels and modal windows.
    pub fn panel_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.panel)
            .stroke(Stroke::new(1.0, self.panel_border))
            .corner_radius(self.corner())
            .inner_margin(Margin::same(self.padding))
    }

    /// Unfilled frame, for grouping inside an existing panel.
    pub fn group_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .stroke(Stroke::new(1.0, self.panel_border))
            .corner_radius(self.corner())
            .inner_margin(Margin::same(8))
    }

    /// A light frame for permanent overlays: the hotbar, the chat log.
    ///
    /// Solid panels read as slabs bolted onto the world when they sit on
    /// screen for hours; these are barely-there translucent sheets that keep
    /// text legible without boxing the view in.
    pub fn hud_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(Color32::from_rgba_premultiplied(14, 16, 20, 96))
            .stroke(Stroke::new(1.0, self.panel_border.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::same(6))
    }

    /// Writes the theme into the egui context. Called once during setup.
    pub fn apply(&self, ctx: &egui::Context) {
        ctx.all_styles_mut(|style| {
            let v = &mut style.visuals;
            v.dark_mode = true;
            v.panel_fill = self.panel;
            v.window_fill = self.panel;
            v.window_stroke = Stroke::new(1.0, self.panel_border);
            v.window_corner_radius = self.corner();
            v.extreme_bg_color = self.slot;
            v.override_text_color = Some(self.text);
            v.selection.bg_fill = self.accent.gamma_multiply(0.55);
            v.selection.stroke = Stroke::new(1.0, self.text);
            v.window_shadow = egui::Shadow::NONE;
            v.popup_shadow = egui::Shadow::NONE;

            let widgets = &mut v.widgets;
            widgets.noninteractive.bg_fill = self.panel;
            widgets.noninteractive.weak_bg_fill = self.panel;
            widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.panel_border);
            widgets.noninteractive.fg_stroke = Stroke::new(1.0, self.text_dim);
            widgets.noninteractive.corner_radius = self.corner();

            for (widget, fill) in [
                (&mut widgets.inactive, self.widget),
                (&mut widgets.hovered, self.widget_hover),
                (&mut widgets.active, self.widget_active),
                (&mut widgets.open, self.widget_hover),
            ] {
                widget.bg_fill = fill;
                widget.weak_bg_fill = fill;
                widget.bg_stroke = Stroke::new(1.0, self.panel_border);
                widget.fg_stroke = Stroke::new(1.0, self.text);
                widget.corner_radius = self.corner();
            }
            widgets.hovered.bg_stroke = Stroke::new(1.0, self.accent);
            widgets.active.bg_stroke = Stroke::new(1.0, self.accent);

            let spacing = &mut style.spacing;
            spacing.item_spacing = egui::vec2(8.0, 7.0);
            spacing.button_padding = egui::vec2(10.0, 6.0);
            spacing.slider_width = 160.0;
            spacing.indent = 14.0;
            // Half a second of wait makes hover tooltips feel broken; the
            // inventory lives on them.
            style.interaction.tooltip_delay = 0.05;
        });
    }
}
