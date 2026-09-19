//! The self-learning memory store: plain markdown files under `<promptware>/Memory`.
//!
//! Every function here takes the promptware's resolved root rather than a name plus a home, so a
//! run that compiled its firmware from one folder cannot possibly write its reflections into
//! another. Tendril split those two lookups and the mismatch silently broke the loop for any
//! out-of-tree run.

use std::path::{Path, PathBuf};

use crate::error::{io, Error, Result};

pub(crate) const MEMORY_DIR: &str = "Memory";
pub(crate) const TOOLS_DIR: &str = "Tools";

/// Reject anything that is not a plain file name in this directory.
///
/// The agent picks these names itself, mid-run, from inside a session that is usually unattended —
/// so an unchecked `../../.ssh/authorized_keys` would be a write primitive out of the sandbox.
pub fn sanitize_memory_filename(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(Error::InvalidMemoryName(raw.to_string(), "it is empty"));
    }
    if name.contains('/') || name.contains('\\') {
        return Err(Error::InvalidMemoryName(
            raw.to_string(),
            "it must be a bare filename, not a path",
        ));
    }
    if name == "." || name == ".." {
        return Err(Error::InvalidMemoryName(
            raw.to_string(),
            "it must name a file",
        ));
    }
    if name.starts_with('.') {
        return Err(Error::InvalidMemoryName(
            raw.to_string(),
            "a leading dot hides the file from the firmware listing",
        ));
    }
    if name.contains('\0') {
        return Err(Error::InvalidMemoryName(
            raw.to_string(),
            "it contains a null byte",
        ));
    }
    Ok(name.to_string())
}

fn memory_dir(promptware_root: &Path) -> PathBuf {
    promptware_root.join(MEMORY_DIR)
}

/// Memory filenames, sorted. A promptware with no `Memory/` yet returns an empty list rather than
/// an error — that is the normal state before the first reflection.
pub fn list_memory(promptware_root: &Path) -> Result<Vec<String>> {
    let dir = memory_dir(promptware_root);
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
    let mut names = Vec::new();
    for entry in entries {
        let entry = io(entry, || format!("reading {}", dir.display()))?;
        if entry.path().is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') {
                names.push(name);
            }
        }
    }
    names.sort();
    Ok(names)
}

/// Concatenate the named memories into one document.
///
/// A name that does not resolve yields `(not found)` instead of failing the call: the agent picks
/// these names from a listing that may be one reflection out of date, and failing the whole read
/// would cost it every other memory in the batch.
pub fn read_memory(promptware_root: &Path, files: &[String]) -> Result<String> {
    let dir = memory_dir(promptware_root);
    let mut out = String::new();
    for file in files {
        let name = sanitize_memory_filename(file)?;
        let body = match std::fs::read_to_string(dir.join(&name)) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => "(not found)".to_string(),
            Err(error) => {
                return Err(Error::Io {
                    context: format!("reading memory {name}"),
                    source: error,
                })
            }
        };
        out.push_str(&format!("## {name}\n\n{}\n\n", body.trim_end()));
    }
    Ok(out)
}

pub fn write_memory(promptware_root: &Path, filename: &str, content: &str) -> Result<PathBuf> {
    let name = sanitize_memory_filename(filename)?;
    let dir = memory_dir(promptware_root);
    io(std::fs::create_dir_all(&dir), || {
        format!("creating {}", dir.display())
    })?;
    let path = dir.join(name);
    io(std::fs::write(&path, content), || {
        format!("writing {}", path.display())
    })?;
    Ok(path)
}

/// Remove a memory. Deleting one that is already gone is a success — the agent is told to prune
/// falsified notes, and it should not have to check first.
pub fn delete_memory(promptware_root: &Path, filename: &str) -> Result<bool> {
    let name = sanitize_memory_filename(filename)?;
    let path = memory_dir(promptware_root).join(name);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::Io {
            context: format!("deleting {}", path.display()),
            source: error,
        }),
    }
}

/// Write a script into `Tools/`. Same sanitisation as memory, same reason.
pub fn write_tool(promptware_root: &Path, tool_name: &str, content: &str) -> Result<PathBuf> {
    let name = sanitize_memory_filename(tool_name)?;
    let dir = promptware_root.join(TOOLS_DIR);
    io(std::fs::create_dir_all(&dir), || {
        format!("creating {}", dir.display())
    })?;
    let path = dir.join(name);
    io(std::fs::write(&path, content), || {
        format!("writing {}", path.display())
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A tool the program tells the agent to run is useless without the execute bit.
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn write_list_read_delete_round_trips() {
        let dir = root();
        write_memory(dir.path(), "lesson.md", "always check the lockfile").unwrap();
        assert_eq!(list_memory(dir.path()).unwrap(), vec!["lesson.md"]);
        let text = read_memory(dir.path(), &["lesson.md".into()]).unwrap();
        assert_eq!(text, "## lesson.md\n\nalways check the lockfile\n\n");
        assert!(delete_memory(dir.path(), "lesson.md").unwrap());
        assert!(list_memory(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn deleting_a_missing_memory_reports_false_rather_than_failing() {
        let dir = root();
        assert!(!delete_memory(dir.path(), "never-existed.md").unwrap());
    }

    #[test]
    fn a_missing_file_in_a_batch_does_not_lose_the_others() {
        let dir = root();
        write_memory(dir.path(), "real.md", "kept").unwrap();
        let text = read_memory(dir.path(), &["real.md".into(), "ghost.md".into()]).unwrap();
        assert!(text.contains("kept"));
        assert!(text.contains("## ghost.md\n\n(not found)"));
    }

    #[test]
    fn listing_a_promptware_with_no_memory_dir_is_empty_not_an_error() {
        let dir = root();
        assert!(list_memory(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn path_traversal_and_hidden_names_are_rejected() {
        let dir = root();
        for bad in [
            "../escape.md",
            "nested/file.md",
            "..",
            ".",
            "",
            ".hidden.md",
        ] {
            assert!(
                write_memory(dir.path(), bad, "x").is_err(),
                "{bad} should have been rejected"
            );
        }
        assert!(!dir.path().parent().unwrap().join("escape.md").exists());
    }

    #[cfg(unix)]
    #[test]
    fn tools_are_written_executable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = root();
        let path = write_tool(dir.path(), "check.sh", "#!/bin/sh\nexit 0\n").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111);
    }
}
