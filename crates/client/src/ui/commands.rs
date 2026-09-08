//! Slash commands typed into the chat.
//!
//! Parsing is kept apart from the client so it can be tested without a window,
//! a server or a GPU: [`run`] takes a line and a snapshot of the world, and
//! returns what to say back plus what to ask the rest of the engine to do.
//! Nothing here touches state directly.

use lympha_core::worlds::GameMode;
use lympha_world::block::BlockRegistry;

use super::UiAction;

/// What the command runner can see. A snapshot, never a handle.
pub struct CommandContext<'a> {
    pub registry: &'a BlockRegistry,
    pub game_mode: GameMode,
    pub world_name: &'a str,
    pub seed: u64,
    pub position: [f32; 3],
    pub day_fraction: f32,
    pub fps: f32,
    pub tps: f32,
    pub in_world: bool,
}

/// What a command wants to happen.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Lines to print into the chat.
    pub replies: Vec<String>,
    /// Lines to print as errors.
    pub errors: Vec<String>,
    /// Things for the client to carry out.
    pub actions: Vec<UiAction>,
}

impl Outcome {
    fn say(mut self, text: impl Into<String>) -> Self {
        self.replies.push(text.into());
        self
    }

    fn fail(mut self, text: impl Into<String>) -> Self {
        self.errors.push(text.into());
        self
    }

    fn act(mut self, action: UiAction) -> Self {
        self.actions.push(action);
        self
    }
}

/// Name and one-line summary of every command, for `/help`.
pub const COMMANDS: [(&str, &str); 11] = [
    ("/help", "list the commands"),
    ("/gamemode <survival|creative>", "switch the rules"),
    ("/tp <x> <y> <z>", "move to a position"),
    ("/spawn", "go back to where the world started"),
    ("/give <block> [count]", "put blocks in the hotbar"),
    ("/time <day|noon|dusk|night|0..1>", "set the time of day"),
    ("/seed", "show the world seed"),
    ("/save", "write the world to disk now"),
    ("/tps", "show frame and tick rate"),
    ("/clear", "empty the chat log"),
    ("/quit", "leave the world"),
];

fn parse_number(text: &str) -> Option<f32> {
    text.parse::<f32>().ok().filter(|value| value.is_finite())
}

/// Run one chat line.
///
/// A line that does not start with a slash is not a command; it is echoed as
/// chat, which is what makes the log usable as a scratch pad in single player.
pub fn run(line: &str, cx: &CommandContext<'_>) -> Outcome {
    let line = line.trim();
    if line.is_empty() {
        return Outcome::default();
    }
    if !line.starts_with('/') {
        return Outcome::default().say(line);
    }
    let mut parts = line[1..].split_whitespace();
    let Some(name) = parts.next() else {
        return Outcome::default().fail("type a command after the slash");
    };
    let args: Vec<&str> = parts.collect();
    let out = Outcome::default();

    match name.to_ascii_lowercase().as_str() {
        "help" | "?" => {
            let mut out = out.say("commands:");
            for (usage, summary) in COMMANDS {
                out = out.say(format!("  {usage} - {summary}"));
            }
            out
        }
        "gamemode" | "gm" => {
            let Some(argument) = args.first() else {
                return out.say(format!("game mode is {}", cx.game_mode));
            };
            match GameMode::parse(argument) {
                Some(mode) if mode == cx.game_mode => out.say(format!("already in {mode}")),
                Some(mode) => out
                    .say(format!("game mode set to {mode}"))
                    .act(UiAction::SetGameMode(mode)),
                None => out.fail(format!("unknown game mode `{argument}`")),
            }
        }
        "tp" | "teleport" => {
            if !cx.in_world {
                return out.fail("no world is open");
            }
            if args.len() != 3 {
                return out.fail("usage: /tp <x> <y> <z>");
            }
            let parsed: Option<Vec<f32>> = args.iter().map(|a| parse_number(a)).collect();
            match parsed {
                Some(values) => {
                    let target = [values[0], values[1], values[2]];
                    out.say(format!(
                        "teleported to {:.1}, {:.1}, {:.1}",
                        target[0], target[1], target[2]
                    ))
                    .act(UiAction::Teleport(target))
                }
                None => out.fail("coordinates must be numbers"),
            }
        }
        "spawn" => {
            if !cx.in_world {
                return out.fail("no world is open");
            }
            out.say("returning to spawn").act(UiAction::GoToSpawn)
        }
        "give" => {
            let Some(block_name) = args.first() else {
                return out.fail("usage: /give <block> [count]");
            };
            let Some(id) = cx.registry.by_name(block_name) else {
                return out.fail(format!("no block called `{block_name}`"));
            };
            let count = match args.get(1) {
                Some(text) => match text.parse::<u16>() {
                    Ok(value) if value > 0 => value,
                    _ => return out.fail("count must be a number above zero"),
                },
                None => 64,
            };
            out.say(format!("gave {count} x {block_name}")).act(UiAction::Give {
                block: id.0,
                count,
            })
        }
        "time" => {
            if !cx.in_world {
                return out.fail("no world is open");
            }
            let Some(argument) = args.first() else {
                return out.say(format!("time is {:.2}", cx.day_fraction));
            };
            // Named times first, so `/time night` works without knowing that the
            // day runs from 0 to 1 with noon at a quarter past.
            let fraction = match argument.to_ascii_lowercase().as_str() {
                "dawn" | "sunrise" => Some(0.02),
                "morning" => Some(0.15),
                "day" | "noon" => Some(0.25),
                "afternoon" => Some(0.38),
                "dusk" | "sunset" => Some(0.5),
                "night" | "midnight" => Some(0.75),
                other => parse_number(other).map(|value| value.rem_euclid(1.0)),
            };
            match fraction {
                Some(value) => out
                    .say(format!("time set to {value:.2}"))
                    .act(UiAction::SetTime(value)),
                None => out.fail(format!("unknown time `{argument}`")),
            }
        }
        "seed" => out.say(format!("seed for `{}` is {}", cx.world_name, cx.seed)),
        "save" => {
            if !cx.in_world {
                return out.fail("no world is open");
            }
            out.act(UiAction::SaveWorld)
        }
        "tps" => out.say(format!(
            "{:.0} fps, {:.1} tps, at {:.0}, {:.0}, {:.0}",
            cx.fps, cx.tps, cx.position[0], cx.position[1], cx.position[2]
        )),
        "clear" => out.act(UiAction::ClearChat),
        "quit" | "leave" => {
            if !cx.in_world {
                return out.fail("no world is open");
            }
            out.act(UiAction::LeaveWorld)
        }
        other => out.fail(format!("unknown command `/{other}`; try /help")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> BlockRegistry {
        BlockRegistry::builtin()
    }

    fn context(registry: &BlockRegistry) -> CommandContext<'_> {
        CommandContext {
            registry,
            game_mode: GameMode::Creative,
            world_name: "Test",
            seed: 4242,
            position: [1.0, 2.0, 3.0],
            day_fraction: 0.25,
            fps: 240.0,
            tps: 20.0,
            in_world: true,
        }
    }

    #[test]
    fn plain_text_is_chat_not_a_command() {
        let registry = registry();
        let out = run("hello there", &context(&registry));
        assert_eq!(out.replies, vec!["hello there"]);
        assert!(out.actions.is_empty());
    }

    #[test]
    fn an_unknown_command_says_so_instead_of_doing_nothing() {
        let registry = registry();
        let out = run("/fly", &context(&registry));
        assert!(out.actions.is_empty());
        assert_eq!(out.errors.len(), 1);
        assert!(out.errors[0].contains("/fly"), "{:?}", out.errors);
    }

    #[test]
    fn gamemode_reports_and_switches() {
        let registry = registry();
        let cx = context(&registry);
        assert!(run("/gamemode", &cx).replies[0].contains("creative"));
        let out = run("/gm survival", &cx);
        assert_eq!(out.actions, vec![UiAction::SetGameMode(GameMode::Survival)]);
        let out = run("/gm creative", &cx);
        assert!(out.actions.is_empty(), "switching to the current mode is a no-op");
        assert!(!run("/gm spectator", &cx).errors.is_empty());
    }

    #[test]
    fn teleport_needs_three_numbers() {
        let registry = registry();
        let cx = context(&registry);
        assert!(!run("/tp 1 2", &cx).errors.is_empty());
        assert!(!run("/tp a b c", &cx).errors.is_empty());
        let out = run("/tp 10 70 -20", &cx);
        assert_eq!(out.actions, vec![UiAction::Teleport([10.0, 70.0, -20.0])]);
    }

    #[test]
    fn give_resolves_block_names_and_defaults_to_a_stack() {
        let registry = registry();
        let cx = context(&registry);
        let stone = registry.by_name("stone").unwrap().0;
        assert_eq!(
            run("/give stone", &cx).actions,
            vec![UiAction::Give {
                block: stone,
                count: 64
            }]
        );
        assert_eq!(
            run("/give stone 5", &cx).actions,
            vec![UiAction::Give {
                block: stone,
                count: 5
            }]
        );
        assert!(!run("/give unobtanium", &cx).errors.is_empty());
        assert!(!run("/give stone 0", &cx).errors.is_empty());
    }

    #[test]
    fn time_takes_names_as_well_as_numbers() {
        let registry = registry();
        let cx = context(&registry);
        assert_eq!(run("/time night", &cx).actions, vec![UiAction::SetTime(0.75)]);
        assert_eq!(run("/time 0.5", &cx).actions, vec![UiAction::SetTime(0.5)]);
        // Out of range wraps rather than failing: 1.25 is a quarter past dawn.
        assert_eq!(run("/time 1.25", &cx).actions, vec![UiAction::SetTime(0.25)]);
        assert!(!run("/time teatime", &cx).errors.is_empty());
    }

    #[test]
    fn world_commands_refuse_to_run_from_the_menu() {
        let registry = registry();
        let mut cx = context(&registry);
        cx.in_world = false;
        for line in ["/tp 1 2 3", "/save", "/time day", "/spawn", "/quit"] {
            let out = run(line, &cx);
            assert!(out.actions.is_empty(), "{line} acted with no world open");
            assert!(!out.errors.is_empty(), "{line} failed silently");
        }
        // These are answerable anywhere.
        assert!(!run("/help", &cx).replies.is_empty());
        assert!(run("/seed", &cx).replies[0].contains("4242"));
    }

    #[test]
    fn help_lists_every_command_it_can_run() {
        let registry = registry();
        let cx = context(&registry);
        let out = run("/help", &cx);
        assert_eq!(out.replies.len(), COMMANDS.len() + 1);
        // Every listed command must actually be understood, or help lies.
        for (usage, _) in COMMANDS {
            let name = usage.split_whitespace().next().unwrap();
            let attempt = run(name, &cx);
            assert!(
                attempt.errors.iter().all(|line| !line.contains("unknown command")),
                "{name} is listed in help but not implemented"
            );
        }
    }
}
