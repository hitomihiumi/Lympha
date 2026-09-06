//! The client interface: navigation, shared state and the single entry point.
//!
//! Layering, from the bottom up:
//!
//! * [`theme`] — colours and metrics, applied to the egui context once;
//! * [`widgets`] — reusable bricks (buttons, setting rows, item slots);
//! * [`icons`] — block pictures cut out of the texture atlas;
//! * [`inventory`] — the item model, independent of drawing;
//! * [`screens`] — the screens themselves, assembled from the bricks above.
//!
//! Screens are a stack, not a flag set: settings can be opened from the main
//! menu and from pause alike, and closing them returns to wherever they were
//! opened from. Adding a screen means one [`Screen`] variant, one function in
//! [`screens`] and one arm in [`draw`].

pub mod icons;
pub mod inventory;
pub mod screens;
pub mod theme;
pub mod widgets;

use crossbeam_channel::Sender;
use lympha_core::config::EngineConfig;
use lympha_core::localization::Localization;
use lympha_protocol::ClientMessage;
use lympha_world::block::BlockRegistry;

pub use icons::BlockIcons;
pub use inventory::{Inventory, ItemStack, SlotRef};
pub use theme::Theme;

/// A screen that can sit on the navigation stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// Start screen, shown before entering the world.
    MainMenu,
    /// Esc menu over a running game.
    Pause,
    /// Settings, reachable from both the main menu and pause.
    Settings,
    /// Inventory: hotbar, backpack and the block palette.
    Inventory,
}

/// Something the interface cannot do on its own.
///
/// Anything the UI can change directly, it changes directly through `&mut` —
/// this enum only carries requests that need resources unavailable inside the
/// egui closure, such as the winit event loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    /// Close the game.
    Quit,
}

/// Player-facing settings edited by the settings screen.
///
/// Gameplay reads these every frame, so writing straight into the struct from a
/// widget is enough — no apply button, no copy of the values.
#[derive(Debug, Clone)]
pub struct Settings {
    pub render_distance: i32,
    pub fov: f32,
    pub vsync: bool,
    pub shadows: bool,
    /// Traced penumbra instead of a hard edge. Costs several rays per pixel.
    pub soft_shadows: bool,
    /// Overall brightness applied before the tonemap. 1.0 is neutral.
    pub exposure: f32,
    /// Glow around bright surfaces. Costs a short chain of half-size passes.
    pub bloom: bool,
    /// Strength of the light the player carries. 0.0 leaves caves pitch dark.
    pub lantern: f32,
    pub sensitivity: f32,
    pub walk_speed: f32,
    pub fly_speed: f32,
    pub boost: f32,
    pub flying: bool,
    pub tick_rate: u32,
}

impl Settings {
    pub fn from_config(config: &EngineConfig) -> Self {
        Self {
            render_distance: config.render_distance.clamp(2, 16) as i32,
            fov: 70.0,
            vsync: config.window.vsync,
            shadows: true,
            soft_shadows: true,
            exposure: 1.0,
            bloom: true,
            lantern: 0.5,
            sensitivity: 1.0,
            walk_speed: 4.3,
            fly_speed: 24.0,
            boost: 3.0,
            flying: false,
            tick_rate: config.tick_rate,
        }
    }
}

/// Read-only numbers the interface shows but never changes.
#[derive(Debug, Clone, Copy)]
pub struct StatsSnapshot {
    pub fps: f32,
    pub tps: f32,
    pub tick: u64,
    pub chunks: usize,
    pub pending: usize,
    pub sections: usize,
    pub drawn: usize,
    pub position: [f32; 3],
    pub yaw_degrees: f32,
    pub pitch_degrees: f32,
    pub seed: u64,
    pub world_height: u32,
}

/// Everything a screen may read but must not own.
///
/// Assembled fresh each frame in the client and passed down by reference, so no
/// screen has to reach back into [`crate::Client`].
pub struct UiContext<'a> {
    pub loc: &'a Localization,
    pub registry: &'a BlockRegistry,
    pub icons: Option<&'a BlockIcons>,
    pub stats: &'a StatsSnapshot,
    pub to_server: &'a Sender<ClientMessage>,
}

impl UiContext<'_> {
    /// Localized block name, falling back to its registry name.
    pub fn block_name(&self, block: u16) -> String {
        if block == 0 || block as usize >= self.registry.len() {
            return String::new();
        }
        let raw = self
            .registry
            .name_of(lympha_world::block::BlockId(block))
            .to_string();
        let key = format!("blocks.{raw}");
        match self.loc.get(&key) {
            Some(text) => text.to_string(),
            None => raw,
        }
    }
}

/// Interface state that survives between frames.
///
/// egui keeps only its own memory (window positions, focus, animations); every
/// value the game cares about lives here.
pub struct UiState {
    stack: Vec<Screen>,
    actions: Vec<UiAction>,
    /// Player inventory; the hotbar is drawn from it and blocks are placed from it.
    pub inventory: Inventory,
    /// Colours and metrics for every screen.
    pub theme: Theme,
    /// Debug statistics panel, toggled with F3.
    pub show_debug: bool,
    /// Search query of the block palette in the inventory.
    pub palette_query: String,
    /// Last tick rate sent to the server, so a slider drag does not spam it.
    pub sent_tick_rate: u32,
}

impl UiState {
    /// Starts on the main menu: the world streams in behind it as a backdrop.
    pub fn new(registry: &BlockRegistry, tick_rate: u32) -> Self {
        Self {
            stack: vec![Screen::MainMenu],
            actions: Vec::new(),
            inventory: Inventory::with_defaults(registry),
            theme: Theme::DARK,
            show_debug: false,
            palette_query: String::new(),
            sent_tick_rate: tick_rate,
        }
    }

    /// Topmost screen, or `None` when the player is in the world.
    pub fn screen(&self) -> Option<Screen> {
        self.stack.last().copied()
    }

    /// No screens open: the world takes the mouse and the keyboard.
    pub fn is_gameplay(&self) -> bool {
        self.stack.is_empty()
    }

    /// Open a screen on top of the current one.
    pub fn push(&mut self, screen: Screen) {
        if self.stack.last() != Some(&screen) {
            self.stack.push(screen);
        }
    }

    /// Close the topmost screen.
    pub fn pop(&mut self) {
        self.stack.pop();
    }

    /// Replace the topmost screen without growing the stack.
    pub fn replace(&mut self, screen: Screen) {
        self.stack.pop();
        self.stack.push(screen);
    }

    /// Close every screen and return to the world.
    pub fn close_all(&mut self) {
        self.stack.clear();
    }

    /// Open a screen, or close it if it is already on top. For toggle keys.
    pub fn toggle(&mut self, screen: Screen) {
        if self.stack.last() == Some(&screen) {
            self.pop();
        } else if self.stack.last() != Some(&Screen::MainMenu) {
            self.push(screen);
        }
    }

    /// Single place where Esc is interpreted.
    ///
    /// In the world it opens pause; inside a screen it goes one level back; on
    /// the main menu it does nothing, so the game is never closed by accident.
    pub fn on_escape(&mut self) {
        match self.stack.last() {
            None => self.push(Screen::Pause),
            Some(Screen::MainMenu) => {}
            Some(_) => self.pop(),
        }
    }

    /// Ask the client for something the interface cannot do itself.
    pub fn request(&mut self, action: UiAction) {
        self.actions.push(action);
    }

    /// Take the accumulated requests; the client drains them once per frame.
    pub fn take_actions(&mut self) -> Vec<UiAction> {
        std::mem::take(&mut self.actions)
    }
}

/// Draws the whole interface. The single entry point called from the client.
///
/// `ui` is the root [`egui::Ui`] from `Context::run_ui`: in egui 0.36 panels
/// need a `Ui`, while windows and modals need a `Context`, and both are
/// reachable from here.
pub fn draw(ui: &mut egui::Ui, cx: &UiContext<'_>, state: &mut UiState, settings: &mut Settings) {
    let ctx = ui.ctx().clone();

    // The HUD lives under every screen except the main menu, so the hotbar stays
    // visible while the inventory or pause is open.
    if state.screen() != Some(Screen::MainMenu) {
        screens::hud(&ctx, cx, state);
    }

    match state.screen() {
        None => {}
        Some(Screen::MainMenu) => screens::main_menu(ui, cx, state),
        Some(Screen::Pause) => screens::pause(&ctx, cx, state),
        Some(Screen::Settings) => screens::settings(&ctx, cx, state, settings),
        Some(Screen::Inventory) => screens::inventory(&ctx, cx, state),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> UiState {
        UiState::new(&BlockRegistry::builtin(), 20)
    }

    #[test]
    fn escape_walks_the_stack_without_leaving_the_main_menu() {
        let mut state = state();
        assert_eq!(state.screen(), Some(Screen::MainMenu));

        state.on_escape();
        assert_eq!(
            state.screen(),
            Some(Screen::MainMenu),
            "main menu ignores Esc"
        );

        state.close_all();
        assert!(state.is_gameplay());

        state.on_escape();
        assert_eq!(state.screen(), Some(Screen::Pause));
        state.push(Screen::Settings);
        state.on_escape();
        assert_eq!(
            state.screen(),
            Some(Screen::Pause),
            "settings return to pause"
        );
        state.on_escape();
        assert!(state.is_gameplay());
    }

    #[test]
    fn toggle_opens_and_closes_but_never_over_the_main_menu() {
        let mut state = state();
        state.toggle(Screen::Inventory);
        assert_eq!(
            state.screen(),
            Some(Screen::MainMenu),
            "blocked on the main menu"
        );

        state.close_all();
        state.toggle(Screen::Inventory);
        assert_eq!(state.screen(), Some(Screen::Inventory));
        state.toggle(Screen::Inventory);
        assert!(state.is_gameplay());
    }

    /// Runs every screen through a headless egui context.
    ///
    /// Catches what the type system cannot: panics in layout, colliding widget
    /// ids, and a screen that silently draws nothing.
    #[test]
    fn every_screen_draws_without_panicking() {
        let registry = BlockRegistry::builtin();
        let loc = Localization::empty();
        let (to_server, _receiver) = crossbeam_channel::unbounded();
        let stats = StatsSnapshot {
            fps: 60.0,
            tps: 20.0,
            tick: 42,
            chunks: 12,
            pending: 1,
            sections: 300,
            drawn: 120,
            position: [8.0, 70.0, 8.0],
            yaw_degrees: 15.0,
            pitch_degrees: -5.0,
            seed: 20260830,
            world_height: 256,
        };
        let ctx = egui::Context::default();
        let mut state = UiState::new(&registry, 20);
        let mut settings = Settings::from_config(&EngineConfig::default());

        for screen in [
            Some(Screen::MainMenu),
            Some(Screen::Pause),
            Some(Screen::Settings),
            Some(Screen::Inventory),
            None,
        ] {
            state.stack = screen.into_iter().collect();
            state.show_debug = true;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1280.0, 720.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let cx = UiContext {
                    loc: &loc,
                    registry: &registry,
                    icons: None,
                    stats: &stats,
                    to_server: &to_server,
                };
                draw(ui, &cx, &mut state, &mut settings);
            });
            assert!(!output.shapes.is_empty(), "{screen:?} produced no shapes");
            // The font atlas arrives as a texture delta; a real client uploads it,
            // and epaint panics if one is dropped unhandled.
            output.textures_delta.clear();
        }
    }

    #[test]
    fn actions_are_drained_once() {
        let mut state = state();
        state.request(UiAction::Quit);
        assert_eq!(state.take_actions(), vec![UiAction::Quit]);
        assert!(state.take_actions().is_empty());
    }
}
