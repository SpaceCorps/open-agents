use std::path::{Path, PathBuf};

use crate::error::{io, Result};
use crate::HOME_ENV;

/// Root of everything `open-agents` keeps on disk.
///
/// ```text
/// $OPEN_AGENTS_HOME/            (default ~/.open-agents)
///   agents/<Name>/Program.md    the prompt program
///   agents/<Name>/Memory/       what the agent learned about itself, written at run time
///   agents/<Name>/Tools/        scripts the program may invoke
///   runs/<id>.prompt.md         the exact firmware that was sent
///   runs/<id>.jsonl             the raw agent event stream
///   runs.sqlite3                the run index
///   config.yaml                 provider defaults
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Home(PathBuf);

impl Home {
    /// Resolve from `$OPEN_AGENTS_HOME`, falling back to `~/.open-agents`.
    pub fn resolve(override_path: Option<&Path>) -> Result<Self> {
        if let Some(path) = override_path {
            return Ok(Self(path.to_path_buf()));
        }
        if let Some(raw) = std::env::var_os(HOME_ENV) {
            let raw = PathBuf::from(raw);
            if !raw.as_os_str().is_empty() {
                return Ok(Self(raw));
            }
        }
        let base = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        Ok(Self(base.join(".open-agents")))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The directory holding every promptware. This is the single root that both firmware
    /// compilation and the memory commands resolve against — Tendril let `--promptware-path`
    /// move one without the other, so an out-of-tree run listed one Memory dir in its prompt and
    /// wrote its reflections into a different one, silently breaking the learning loop.
    pub fn agents_dir(&self) -> PathBuf {
        self.0.join("agents")
    }

    pub fn agent_dir(&self, name: &str) -> PathBuf {
        self.agents_dir().join(name)
    }

    pub fn runs_dir(&self) -> PathBuf {
        self.0.join("runs")
    }

    pub fn database_path(&self) -> PathBuf {
        self.0.join("runs.sqlite3")
    }

    pub fn config_path(&self) -> PathBuf {
        self.0.join("config.yaml")
    }

    /// Create the directories the rest of the crate assumes exist.
    pub fn ensure(&self) -> Result<()> {
        for dir in [self.0.clone(), self.agents_dir(), self.runs_dir()] {
            io(std::fs::create_dir_all(&dir), || {
                format!("creating {}", dir.display())
            })?;
        }
        Ok(())
    }
}
