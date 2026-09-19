//! `open-agents promptware list|show|new|edit|remove`.

use std::collections::BTreeMap;

use anyhow::{bail, Context as _, Result};
use open_agents_core::promptware::{self, compile_firmware, FirmwareInput, Promptware};

use super::open_promptware;
use crate::cli::PromptwareCommand;
use crate::context::Context;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PromptwareRow {
    name: String,
    path: String,
    memory_files: usize,
    has_program: bool,
}

pub fn execute(context: &Context, command: PromptwareCommand) -> Result<()> {
    match command {
        PromptwareCommand::List => list(context),
        PromptwareCommand::Show { name } => show(context, &name),
        PromptwareCommand::New { name, from } => new(context, &name, from.as_deref()),
        PromptwareCommand::Edit { name } => edit(context, &name),
        PromptwareCommand::Remove { name, force } => remove(context, &name, force),
    }
}

fn list(context: &Context) -> Result<()> {
    let rows: Vec<PromptwareRow> = promptware::list(&context.home)?
        .into_iter()
        .map(|pw| PromptwareRow {
            memory_files: promptware::list_memory(&pw.root)
                .map(|f| f.len())
                .unwrap_or(0),
            has_program: pw.has_program(),
            path: pw.root.display().to_string(),
            name: pw.name,
        })
        .collect();

    context.emit(&rows, || {
        if rows.is_empty() {
            return format!(
                "no promptwares in {} -- create one with `open-agents promptware new <NAME>`",
                context.home.agents_dir().display()
            );
        }
        let width = rows.iter().map(|r| r.name.len()).max().unwrap_or(0);
        rows.iter()
            .map(|row| {
                let program = if row.has_program {
                    ""
                } else {
                    "  (no Program.md)"
                };
                format!(
                    "{:width$}  {} memory file{}{program}",
                    row.name,
                    row.memory_files,
                    if row.memory_files == 1 { "" } else { "s" }
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn show(context: &Context, name: &str) -> Result<()> {
    let pw = open_promptware(context, name)?;
    let firmware = render(&pw, &BTreeMap::new())?;
    context.emit(
        &serde_json::json!({
            "name": pw.name,
            "path": pw.root,
            "memory": promptware::list_memory(&pw.root)?,
            "firmware": firmware,
        }),
        || firmware.clone(),
    )
}

/// Compile a promptware's firmware, with `extra` merged into the header.
///
/// Shared with `run` so that `promptware show` prints byte-for-byte what a run would send. If
/// these two ever diverge, `show` becomes a lie and debugging a bad run gets much harder.
pub fn render(pw: &Promptware, extra: &BTreeMap<String, String>) -> Result<String> {
    if !pw.has_program() {
        bail!(
            "{} has no {} -- write one, or recreate the promptware with `open-agents promptware new {}`",
            pw.root.display(),
            promptware::PROGRAM_FILE,
            pw.name
        );
    }
    let mut values = extra.clone();
    values
        .entry("Promptware".to_string())
        .or_insert_with(|| pw.name.clone());
    Ok(compile_firmware(&FirmwareInput {
        program_folder: &pw.root,
        values,
    })?)
}

fn new(context: &Context, name: &str, from: Option<&std::path::Path>) -> Result<()> {
    if name.contains('/') || name.contains('\\') || name.starts_with('.') {
        bail!("'{name}' is not a usable promptware name: it must be a plain directory name");
    }
    context.ensure_home()?;
    let root = context.home.agent_dir(name);
    let program = from
        .map(|path| {
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
        })
        .transpose()?;
    let created = promptware::scaffold(&root, program.as_deref())?;

    context.emit(
        &serde_json::json!({ "name": name, "path": root, "created": created }),
        || {
            if created {
                format!(
                    "created {}\n  edit {}/Program.md, then run it with:\n    open-agents run --promptware={name} \"<task>\"",
                    root.display(),
                    root.display()
                )
            } else {
                format!("{} already exists; left its Program.md alone", root.display())
            }
        },
    )
}

fn edit(context: &Context, name: &str) -> Result<()> {
    let pw = open_promptware(context, name)?;
    let path = pw.program_path();
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_string());
    // The editor is a command line, not just a binary: `EDITOR="code -w"` is common.
    let parts =
        shell_words::split(&editor).with_context(|| format!("parsing $EDITOR: {editor}"))?;
    let (command, args) = parts
        .split_first()
        .ok_or_else(|| anyhow::anyhow!("$EDITOR is empty"))?;

    let status = std::process::Command::new(command)
        .args(args)
        .arg(&path)
        .status()
        .with_context(|| format!("launching {editor}"))?;
    if !status.success() {
        bail!("{editor} exited with {status}");
    }
    Ok(())
}

fn remove(context: &Context, name: &str, force: bool) -> Result<()> {
    let pw = open_promptware(context, name)?;
    let memory = promptware::list_memory(&pw.root)?;
    if !force {
        bail!(
            "refusing to delete {} ({} memory file{}) -- pass --force if that is what you want",
            pw.root.display(),
            memory.len(),
            if memory.len() == 1 { "" } else { "s" }
        );
    }
    std::fs::remove_dir_all(&pw.root).with_context(|| format!("removing {}", pw.root.display()))?;
    context.emit(
        &serde_json::json!({ "name": pw.name, "path": pw.root, "removed": true }),
        || format!("removed {}", pw.root.display()),
    )
}
