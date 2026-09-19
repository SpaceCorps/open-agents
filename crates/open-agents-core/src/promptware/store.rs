//! Finding and creating promptwares on disk.

use std::path::{Path, PathBuf};

use crate::error::{io, Error, Result};
use crate::home::Home;

pub const PROGRAM_FILE: &str = "Program.md";

/// A promptware resolved to a concrete directory.
///
/// Holding the root (rather than a name plus a home) is what guarantees firmware compilation and
/// the memory commands agree about which `Memory/` belongs to this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Promptware {
    pub name: String,
    pub root: PathBuf,
}

impl Promptware {
    /// Resolve `name` under the home's agents directory.
    pub fn open(home: &Home, name: &str) -> Result<Self> {
        let root = home.agent_dir(name);
        if !root.is_dir() {
            return Err(Error::PromptwareNotFound {
                name: name.to_string(),
                root: home.agents_dir(),
            });
        }
        Ok(Self {
            name: name.to_string(),
            root,
        })
    }

    /// Adopt an arbitrary directory as a promptware — `--path ./my-agent` on the CLI.
    ///
    /// The directory becomes the root for memory too, so an out-of-tree run learns into its own
    /// folder rather than into the shared home.
    pub fn at(root: &Path) -> Result<Self> {
        if !root.is_dir() {
            return Err(Error::PromptwareNotFound {
                name: root.to_string_lossy().into_owned(),
                root: root.parent().unwrap_or(root).to_path_buf(),
            });
        }
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Promptware".to_string());
        Ok(Self {
            name,
            root: root.to_path_buf(),
        })
    }

    pub fn program_path(&self) -> PathBuf {
        self.root.join(PROGRAM_FILE)
    }

    pub fn memory_dir(&self) -> PathBuf {
        self.root.join(super::memory::MEMORY_DIR)
    }

    pub fn tools_dir(&self) -> PathBuf {
        self.root.join(super::memory::TOOLS_DIR)
    }

    pub fn has_program(&self) -> bool {
        self.program_path().is_file()
    }
}

/// Every promptware in the home, sorted by name.
pub fn list(home: &Home) -> Result<Vec<Promptware>> {
    let dir = home.agents_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(Error::Io {
                context: format!("listing {}", dir.display()),
                source: error,
            })
        }
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = io(entry, || format!("reading {}", dir.display()))?;
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        found.push(Promptware {
            name,
            root: entry.path(),
        });
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// Create the directory shape for a new promptware, writing a starter `Program.md`.
///
/// Returns `false` without touching anything if it already exists — scaffolding is used on the
/// first-run path, where clobbering an existing program would destroy work.
pub fn scaffold(root: &Path, program: Option<&str>) -> Result<bool> {
    let existed = root.join(PROGRAM_FILE).is_file();
    for dir in [
        root.to_path_buf(),
        root.join(super::memory::MEMORY_DIR),
        root.join(super::memory::TOOLS_DIR),
    ] {
        io(std::fs::create_dir_all(&dir), || {
            format!("creating {}", dir.display())
        })?;
    }
    // Keeps the directories in git for a promptware that is checked in.
    for dir in [super::memory::MEMORY_DIR, super::memory::TOOLS_DIR] {
        let keep = root.join(dir).join(".gitkeep");
        if !keep.exists() {
            io(std::fs::write(&keep, ""), || {
                format!("writing {}", keep.display())
            })?;
        }
    }
    if existed {
        return Ok(false);
    }
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Promptware".to_string());
    let body = program
        .map(|text| text.to_string())
        .unwrap_or_else(|| default_program(&name));
    let path = root.join(PROGRAM_FILE);
    io(std::fs::write(&path, body), || {
        format!("writing {}", path.display())
    })?;
    Ok(true)
}

fn default_program(name: &str) -> String {
    format!(
        "# {name}\n\n\
         Describe what this agent should do, in the imperative.\n\n\
         ## Rules\n\n\
         - Prefer CLI commands over scripts; everything this agent can do has a command.\n\
         - Always write CLI options in equals form (`--option=value`).\n\
         - State the task's inputs explicitly rather than assuming a working directory.\n\n\
         ## Steps\n\n\
         1. Read your memory before starting; it is what you learned on previous runs.\n\
         2. Do the work.\n\
         3. Report what you did.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaffold_creates_the_shape_once_and_never_clobbers_a_program() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Researcher");
        assert!(scaffold(&root, None).unwrap());
        assert!(root.join("Program.md").is_file());
        assert!(root.join("Memory/.gitkeep").is_file());
        assert!(root.join("Tools/.gitkeep").is_file());

        std::fs::write(root.join("Program.md"), "mine").unwrap();
        assert!(!scaffold(&root, None).unwrap());
        assert_eq!(
            std::fs::read_to_string(root.join("Program.md")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn opening_a_missing_promptware_names_where_it_looked() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::resolve(Some(dir.path())).unwrap();
        home.ensure().unwrap();
        let error = Promptware::open(&home, "Nope").unwrap_err();
        assert!(matches!(error, Error::PromptwareNotFound { .. }));
    }

    #[test]
    fn an_out_of_tree_promptware_keeps_memory_beside_its_program() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("local-agent");
        scaffold(&root, None).unwrap();
        let promptware = Promptware::at(&root).unwrap();
        assert_eq!(promptware.memory_dir(), root.join("Memory"));
        assert_eq!(promptware.name, "local-agent");
    }
}
