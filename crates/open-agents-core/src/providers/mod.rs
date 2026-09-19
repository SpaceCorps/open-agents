//! The CLI-only agent provider registry.
//!
//! Every supported agent is a command-line program that reads a prompt and streams JSON events
//! back. This module is the whole vendor-specific surface: [`build_spec`] converts a
//! provider-agnostic [`AgentLaunchConfig`] into the exact argv, environment, stdin and temp files
//! one vendor's CLI expects. Nothing else in the crate knows that `codex` wants `exec --sandbox`
//! while `gemini` wants `--approval-mode`.
//!
//! Adding a provider means adding a [`Provider`] variant, a `build_*_spec` function and a row in
//! [`catalog::PROVIDERS`] — in that order, and the catalog row is what the CLI's pickers read.

mod catalog;
mod model;
mod spec;

pub use catalog::{
    effort_label, provider_options, EffortOption, ModelOption, ProviderOption, DEFAULT_OPTION,
};
pub use model::{normalize_claude_model, qualify_model};
pub use spec::{AgentLaunchConfig, AgentProcessSpec, McpServerConfig};

use std::str::FromStr;

/// A supported CLI agent.
///
/// The string forms are what users type and what config files store, so they are part of the
/// public contract: `Provider::from_str` accepts them case-insensitively along with the aliases
/// people actually reach for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
    Gemini,
    OpenCode,
    Copilot,
    Antigravity,
    /// Any OpenAI-compatible endpoint, driven through the OpenCode CLI.
    Proxy,
}

impl Provider {
    pub const ALL: [Provider; 7] = [
        Provider::Claude,
        Provider::Codex,
        Provider::Gemini,
        Provider::OpenCode,
        Provider::Copilot,
        Provider::Antigravity,
        Provider::Proxy,
    ];

    /// The stable identifier used in config, CLI flags and the run database.
    pub fn id(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Gemini => "gemini",
            Provider::OpenCode => "opencode",
            Provider::Copilot => "copilot",
            Provider::Antigravity => "antigravity",
            Provider::Proxy => "proxy",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude Code",
            Provider::Codex => "Codex",
            Provider::Gemini => "Gemini",
            Provider::OpenCode => "OpenCode",
            Provider::Copilot => "GitHub Copilot",
            Provider::Antigravity => "Antigravity",
            Provider::Proxy => "OpenAI-compatible proxy",
        }
    }

    /// Where to get the binary, for the `doctor` command's install hints.
    pub fn install_hint(self) -> &'static str {
        match self {
            Provider::Claude => "https://claude.com/claude-code",
            Provider::Codex => "https://github.com/openai/codex",
            Provider::Gemini => "https://github.com/google-gemini/gemini-cli",
            Provider::OpenCode | Provider::Proxy => "https://opencode.ai",
            Provider::Copilot => "https://github.com/github/copilot-cli",
            Provider::Antigravity => "https://antigravity.google",
        }
    }

    /// Gemini's CLI has no reasoning-effort flag, so offering the user an effort picker for it
    /// would silently discard their choice.
    pub fn supports_effort(self) -> bool {
        !matches!(self, Provider::Gemini)
    }

    /// The efforts this provider's own argv builder accepts without rewriting them. Anything not
    /// listed here is collapsed onto the nearest supported tier, which is a lie to the user, so
    /// the pickers only ever advertise these.
    pub fn efforts(self) -> &'static [&'static str] {
        match self {
            Provider::Claude => &["low", "medium", "high", "xhigh", "max"],
            Provider::Codex | Provider::Copilot => &["low", "medium", "high", "xhigh"],
            Provider::OpenCode | Provider::Proxy => &["low", "medium", "high", "max"],
            Provider::Antigravity => &["low", "medium", "high"],
            Provider::Gemini => &[],
        }
    }
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

impl FromStr for Provider {
    type Err = crate::Error;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "claude" | "claudecode" | "claude-code" => Ok(Provider::Claude),
            "codex" => Ok(Provider::Codex),
            "gemini" => Ok(Provider::Gemini),
            "opencode" => Ok(Provider::OpenCode),
            "copilot" | "gh-copilot" => Ok(Provider::Copilot),
            "antigravity" | "agy" => Ok(Provider::Antigravity),
            "proxy" | "openaiproxy" | "openai-proxy" => Ok(Provider::Proxy),
            other => Err(crate::Error::UnknownProvider(other.to_string())),
        }
    }
}

/// Build the launch spec for `provider`.
///
/// Unlike Tendril's equivalent this does not fall back to a default provider for an unknown name —
/// a typo in a config file should fail loudly rather than quietly run a different model than the
/// one that was asked for.
pub fn build_spec(provider: Provider, config: &AgentLaunchConfig) -> AgentProcessSpec {
    spec::build(provider, config)
}

/// The binary a provider will try to execute, for `doctor` and for error messages.
///
/// This deliberately does not go through [`build_spec`]: building a spec for Antigravity writes a
/// temp prompt file as a side effect, and a health check has no business leaving files behind.
pub fn provider_command(provider: Provider) -> String {
    spec::resolve_command(provider).0
}

/// Absolute path of the provider's binary, or `None` when it is not installed.
///
/// This is the only provider function that touches the filesystem, and it is what `doctor` and the
/// pre-flight check in `run` use to turn "command not found" into a message naming the install
/// command.
pub fn locate_provider(provider: Provider) -> Option<std::path::PathBuf> {
    spec::which_on_path(&provider_command(provider))
}
