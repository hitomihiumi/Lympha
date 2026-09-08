//! Saved worlds: what they are, where they live, and how to make new ones.
//!
//! A world is a directory under the saves root holding its chunk columns plus a
//! `world.toml` describing it. The descriptor is what the main menu lists and
//! what the server needs in order to open a world: seed, game mode, time of day
//! and where the player left off.
//!
//! Directories written before descriptors existed are adopted rather than
//! ignored, so an older save still shows up in the list and still loads.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The rules a world is played by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameMode {
    /// Blocks come out of the inventory and go back into it. No flying.
    Survival,
    /// Unlimited blocks and free flight.
    #[default]
    Creative,
}

impl GameMode {
    pub fn as_str(self) -> &'static str {
        match self {
            GameMode::Survival => "survival",
            GameMode::Creative => "creative",
        }
    }

    /// Parse a mode from what a player would type, abbreviations included.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "survival" | "s" | "0" => Some(GameMode::Survival),
            "creative" | "c" | "1" => Some(GameMode::Creative),
            _ => None,
        }
    }

    /// Whether the player may leave the ground.
    pub fn allows_flight(self) -> bool {
        self == GameMode::Creative
    }

    /// Whether placing a block spends it and breaking one returns it.
    pub fn uses_inventory(self) -> bool {
        self == GameMode::Survival
    }
}

impl fmt::Display for GameMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Health a fresh body starts with, and what a save predating the health
/// field resumes with.
pub const DEFAULT_PLAYER_HEALTH: f32 = 20.0;

fn default_player_health() -> f32 {
    DEFAULT_PLAYER_HEALTH
}

/// Where the player was standing when the world was last closed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlayerState {
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    #[serde(default = "default_player_health")]
    pub health: f32,
}

/// Everything about a world except its blocks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldMeta {
    /// What the player called it. Free text; the directory name is derived.
    pub name: String,
    pub seed: u64,
    pub game_mode: GameMode,
    pub created_unix: u64,
    pub played_unix: u64,
    /// Time of day, 0..1. Kept so a world resumes at the hour it was left.
    pub day_fraction: f32,
    /// `None` until the player has been somewhere; the server picks a spawn then.
    pub player: Option<PlayerState>,
}

impl Default for WorldMeta {
    fn default() -> Self {
        Self {
            name: "World".to_string(),
            seed: 0,
            game_mode: GameMode::default(),
            created_unix: 0,
            played_unix: 0,
            day_fraction: 0.15,
            player: None,
        }
    }
}

/// A world as the menu sees it: its descriptor plus the directory holding it.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldEntry {
    /// Directory name under the saves root. Stable; the display name is not.
    pub slug: String,
    pub meta: WorldMeta,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Turn a display name into something safe to use as a directory name.
///
/// Anything that is not a letter, digit or dash collapses into a single
/// underscore, so a name in any language still produces a usable path.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut pending_gap = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' {
            if pending_gap && !slug.is_empty() {
                slug.push('_');
            }
            pending_gap = false;
            slug.push(ch.to_ascii_lowercase());
        } else if ch.is_alphanumeric() {
            // Non-latin letters have no safe transliteration here, but the
            // character itself is fine in a path on every platform we target.
            if pending_gap && !slug.is_empty() {
                slug.push('_');
            }
            pending_gap = false;
            slug.push(ch.to_lowercase().next().unwrap_or(ch));
        } else {
            pending_gap = true;
        }
    }
    if slug.is_empty() {
        slug.push_str("world");
    }
    slug
}

/// Reads and writes the worlds under one saves root.
#[derive(Debug, Clone)]
pub struct WorldStore {
    root: PathBuf,
    /// Seed handed to a save that predates descriptors.
    ///
    /// Such a save has terrain on disk but no record of what generated it, so
    /// the configured seed is the best guess available; without it every adopted
    /// world would generate its unexplored edges from seed zero.
    default_seed: u64,
}

impl WorldStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            default_seed: 0,
        }
    }

    /// The seed adopted saves are given. Chainable so callers can pass the one
    /// from the config in a single expression.
    pub fn with_default_seed(mut self, seed: u64) -> Self {
        self.default_seed = seed;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Directory a world's columns and descriptor live in.
    pub fn dir(&self, slug: &str) -> PathBuf {
        self.root.join(slug)
    }

    fn meta_path(&self, slug: &str) -> PathBuf {
        self.dir(slug).join("world.toml")
    }

    /// Every world in the saves root, most recently played first.
    pub fn list(&self) -> Vec<WorldEntry> {
        let mut worlds = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return worlds;
        };
        for entry in entries.flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let Some(slug) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if let Some(meta) = self.read_meta(&slug) {
                worlds.push(WorldEntry { slug, meta });
            }
        }
        worlds.sort_by(|a, b| {
            b.meta
                .played_unix
                .cmp(&a.meta.played_unix)
                .then_with(|| a.meta.name.cmp(&b.meta.name))
        });
        worlds
    }

    /// Read a world's descriptor, adopting a directory that predates them.
    ///
    /// Returns `None` for a directory that is not a world at all, so a stray
    /// folder in the saves root does not turn into a broken menu entry.
    pub fn read_meta(&self, slug: &str) -> Option<WorldMeta> {
        let path = self.meta_path(slug);
        if let Ok(text) = std::fs::read_to_string(&path) {
            match toml::from_str::<WorldMeta>(&text) {
                Ok(meta) => return Some(meta),
                Err(error) => {
                    tracing::warn!(world = %slug, %error, "world descriptor is unreadable");
                }
            }
        }
        // No descriptor: adopt it if it looks like a world, so saves made before
        // this format existed keep working instead of vanishing from the list.
        let has_columns = std::fs::read_dir(self.dir(slug)).ok()?.flatten().any(|f| {
            f.file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("col_") && name.ends_with(".bin.gz"))
        });
        if !has_columns {
            return None;
        }
        tracing::info!(world = %slug, "adopting a save with no descriptor");
        Some(WorldMeta {
            name: slug.to_string(),
            seed: self.default_seed,
            ..WorldMeta::default()
        })
    }

    pub fn write_meta(&self, slug: &str, meta: &WorldMeta) -> std::io::Result<()> {
        std::fs::create_dir_all(self.dir(slug))?;
        let text = toml::to_string_pretty(meta)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        std::fs::write(self.meta_path(slug), text)
    }

    /// Create a new world directory and descriptor.
    ///
    /// The slug is derived from the name and given a numeric suffix if taken, so
    /// two worlds may share a display name without colliding on disk.
    pub fn create(&self, name: &str, seed: u64, game_mode: GameMode) -> std::io::Result<WorldEntry> {
        let name = if name.trim().is_empty() {
            "World"
        } else {
            name.trim()
        };
        let base = slugify(name);
        let mut slug = base.clone();
        let mut suffix = 2;
        while self.dir(&slug).exists() {
            slug = format!("{base}_{suffix}");
            suffix += 1;
        }
        let now = now_unix();
        let meta = WorldMeta {
            name: name.to_string(),
            seed,
            game_mode,
            created_unix: now,
            played_unix: now,
            ..WorldMeta::default()
        };
        self.write_meta(&slug, &meta)?;
        tracing::info!(world = %slug, seed, mode = %game_mode, "world created");
        Ok(WorldEntry { slug, meta })
    }

    /// Delete a world, refusing anything that is not one.
    ///
    /// The guard matters: this removes a directory tree, and a mistyped slug
    /// must not be able to take an unrelated folder with it.
    pub fn delete(&self, slug: &str) -> std::io::Result<()> {
        if slug.is_empty() || slug.contains(['/', '\\']) || slug.contains("..") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "world name is not a single directory",
            ));
        }
        if self.read_meta(slug).is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no such world",
            ));
        }
        std::fs::remove_dir_all(self.dir(slug))?;
        tracing::info!(world = %slug, "world deleted");
        Ok(())
    }

    /// Stamp a world as played just now.
    pub fn touch(&self, slug: &str) {
        if let Some(mut meta) = self.read_meta(slug) {
            meta.played_unix = now_unix();
            let _ = self.write_meta(slug, &meta);
        }
    }
}

/// A seed from the current time, for a world created without one.
pub fn random_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5EED);
    // One round of splitmix so consecutive creations do not differ by a few bits.
    let mut z = nanos.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lympha-worlds-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names_become_usable_directory_names() {
        assert_eq!(slugify("My World"), "my_world");
        assert_eq!(slugify("  spaced   out  "), "spaced_out");
        assert_eq!(slugify("!!!"), "world", "a name with nothing usable still works");
        assert_eq!(slugify("Тестовый мир"), "тестовый_мир");
        assert!(!slugify("../escape").contains('.'), "no path traversal survives");
    }

    #[test]
    fn worlds_round_trip_and_sort_by_last_played() {
        let root = temp_root("list");
        let store = WorldStore::new(&root);
        assert!(store.list().is_empty());

        let first = store.create("Alpha", 1, GameMode::Survival).unwrap();
        let second = store.create("Beta", 2, GameMode::Creative).unwrap();
        let mut meta = store.read_meta(&second.slug).unwrap();
        meta.played_unix = first.meta.played_unix + 100;
        store.write_meta(&second.slug, &meta).unwrap();

        let listed = store.list();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].slug, second.slug, "most recent first");
        assert_eq!(listed[0].meta.game_mode, GameMode::Creative);
        assert_eq!(listed[1].meta.seed, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_repeated_name_gets_its_own_directory() {
        let root = temp_root("dup");
        let store = WorldStore::new(&root);
        let a = store.create("World", 1, GameMode::Creative).unwrap();
        let b = store.create("World", 2, GameMode::Creative).unwrap();
        assert_ne!(a.slug, b.slug);
        assert_eq!(store.list().len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_adopted_save_takes_the_seed_it_was_given() {
        let root = temp_root("adopt-seed");
        let store = WorldStore::new(&root).with_default_seed(20260830);
        std::fs::create_dir_all(root.join("old")).unwrap();
        std::fs::write(root.join("old").join("col_0_0.bin.gz"), b"x").unwrap();
        let meta = store.read_meta("old").expect("adopted");
        assert_eq!(
            meta.seed, 20260830,
            "an adopted world keeps generating the terrain it already has"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_save_without_a_descriptor_is_adopted() {
        // Worlds made before descriptors existed must still appear in the menu.
        let root = temp_root("legacy");
        let store = WorldStore::new(&root);
        std::fs::create_dir_all(root.join("default")).unwrap();
        std::fs::write(root.join("default").join("col_0_0.bin.gz"), b"x").unwrap();
        std::fs::create_dir_all(root.join("not_a_world")).unwrap();

        let listed = store.list();
        assert_eq!(listed.len(), 1, "an empty folder is not a world");
        assert_eq!(listed[0].slug, "default");
        assert_eq!(listed[0].meta.name, "default");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_refuses_anything_that_is_not_a_world() {
        let root = temp_root("delete");
        let store = WorldStore::new(&root);
        let world = store.create("Doomed", 7, GameMode::Creative).unwrap();
        assert!(store.delete("../elsewhere").is_err(), "no traversal");
        assert!(store.delete("missing").is_err());
        assert!(store.delete(&world.slug).is_ok());
        assert!(store.list().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn game_modes_parse_the_way_players_type_them() {
        assert_eq!(GameMode::parse("Survival"), Some(GameMode::Survival));
        assert_eq!(GameMode::parse(" c "), Some(GameMode::Creative));
        assert_eq!(GameMode::parse("spectator"), None);
        assert!(GameMode::Creative.allows_flight());
        assert!(!GameMode::Survival.allows_flight());
        assert!(GameMode::Survival.uses_inventory());
    }

    #[test]
    fn player_health_survives_a_roundtrip_and_legacy_saves() {
        use super::{PlayerState, DEFAULT_PLAYER_HEALTH};
        let state = PlayerState {
            position: [1.0, 2.0, 3.0],
            yaw: 0.5,
            pitch: -0.1,
            health: 7.5,
        };
        let text = toml::to_string(&state).unwrap();
        assert!((toml::from_str::<PlayerState>(&text).unwrap().health - 7.5).abs() < 1e-6);
        // A save written before the health field existed still loads.
        let legacy = "position = [1.0, 2.0, 3.0]
yaw = 0.5
pitch = -0.1
";
        let state = toml::from_str::<PlayerState>(legacy).unwrap();
        assert!((state.health - DEFAULT_PLAYER_HEALTH).abs() < 1e-6);
    }

    #[test]
    fn seeds_differ_between_calls() {
        assert_ne!(random_seed(), random_seed());
    }
}
