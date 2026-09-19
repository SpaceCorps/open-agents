//! `~/.open-agents/config.yaml` — defaults so a user does not retype `--provider` every run.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::{io, Error, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    /// Provider used when `--provider` is absent.
    pub provider: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Base URL for the `proxy` provider.
    pub base_url: Option<String>,
    /// Seconds. `None` means no limit.
    pub timeout_seconds: Option<u64>,
    /// Per-promptware overrides, keyed by promptware name.
    pub promptwares: BTreeMap<String, PromptwareDefaults>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PromptwareDefaults {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub timeout_seconds: Option<u64>,
}

impl Config {
    /// Read the config, treating a missing file as an empty one.
    pub fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default())
            }
            Err(error) => {
                return Err(Error::Io {
                    context: format!("reading {}", path.display()),
                    source: error,
                })
            }
        };
        serde_yaml::from_str(&text)
            .map_err(|error| Error::Config(format!("{}: {error}", path.display())))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            io(std::fs::create_dir_all(parent), || {
                format!("creating {}", parent.display())
            })?;
        }
        let body = serde_yaml::to_string(self)
            .map_err(|error| Error::Config(format!("serialising config: {error}")))?;
        io(std::fs::write(path, body), || {
            format!("writing {}", path.display())
        })
    }

    /// Resolve the effective defaults for a run, most specific source winning.
    ///
    /// Precedence, lowest to highest: global config, the promptware's own block, the command line.
    pub fn resolve(&self, promptware: Option<&str>, overrides: &Overrides) -> Resolved {
        let per_promptware = promptware.and_then(|name| self.promptwares.get(name));
        let pick = |cli: Option<&String>, scoped: Option<&String>, global: Option<&String>| {
            cli.or(scoped)
                .or(global)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        Resolved {
            provider: pick(
                overrides.provider.as_ref(),
                per_promptware.and_then(|p| p.provider.as_ref()),
                self.provider.as_ref(),
            )
            .unwrap_or_else(|| "claude".to_string()),
            model: pick(
                overrides.model.as_ref(),
                per_promptware.and_then(|p| p.model.as_ref()),
                self.model.as_ref(),
            ),
            effort: pick(
                overrides.effort.as_ref(),
                per_promptware.and_then(|p| p.effort.as_ref()),
                self.effort.as_ref(),
            ),
            timeout_seconds: overrides
                .timeout_seconds
                .or_else(|| per_promptware.and_then(|p| p.timeout_seconds))
                .or(self.timeout_seconds),
            base_url: overrides.base_url.clone().or_else(|| self.base_url.clone()),
        }
    }

    /// Set one dotted key, for `open-agents config set`.
    pub fn set(&mut self, key: &str, value: &str) -> Result<()> {
        let trimmed = value.trim();
        let value = (!trimmed.is_empty()).then(|| trimmed.to_string());
        match key {
            "provider" => self.provider = value,
            "model" => self.model = value,
            "effort" => self.effort = value,
            "baseUrl" | "base_url" => self.base_url = value,
            "timeoutSeconds" | "timeout_seconds" => {
                self.timeout_seconds = match value {
                    Some(raw) => Some(raw.parse().map_err(|_| {
                        Error::Config(format!("timeoutSeconds must be a whole number, got '{raw}'"))
                    })?),
                    None => None,
                }
            }
            other => {
                return Err(Error::Config(format!(
                    "unknown config key '{other}' (known: provider, model, effort, baseUrl, timeoutSeconds)"
                )))
            }
        }
        Ok(())
    }

    pub fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(match key {
            "provider" => self.provider.clone(),
            "model" => self.model.clone(),
            "effort" => self.effort.clone(),
            "baseUrl" | "base_url" => self.base_url.clone(),
            "timeoutSeconds" | "timeout_seconds" => self.timeout_seconds.map(|v| v.to_string()),
            other => return Err(Error::Config(format!("unknown config key '{other}'"))),
        })
    }
}

/// What the command line asked for. `None` means "not specified".
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub timeout_seconds: Option<u64>,
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub provider: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub timeout_seconds: Option<u64>,
    pub base_url: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config {
            provider: Some("claude".into()),
            model: Some("opus".into()),
            promptwares: BTreeMap::from([(
                "Researcher".to_string(),
                PromptwareDefaults {
                    provider: Some("codex".into()),
                    effort: Some("high".into()),
                    ..Default::default()
                },
            )]),
            ..Default::default()
        }
    }

    #[test]
    fn a_missing_config_file_is_an_empty_config() {
        let resolved = Config::load(Path::new("/nonexistent/config.yaml")).unwrap();
        assert_eq!(resolved, Config::default());
    }

    #[test]
    fn the_promptware_block_beats_the_global_default() {
        let resolved = config().resolve(Some("Researcher"), &Overrides::default());
        assert_eq!(resolved.provider, "codex");
        assert_eq!(resolved.effort.as_deref(), Some("high"));
        // Not overridden per-promptware, so the global model still applies.
        assert_eq!(resolved.model.as_deref(), Some("opus"));
    }

    #[test]
    fn the_command_line_beats_everything() {
        let overrides = Overrides {
            provider: Some("gemini".into()),
            ..Default::default()
        };
        let resolved = config().resolve(Some("Researcher"), &overrides);
        assert_eq!(resolved.provider, "gemini");
    }

    #[test]
    fn claude_is_the_default_when_nothing_is_configured() {
        let resolved = Config::default().resolve(None, &Overrides::default());
        assert_eq!(resolved.provider, "claude");
        assert!(resolved.model.is_none());
    }

    #[test]
    fn set_rejects_unknown_keys_and_bad_numbers() {
        let mut config = Config::default();
        assert!(config.set("nope", "x").is_err());
        assert!(config.set("timeoutSeconds", "soon").is_err());
        config.set("timeoutSeconds", "600").unwrap();
        assert_eq!(config.timeout_seconds, Some(600));
    }

    #[test]
    fn a_config_round_trips_through_yaml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        config().save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config());
    }
}
