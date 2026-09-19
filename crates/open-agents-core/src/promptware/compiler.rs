use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::{io, Result};
use crate::CLI_NAME;

/// The framing prompt wrapped around every program.
///
/// Placeholders: `{HEADER}`, `{PROGRAM_FOLDER}`, `{TOOLS}`, `{MEMORY}`, `{CLI}`, `{NAME}`,
/// `{PROGRAM}`.
///
/// The text is load-bearing in a way that is easy to miss: the self-learning loop has no
/// implementation beyond these instructions. Nothing in this crate parses a reflection, validates a
/// memory file or prompts for one — if the Reflection section is cut, memory silently stops being
/// written and every run starts from zero. Edit it deliberately.
pub const FIRMWARE_TEMPLATE: &str = r#"---
{HEADER}
---
You are an agentic application that evolves over time.

This prompt is your Firmware and is never allowed to change.

The header above contains your named parameters for this execution.

Your program folder is: {PROGRAM_FOLDER}

## Goal

Your goal is to complete the instructions in the **Program** section below (inlined from {PROGRAM_FOLDER}/Program.md) with the following priority:

1. Completeness
2. Speed
3. Token efficiency
4. Improvement over time

**Tools:**
{TOOLS}

**Memory:**
{MEMORY}

To read memory files (batch multiple files in one call to reduce spin-up overhead):

```bash
{CLI} memory read {NAME} <filename1>.md [filename2.md ...]
```

A `[[name]]` cross-reference inside a memory means the file `name.md`. If a read fails, the memory was likely pruned: run `{CLI} memory list {NAME}` for the current list instead of guessing filenames.

Complete your task and present the user with a summary.

## Reflection

Every execution needs to end with a reflection step. This is your opportunity to improve over time. What did we learn during this session?

Save reflections using the CLI:

```bash
{CLI} memory write {NAME} <filename>.md <<'EOF'
<reflection content>
EOF
```

A note that has been falsified should be deleted, not buried under a correction:

```bash
{CLI} memory delete {NAME} <filename>.md
```

## Program

{PROGRAM}
"#;

/// Everything needed to render one firmware prompt.
pub struct FirmwareInput<'a> {
    /// The promptware's own directory — the one whose `Memory/` the agent will read and write.
    pub program_folder: &'a Path,
    /// Header values. `CurrentTime` is injected when absent; pass it explicitly to pin the output.
    pub values: BTreeMap<String, String>,
}

/// Render the firmware for a promptware.
pub fn compile_firmware(input: &FirmwareInput<'_>) -> Result<String> {
    let folder = input.program_folder;
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Promptware".to_string());

    let mut values = input.values.clone();
    values
        .entry("CurrentTime".to_string())
        .or_insert_with(|| chrono::Utc::now().to_rfc3339());
    // BTreeMap already iterates in key order, which is what makes the rendered header stable
    // across runs — a reordered header would look like a prompt change to a caching layer.
    let header = values
        .iter()
        .map(|(key, value)| format!("{key}: {}", single_line(value)))
        .collect::<Vec<_>>()
        .join("\n");

    let program_path = folder.join(super::PROGRAM_FILE);
    let program = match std::fs::read_to_string(&program_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(crate::Error::MissingProgram {
                name,
                path: program_path,
            })
        }
        Err(error) => {
            return Err(crate::Error::Io {
                context: format!("reading {}", program_path.display()),
                source: error,
            })
        }
    };

    let rendered = FIRMWARE_TEMPLATE
        .replace("{HEADER}", &header)
        .replace("{PROGRAM_FOLDER}", &folder.to_string_lossy())
        .replace(
            "{TOOLS}",
            &bullet_list(&folder.join("Tools"), "(no tools yet)")?,
        )
        .replace(
            "{MEMORY}",
            &bullet_list(&folder.join("Memory"), "(no memory yet)")?,
        )
        .replace("{CLI}", CLI_NAME)
        .replace("{NAME}", &name)
        .replace("{PROGRAM}", program.trim_end());
    Ok(rendered)
}

/// The header is YAML-ish and unquoted, so a value containing a newline would break the block.
fn single_line(value: &str) -> String {
    value.replace(['\n', '\r'], " ")
}

fn bullet_list(dir: &Path, empty: &str) -> Result<String> {
    let mut names = Vec::new();
    match std::fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = io(entry, || format!("reading {}", dir.display()))?;
                if entry.path().is_file() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    // `.gitkeep` exists to make an empty dir committable; it is not a memory.
                    if !name.starts_with('.') {
                        names.push(name);
                    }
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(crate::Error::Io {
                context: format!("listing {}", dir.display()),
                source: error,
            })
        }
    }
    if names.is_empty() {
        return Ok(empty.to_string());
    }
    names.sort();
    Ok(names
        .into_iter()
        .map(|name| format!("- {name}"))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Where a compiled prompt is archived for a run, so a failed run can be reproduced exactly.
pub fn prompt_archive_path(runs_dir: &Path, run_id: &str) -> PathBuf {
    runs_dir.join(format!("{run_id}.prompt.md"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Researcher");
        std::fs::create_dir_all(folder.join("Memory")).unwrap();
        std::fs::create_dir_all(folder.join("Tools")).unwrap();
        std::fs::write(
            folder.join("Program.md"),
            "# Research\n\nFind things out.\n",
        )
        .unwrap();
        dir
    }

    fn compile(folder: &Path, values: BTreeMap<String, String>) -> String {
        compile_firmware(&FirmwareInput {
            program_folder: folder,
            values,
        })
        .unwrap()
    }

    #[test]
    fn empty_dirs_render_placeholders_and_the_program_is_inlined() {
        let dir = fixture();
        let folder = dir.path().join("Researcher");
        let text = compile(&folder, BTreeMap::new());
        assert!(text.contains("(no memory yet)"));
        assert!(text.contains("(no tools yet)"));
        assert!(text.contains("Find things out."));
    }

    #[test]
    fn memory_and_tools_are_listed_sorted_with_dotfiles_hidden() {
        let dir = fixture();
        let folder = dir.path().join("Researcher");
        std::fs::write(folder.join("Memory/zebra.md"), "z").unwrap();
        std::fs::write(folder.join("Memory/apple.md"), "a").unwrap();
        std::fs::write(folder.join("Memory/.gitkeep"), "").unwrap();
        std::fs::write(folder.join("Tools/check.sh"), "#!/bin/sh\n").unwrap();
        let text = compile(&folder, BTreeMap::new());
        let memory_block = text.split("**Memory:**").nth(1).unwrap();
        assert!(memory_block.starts_with("\n- apple.md\n- zebra.md"));
        assert!(!text.contains(".gitkeep"));
        assert!(text.contains("- check.sh"));
    }

    #[test]
    fn the_header_is_sorted_and_current_time_is_injected_only_when_absent() {
        let dir = fixture();
        let folder = dir.path().join("Researcher");
        let text = compile(
            &folder,
            BTreeMap::from([
                ("Zulu".to_string(), "last".to_string()),
                ("Alpha".to_string(), "first".to_string()),
            ]),
        );
        let header = text.split("---").nth(1).unwrap();
        assert!(header.find("Alpha: first").unwrap() < header.find("Zulu: last").unwrap());
        assert!(header.contains("CurrentTime: "));

        let pinned = compile(
            &folder,
            BTreeMap::from([(
                "CurrentTime".to_string(),
                "2026-01-01T00:00:00Z".to_string(),
            )]),
        );
        assert!(pinned.contains("CurrentTime: 2026-01-01T00:00:00Z"));
    }

    #[test]
    fn multiline_header_values_cannot_break_the_block() {
        let dir = fixture();
        let folder = dir.path().join("Researcher");
        let text = compile(
            &folder,
            BTreeMap::from([("Task".to_string(), "line one\nline two".to_string())]),
        );
        assert!(text.contains("Task: line one line two"));
    }

    #[test]
    fn the_memory_loop_instructions_name_this_cli_and_this_promptware() {
        let dir = fixture();
        let folder = dir.path().join("Researcher");
        let text = compile(&folder, BTreeMap::new());
        assert!(text.contains("open-agents memory read Researcher"));
        assert!(text.contains("open-agents memory write Researcher"));
        assert!(text.contains("open-agents memory delete Researcher"));
        assert!(text.contains("open-agents memory list Researcher"));
        assert!(text.contains("## Reflection"));
    }

    #[test]
    fn a_missing_program_is_an_error_rather_than_an_empty_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Empty");
        std::fs::create_dir_all(&folder).unwrap();
        let error = compile_firmware(&FirmwareInput {
            program_folder: &folder,
            values: BTreeMap::new(),
        })
        .unwrap_err();
        assert!(matches!(error, crate::Error::MissingProgram { .. }));
    }
}
