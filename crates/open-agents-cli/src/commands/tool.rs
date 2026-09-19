//! `open-agents tool list|write`.
//!
//! A promptware's Tools directory holds scripts its program can call. They are listed in the
//! firmware, so writing one is how an agent teaches itself a new capability that outlives the run.

use anyhow::{Context as _, Result};
use open_agents_core::promptware;

use super::open_promptware;
use crate::cli::ToolCommand;
use crate::context::{read_stdin, Context};

pub fn execute(context: &Context, command: ToolCommand) -> Result<()> {
    match command {
        ToolCommand::List { promptware: name } => {
            let pw = open_promptware(context, &name)?;
            let dir = pw.tools_dir();
            let mut tools: Vec<String> = match std::fs::read_dir(&dir) {
                Ok(entries) => entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .filter(|name| !name.starts_with('.'))
                    .collect(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(error) => {
                    return Err(
                        anyhow::Error::new(error).context(format!("reading {}", dir.display()))
                    )
                }
            };
            tools.sort();
            context.emit(&tools, || {
                if tools.is_empty() {
                    "(no tools yet)".to_string()
                } else {
                    tools.join("\n")
                }
            })
        }

        ToolCommand::Write {
            promptware: pw_name,
            name,
            content,
        } => {
            let pw = open_promptware(context, &pw_name)?;
            let body = match content {
                Some(text) => text,
                None => read_stdin().context("reading the tool body from stdin")?,
            };
            let path = promptware::write_tool(&pw.root, &name, &body)?;
            context.emit(
                &serde_json::json!({ "promptware": pw_name, "tool": name, "path": path }),
                || format!("wrote {} (executable)", path.display()),
            )
        }
    }
}
