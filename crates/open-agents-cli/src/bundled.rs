//! The promptwares that ship inside the binary.
//!
//! A `cargo install` leaves the user with an empty home, and an agent framework whose first run
//! has nothing to run is hard to evaluate. These are materialised on demand into
//! `$OPEN_AGENTS_HOME/agents` so that `open-agents run --promptware=Reflect "..."` works on a
//! machine that has never been configured.
//!
//! Materialising never overwrites. Once a file is on disk it belongs to the user, even if it began
//! as a copy of one of these -- an upgrade that reset an edited `Program.md` would silently throw
//! away the thing the user came here to write.

use anyhow::{Context as _, Result};
use include_dir::{include_dir, Dir};
use open_agents_core::home::Home;
use open_agents_core::promptware;

static BUNDLED: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../agents");

/// Names of the promptwares compiled into this binary.
pub fn names() -> Vec<&'static str> {
    let mut found: Vec<&str> = BUNDLED
        .dirs()
        .filter_map(|dir| dir.path().file_name()?.to_str())
        .collect();
    found.sort_unstable();
    found
}

/// Write every bundled promptware that is not already on disk. Returns the ones newly created.
pub fn install(home: &Home) -> Result<Vec<String>> {
    let mut created = Vec::new();
    for name in names() {
        if install_one(home, name)? {
            created.push(name.to_string());
        }
    }
    Ok(created)
}

/// Materialise one bundled promptware. `Ok(false)` means it was already there, or is not bundled.
pub fn install_one(home: &Home, name: &str) -> Result<bool> {
    let Some(source) = BUNDLED.get_dir(name) else {
        return Ok(false);
    };
    let root = home.agent_dir(name);
    let program = source
        .get_file(format!("{name}/{}", promptware::PROGRAM_FILE))
        .and_then(|file| file.contents_utf8());
    // `scaffold` creates Memory/ and Tools/ and declines to touch an existing Program.md, which is
    // exactly the never-overwrite rule this module needs.
    let fresh = promptware::scaffold(&root, program)?;

    // Anything else in the bundle -- Tools/, extra docs -- copied in beside it.
    for file in source.files().chain(source.dirs().flat_map(|d| d.files())) {
        let relative = file
            .path()
            .strip_prefix(name)
            .unwrap_or_else(|_| file.path());
        if relative.as_os_str() == promptware::PROGRAM_FILE {
            continue;
        }
        if relative
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'))
        {
            continue;
        }
        let destination = root.join(relative);
        if destination.exists() {
            continue;
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        std::fs::write(&destination, file.contents())
            .with_context(|| format!("writing {}", destination.display()))?;
    }
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_promptware_is_compiled_in_and_has_a_program() {
        assert!(names().contains(&"Reflect"), "got {:?}", names());
    }

    #[test]
    fn installing_is_idempotent_and_never_clobbers_an_edited_program() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::resolve(Some(dir.path())).unwrap();
        home.ensure().unwrap();

        assert_eq!(install(&home).unwrap(), vec!["Reflect".to_string()]);
        let program = home.agent_dir("Reflect").join("Program.md");
        assert!(program.is_file());
        assert!(home.agent_dir("Reflect").join("Memory").is_dir());

        std::fs::write(&program, "mine").unwrap();
        assert!(install(&home).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "mine");
    }

    #[test]
    fn a_name_that_is_not_bundled_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::resolve(Some(dir.path())).unwrap();
        home.ensure().unwrap();
        assert!(!install_one(&home, "NotShipped").unwrap());
        assert!(!home.agent_dir("NotShipped").exists());
    }
}
