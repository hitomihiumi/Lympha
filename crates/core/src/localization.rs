use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum LocalizationError {
    #[error("failed to read localization file `{path}`: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("failed to parse localization file `{path}`: {source}")]
    Parse {
        path: String,
        source: toml::de::Error,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Localization {
    strings: HashMap<String, String>,
}

fn flatten(prefix: &str, value: &toml::Value, out: &mut HashMap<String, String>) {
    match value {
        toml::Value::Table(table) => {
            for (key, child) in table {
                let dotted = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten(&dotted, child, out);
            }
        }
        toml::Value::String(text) => {
            out.insert(prefix.to_string(), text.clone());
        }
        _ => {}
    }
}

impl Localization {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, LocalizationError> {
        let path = path.as_ref();
        let displayed = path.display().to_string();
        let text = std::fs::read_to_string(path).map_err(|source| LocalizationError::Read {
            path: displayed.clone(),
            source,
        })?;
        let value: toml::Value =
            toml::from_str(&text).map_err(|source| LocalizationError::Parse {
                path: displayed,
                source,
            })?;
        let mut strings = HashMap::new();
        flatten("", &value, &mut strings);
        Ok(Self { strings })
    }

    pub fn load_or_empty(path: impl AsRef<Path>) -> Self {
        match Self::load(path) {
            Ok(localization) => localization,
            Err(error) => {
                tracing::warn!(%error, "localization file unavailable; falling back to keys");
                Self::empty()
            }
        }
    }

    pub fn empty() -> Self {
        Self {
            strings: HashMap::new(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.strings.get(key).map(String::as_str)
    }

    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        self.get(key).unwrap_or(key)
    }

    pub fn len(&self) -> usize {
        self.strings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_loc(dir: &Path, name: &str, content: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn nested_tables_flatten_to_dotted_keys() {
        let dir = std::env::temp_dir().join(format!("lympha-loc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = write_loc(
            &dir,
            "test.toml",
            "[ui]\ntitle = \"Окно\"\n\n[blocks]\nstone = \"Камень\"\n",
        );
        let loc = Localization::load(&path).unwrap();
        assert_eq!(loc.get("ui.title"), Some("Окно"));
        assert_eq!(loc.get("blocks.stone"), Some("Камень"));
        assert_eq!(loc.t("missing.key"), "missing.key");
        assert_eq!(loc.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_string_values_are_skipped() {
        let dir = std::env::temp_dir().join(format!("lympha-loc-n-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = write_loc(&dir, "test.toml", "[a]\nb = 42\nc = \"text\"\n");
        let loc = Localization::load(&path).unwrap();
        assert!(loc.get("a.b").is_none());
        assert_eq!(loc.get("a.c"), Some("text"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_yields_empty_localization() {
        let loc = Localization::load_or_empty(Path::new("__nope__.toml"));
        assert!(loc.is_empty());
        assert_eq!(loc.t("any.key"), "any.key");
    }
}
