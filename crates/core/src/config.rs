use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config file `{path}`: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("failed to parse config file `{path}`: {source}")]
    Parse {
        path: String,
        source: toml::de::Error,
    },
    #[error("failed to serialize config: {source}")]
    Serialize {
        source: toml::ser::Error,
    },
    #[error("failed to write config file `{path}`: {source}")]
    Write {
        path: String,
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModsConfig {
    pub dir: String,
    pub memory_limit_mb: u64,
}

impl Default for ModsConfig {
    fn default() -> Self {
        Self {
            dir: "game/mods".to_string(),
            memory_limit_mb: 64,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EngineConfig {
    pub tick_rate: u32,
    pub render_distance: u32,
    pub locale: String,
    pub day_length_secs: u64,
    pub window: WindowConfig,
    pub world: WorldConfig,
    pub mods: ModsConfig,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            tick_rate: 20,
            render_distance: 8,
            locale: "ru".to_string(),
            day_length_secs: 1200,
            window: WindowConfig::default(),
            world: WorldConfig::default(),
            mods: ModsConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorldConfig {
    pub seed: u64,
    pub height: u32,
    pub save_dir: String,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            seed: 20260830,
            height: 256,
            save_dir: "saves/default".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub vsync: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "Lympha".to_string(),
            width: 1280,
            height: 720,
            vsync: true,
        }
    }
}

impl EngineConfig {
    pub fn load_or_create(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref();
        let displayed = path.display().to_string();
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let text = strip_bom(&text);
                toml::from_str(&text).map_err(|source| ConfigError::Parse {
                    path: displayed,
                    source,
                })
            }
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                let config = Self::default();
                config.save(path)?;
                tracing::info!(path = %displayed, "created default config");
                Ok(config)
            }
            Err(source) => Err(ConfigError::Read { path: displayed, source }),
        }
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), ConfigError> {
        let path = path.as_ref();
        let text =
            toml::to_string_pretty(self).map_err(|source| ConfigError::Serialize { source })?;
        std::fs::write(path, text).map_err(|source| ConfigError::Write {
            path: path.display().to_string(),
            source,
        })
    }
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrips_through_toml() {
        let config = EngineConfig::default();
        let text = toml::to_string_pretty(&config).unwrap();
        let parsed: EngineConfig = toml::from_str(&text).unwrap();
        assert_eq!(parsed, config);
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let result: Result<EngineConfig, _> = toml::from_str("tick_rate = 20\nnonsense = true\n");
        assert!(result.is_err());
    }

    #[test]
    fn bom_prefixed_config_parses() {
        let text = "\u{feff}tick_rate = 30\n";
        let parsed: EngineConfig = toml::from_str(strip_bom(text)).unwrap();
        assert_eq!(parsed.tick_rate, 30);
    }
}
