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

pub mod chat;
pub mod commands;
pub mod icons;
pub mod inventory;
pub mod screens;
pub mod theme;
pub mod widgets;

use crossbeam_channel::Sender;
use lympha_core::config::EngineConfig;
use lympha_core::localization::Localization;
use lympha_core::worlds::{GameMode, WorldEntry};
use lympha_protocol::ClientMessage;
use lympha_world::block::BlockRegistry;

use crate::health::Vitals;

pub use chat::Chat;
pub use icons::BlockIcons;
pub use inventory::{Inventory, ItemStack, SlotRef};
pub use theme::Theme;

/// A screen that can sit on the navigation stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// Start screen, shown before entering the world.
    MainMenu,
    /// The list of saved worlds.
    Worlds,
    /// The form for making a new world.
    CreateWorld,
    /// Esc menu over a running game.
    Pause,
    /// Shown after health reaches zero; the only way out is to respawn.
    Death,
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
#[derive(Debug, Clone, PartialEq)]
pub enum UiAction {
    /// Close the game.
    Quit,
    /// Load a saved world by directory name.
    OpenWorld { slug: String },
    /// Make a new world. A seed of `None` means pick one.
    CreateWorld {
        name: String,
        seed: Option<u64>,
        game_mode: GameMode,
    },
    /// Delete a saved world, permanently.
    DeleteWorld { slug: String },
    /// Save the open world and go back to the menu.
    LeaveWorld,
    /// Re-read the saves directory.
    RefreshWorlds,
    /// Set the time of day, 0..1.
    SetTime(f32),
    /// Write every changed column now.
    SaveWorld,
    /// Move the player.
    Teleport([f32; 3]),
    /// Go back to where the world started.
    GoToSpawn,
    /// Switch the rules of play.
    SetGameMode(GameMode),
    /// Rebuild the body at the world spawn after dying.
    Respawn,
    /// Put blocks into the inventory.
    Give { block: u16, count: u16 },
    /// Empty the chat log.
    ClearChat,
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
    /// Maximum length of a shadow ray, in blocks. Short rays are cheap but
    /// let distant terrain keep sunlit stripes it should not have.
    pub shadow_distance: i32,
    /// Angular radius of the sun for the penumbra, as a tangent. 0.0 keeps
    /// even the soft setting hard-edged.
    pub shadow_softness: f32,
    /// Screen-space reflections on water. Water without them still reflects the
    /// sky, and costs about as much as any other surface.
    pub reflections: bool,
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
            shadow_distance: lympha_render::DEFAULT_SHADOW_DISTANCE as i32,
            shadow_softness: lympha_render::DEFAULT_SHADOW_SPREAD,
            reflections: true,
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

/// Which tab of the inventory screen is open.
///
/// The block tabs mirror [`lympha_world::block::BlockCategory`]; `All` and
/// `Mods` are views the category enum has no counterpart for, and `Backpack`
/// swaps the palette out for the item grids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteTab {
    Backpack,
    All,
    Nature,
    Stone,
    Wood,
    Building,
    Plants,
    Light,
    Mods,
}

impl PaletteTab {
    /// The row of tabs as they are drawn, minus `Mods`, which only appears
    /// when a mod has actually registered something.
    pub const ROW: [PaletteTab; 8] = [
        PaletteTab::Backpack,
        PaletteTab::All,
        PaletteTab::Nature,
        PaletteTab::Stone,
        PaletteTab::Wood,
        PaletteTab::Building,
        PaletteTab::Plants,
        PaletteTab::Light,
    ];

    /// Localization key for the tab label.
    pub fn loc_key(self) -> &'static str {
        match self {
            PaletteTab::Backpack => "ui.tab_backpack",
            PaletteTab::All => "ui.tab_all",
            PaletteTab::Nature => "ui.tab_nature",
            PaletteTab::Stone => "ui.tab_stone",
            PaletteTab::Wood => "ui.tab_wood",
            PaletteTab::Building => "ui.tab_building",
            PaletteTab::Plants => "ui.tab_plants",
            PaletteTab::Light => "ui.tab_light",
            PaletteTab::Mods => "ui.tab_mods",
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
    /// Time of day, 0..1, so `/time` can report it.
    pub day_fraction: f32,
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
    /// The player's vitals, when in a world; the HUD hearts read it. `None`
    /// outside a world and in headless tests.
    pub vitals: Option<&'a Vitals>,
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
    /// Open tab of the inventory screen. `None` until first opened; resolved
    /// from the game mode, so survival lands on the backpack and creative on
    /// the palette.
    pub palette_tab: Option<PaletteTab>,
    /// Last tick rate sent to the server, so a slider drag does not spam it.
    pub sent_tick_rate: u32,
    /// The chat log and its input line.
    pub chat: Chat,
    /// A line submitted this frame, waiting for the client to run it.
    ///
    /// Drawing cannot run a command itself: the command context borrows fields
    /// of this very struct, and the client is where the result is applied.
    pub pending_chat: Option<String>,
    /// Saved worlds as last read from disk.
    pub worlds: Vec<WorldEntry>,
    /// Set when the list on disk may have changed and needs re-reading.
    pub worlds_dirty: bool,
    /// Name of the world being played, for the title and for `/seed`.
    pub world_name: String,
    /// Rules currently in force.
    pub game_mode: GameMode,
    /// Whether a world is open. Gameplay screens and commands depend on it.
    pub in_world: bool,
    /// Draft name for the world being created.
    pub new_world_name: String,
    /// Draft seed. Empty means pick one at random.
    pub new_world_seed: String,
    /// Draft game mode.
    pub new_world_mode: GameMode,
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
            palette_tab: None,
            sent_tick_rate: tick_rate,
            chat: Chat::new(),
            pending_chat: None,
            worlds: Vec::new(),
            worlds_dirty: true,
            world_name: String::new(),
            game_mode: GameMode::default(),
            in_world: false,
            new_world_name: String::new(),
            new_world_seed: String::new(),
            new_world_mode: GameMode::default(),
        }
    }

    /// Whether the world should be taking the mouse and the movement keys.
    ///
    /// Distinct from [`UiState::is_gameplay`]: chat leaves the world on screen
    /// and running, but the keyboard belongs to the input line while it is open.
    pub fn world_has_input(&self) -> bool {
        self.is_gameplay() && !self.chat.open
    }

    /// Run one line of chat, printing whatever it has to say.
    ///
    /// Returns the actions it asked for; the client is what carries them out.
    pub fn run_chat_line(&mut self, line: &str, cx: &commands::CommandContext<'_>) -> Vec<UiAction> {
        self.chat.push(chat::Source::Player, line);
        let outcome = commands::run(line, cx);
        for reply in outcome.replies {
            self.chat.say(reply);
        }
        for error in outcome.errors {
            self.chat.error(error);
        }
        outcome.actions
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
    ///
    /// Opening the world list marks it for a re-read, so a world created or
    /// deleted elsewhere shows up without a restart.
    pub fn push(&mut self, screen: Screen) {
        if screen == Screen::Worlds {
            self.worlds_dirty = true;
        }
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
        // Chat first: it is an overlay, so escape closes it before it touches
        // the screen stack underneath.
        if self.chat.open {
            self.chat.close();
            return;
        }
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
    if state.in_world {
        screens::hud(&ctx, cx, state);
    }

    match state.screen() {
        None => {}
        Some(Screen::MainMenu) => screens::main_menu(ui, cx, state),
        Some(Screen::Worlds) => screens::worlds(&ctx, cx, state),
        Some(Screen::CreateWorld) => screens::create_world(&ctx, cx, state),
        Some(Screen::Pause) => screens::pause(&ctx, cx, state),
        Some(Screen::Death) => screens::death(&ctx, cx, state),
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
            day_fraction: 0.25,
        };
        let ctx = egui::Context::default();
        let mut state = UiState::new(&registry, 20);
        let mut settings = Settings::from_config(&EngineConfig::default());

        for screen in [
            Some(Screen::MainMenu),
            Some(Screen::Worlds),
            Some(Screen::CreateWorld),
            Some(Screen::Pause),
            Some(Screen::Death),
            Some(Screen::Settings),
            Some(Screen::Inventory),
            None,
        ] {
            // The inventory draws once per tab, so a broken palette view cannot
            // hide behind the default one. Every screen also runs twice — on a
            // roomy window and on a small one, which is what the responsive
            // sizing has to survive.
            let tabs: Vec<PaletteTab> = if screen == Some(Screen::Inventory) {
                PaletteTab::ROW
                    .into_iter()
                    .chain([PaletteTab::Mods])
                    .collect()
            } else {
                vec![PaletteTab::All]
            };
            for tab in tabs {
                state.palette_tab = Some(tab);
                for size in [egui::vec2(1280.0, 720.0), egui::vec2(560.0, 430.0)] {
                    draw_one_screen(
                        &ctx,
                        &registry,
                        &loc,
                        &to_server,
                        &stats,
                        &mut state,
                        &mut settings,
                        screen,
                        size,
                    );
                }
            }
        }
    }

    /// Draws one screen through a headless egui context, asserting shapes came out.
    #[allow(clippy::too_many_arguments)]
    fn draw_one_screen(
        ctx: &egui::Context,
        registry: &BlockRegistry,
        loc: &Localization,
        to_server: &crossbeam_channel::Sender<ClientMessage>,
        stats: &StatsSnapshot,
        state: &mut UiState,
        settings: &mut Settings,
        screen: Option<Screen>,
        size: egui::Vec2,
    ) {
        state.stack = screen.into_iter().collect();
        state.show_debug = true;
        state.in_world = screen != Some(Screen::MainMenu);
        state.chat.open = screen.is_none();
        state.chat.say("a line in the log");
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), size)),
            ..Default::default()
        };
        let vitals = crate::health::Vitals::full();
        let mut output = ctx.run_ui(input, |ui| {
            let cx = UiContext {
                loc,
                registry,
                icons: None,
                stats,
                to_server,
                vitals: Some(&vitals),
            };
            draw(ui, &cx, state, settings);
        });
        assert!(!output.shapes.is_empty(), "{screen:?} produced no shapes");
        // The font atlas arrives as a texture delta; a real client uploads it,
        // and epaint panics if one is dropped unhandled.
        output.textures_delta.clear();
    }

    #[test]
    fn chat_takes_the_keyboard_without_closing_the_world() {
        // Chat is an overlay: the world stays on screen and keeps running, but
        // the movement keys and the mouse belong to the input line.
        let mut state = state();
        state.close_all();
        assert!(state.is_gameplay() && state.world_has_input());
        state.chat.open_with("/");
        assert!(
            state.is_gameplay(),
            "the world is still the active screen"
        );
        assert!(!state.world_has_input(), "but it no longer has the keyboard");
        state.on_escape();
        assert!(!state.chat.open, "escape closes chat first");
        assert!(
            state.is_gameplay(),
            "and does not also open the pause menu"
        );
    }

    #[test]
    fn a_chat_line_is_logged_with_whatever_it_replies() {
        let registry = BlockRegistry::builtin();
        let mut state = state();
        let context = commands::CommandContext {
            registry: &registry,
            game_mode: GameMode::Creative,
            world_name: "Test",
            seed: 99,
            position: [0.0; 3],
            day_fraction: 0.25,
            fps: 60.0,
            tps: 20.0,
            in_world: true,
        };
        let actions = state.run_chat_line("/seed", &context);
        assert!(actions.is_empty());
        let lines: Vec<String> = state.chat.visible().map(|l| l.text.clone()).collect();
        assert_eq!(lines[0], "/seed", "what was typed is echoed");
        assert!(lines[1].contains("99"), "and the answer follows: {lines:?}");

        let actions = state.run_chat_line("/gamemode survival", &context);
        assert_eq!(actions, vec![UiAction::SetGameMode(GameMode::Survival)]);
    }

    #[test]
    fn opening_the_world_list_asks_for_a_fresh_read() {
        // A world made or deleted from another screen has to show up without a
        // restart, so entering the list always marks it stale.
        let mut state = state();
        state.worlds_dirty = false;
        state.push(Screen::Worlds);
        assert!(state.worlds_dirty);
    }

    #[test]
    fn actions_are_drained_once() {
        let mut state = state();
        state.request(UiAction::Quit);
        assert_eq!(state.take_actions(), vec![UiAction::Quit]);
        assert!(state.take_actions().is_empty());
    }
}
