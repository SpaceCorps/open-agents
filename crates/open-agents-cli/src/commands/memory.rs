//! `open-agents memory list|read|write|delete`.
//!
//! These four commands are the whole implementation of the self-learning loop. The firmware tells
//! the agent to call them; nothing else closes the loop. `write` reading its body from stdin is
//! what makes the heredoc in the firmware's Reflection section work.

use anyhow::{Context as _, Result};
use open_agents_core::promptware;

use super::open_promptware;
use crate::cli::MemoryCommand;
use crate::context::{read_stdin, Context};

pub fn execute(context: &Context, command: MemoryCommand) -> Result<()> {
    match command {
        MemoryCommand::List { promptware: name } => {
            let pw = open_promptware(context, &name)?;
            let files = promptware::list_memory(&pw.root)?;
            context.emit(&files, || {
                if files.is_empty() {
                    "(no memory yet)".to_string()
                } else {
                    files.join("\n")
                }
            })
        }

        MemoryCommand::Read {
            promptware: name,
            files,
        } => {
            let pw = open_promptware(context, &name)?;
            // No filenames means all of them -- the agent's usual first move in a run.
            let files = if files.is_empty() {
                promptware::list_memory(&pw.root)?
            } else {
                files
            };
            let body = promptware::read_memory(&pw.root, &files)?;
            context.emit(
                &serde_json::json!({ "promptware": name, "files": files, "content": body }),
                || body.clone(),
            )
        }

        MemoryCommand::Write {
            promptware: name,
            file,
            content,
        } => {
            let pw = open_promptware(context, &name)?;
            let body = match content {
                Some(text) => text,
                None => read_stdin().context("reading the memory body from stdin")?,
            };
            let path = promptware::write_memory(&pw.root, &file, &body)?;
            context.emit(
                &serde_json::json!({ "promptware": name, "file": file, "path": path, "bytes": body.len() }),
                || format!("wrote {}", path.display()),
            )
        }

        MemoryCommand::Delete {
            promptware: name,
            file,
        } => {
            let pw = open_promptware(context, &name)?;
            let removed = promptware::delete_memory(&pw.root, &file)?;
            context.emit(
                &serde_json::json!({ "promptware": name, "file": file, "deleted": removed }),
                || {
                    if removed {
                        format!("deleted {file}")
                    } else {
                        format!("{file} was not there")
                    }
                },
            )
        }
    }
}
