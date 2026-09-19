//! `open-agents runs list|show|logs|cancel|purge` (also reachable as `job`).

use std::io::Write as _;
use std::process::ExitCode;

use anyhow::{bail, Result};
use open_agents_core::runs::{kill_process_group, log_path, RunRecord, RunStatus, RunStore};

use crate::cli::RunsCommand;
use crate::context::Context;

pub async fn execute(context: &Context, command: RunsCommand) -> Result<ExitCode> {
    let store = RunStore::open(&context.home.database_path())?;
    match command {
        RunsCommand::List { status, limit } => {
            list(context, &store, status.as_deref(), limit)?;
            Ok(ExitCode::SUCCESS)
        }
        RunsCommand::Show { id } => {
            let record = require(&store, &id)?;
            show(context, &record)?;
            Ok(if record.status == RunStatus::Failed {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            })
        }
        RunsCommand::Logs { id, follow } => {
            logs(context, &store, &id, follow).await?;
            Ok(ExitCode::SUCCESS)
        }
        RunsCommand::Cancel { id } => cancel(context, &store, &id).await,
        RunsCommand::Purge { older_than_days } => {
            purge(context, &store, older_than_days)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn require(store: &RunStore, id: &str) -> Result<RunRecord> {
    // Ids are zero-padded, but nobody types `00007`.
    let padded = normalize_id(id);
    match store.get(&padded)? {
        Some(record) => Ok(record),
        None => bail!("no run {id}"),
    }
}

fn normalize_id(id: &str) -> String {
    match id.trim().parse::<u64>() {
        Ok(number) => format!("{number:05}"),
        Err(_) => id.trim().to_string(),
    }
}

fn parse_status(raw: &str) -> Result<RunStatus> {
    Ok(
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "running" => RunStatus::Running,
            "succeeded" | "success" | "ok" => RunStatus::Succeeded,
            "failed" | "failure" => RunStatus::Failed,
            "cancelled" | "canceled" => RunStatus::Cancelled,
            "timed_out" | "timeout" => RunStatus::TimedOut,
            other => {
                bail!("unknown status '{other}' (running, succeeded, failed, cancelled, timed_out)")
            }
        },
    )
}

fn list(context: &Context, store: &RunStore, status: Option<&str>, limit: usize) -> Result<()> {
    let status = status.map(parse_status).transpose()?;
    let records = store.list(status, limit)?;
    context.emit(&records, || {
        if records.is_empty() {
            return "no runs yet".to_string();
        }
        records
            .iter()
            .map(|record| {
                let when = record.created_at.get(..19).unwrap_or(&record.created_at);
                let what = record
                    .promptware
                    .clone()
                    .unwrap_or_else(|| truncate(&record.prompt, 48));
                format!(
                    "{}  {:<10} {:<10} {when}  {what}",
                    record.id,
                    // `RunStatus`'s Display writes straight to the formatter, which silently
                    // discards the width -- the &str does honour it.
                    record.status.as_str(),
                    record.provider
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn show(context: &Context, record: &RunRecord) -> Result<()> {
    context.emit(record, || {
        let mut out = String::new();
        let mut row = |label: &str, value: String| {
            if !value.is_empty() {
                out.push_str(&format!("{label:<12} {value}\n"));
            }
        };
        row("id", record.id.clone());
        row("status", record.status.to_string());
        row("provider", record.provider.clone());
        row("model", record.model.clone().unwrap_or_default());
        row("effort", record.effort.clone().unwrap_or_default());
        row("promptware", record.promptware.clone().unwrap_or_default());
        row("created", record.created_at.clone());
        row("finished", record.finished_at.clone().unwrap_or_default());
        row(
            "exit",
            record.exit_code.map(|c| c.to_string()).unwrap_or_default(),
        );
        row("cwd", record.working_directory.clone());
        row("log", record.log_path.clone().unwrap_or_default());
        row("prompt", record.prompt_path.clone().unwrap_or_default());
        row("error", record.error.clone().unwrap_or_default());
        out.push_str(&format!("\ncommand      {}\n", record.command));
        out.push_str(&format!("\n--- task ---\n{}\n", record.prompt));
        out
    })
}

async fn logs(context: &Context, store: &RunStore, id: &str, follow: bool) -> Result<()> {
    let record = require(store, id)?;
    let path = record
        .log_path
        .clone()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| log_path(&context.home.runs_dir(), &record.id));

    let mut offset = print_from(&path, 0, context.json)?;
    if !follow {
        return Ok(());
    }
    // Poll rather than watch: a run writes a line every few seconds at most, the file is local,
    // and a filesystem watcher would be a dependency and a platform matrix for no gain.
    loop {
        let current = store.get(&record.id)?;
        offset = print_from(&path, offset, context.json)?;
        match current.map(|r| r.status) {
            Some(RunStatus::Running) | None => {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
            Some(_) => {
                // One last read: the finaliser may have won the race with the last few lines.
                print_from(&path, offset, context.json)?;
                return Ok(());
            }
        }
    }
}

/// Print the log from `offset`, returning the new offset.
fn print_from(path: &std::path::Path, offset: u64, json: bool) -> Result<u64> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(offset),
        Err(error) => {
            return Err(anyhow::Error::new(error).context(format!("reading {}", path.display())))
        }
    };
    file.seek(SeekFrom::Start(offset))?;
    let mut text = String::new();
    let read = file.read_to_string(&mut text)?;

    let mut out = std::io::stdout().lock();
    for line in text.lines() {
        if json {
            // The log is already one JSON object per line; pass it through untouched.
            writeln!(out, "{line}")?;
            continue;
        }
        // Unwrap the envelope for human reading; a malformed line is printed as-is rather than
        // dropped, because a truncated log is exactly when you most want to see the raw bytes.
        match serde_json::from_str::<serde_json::Value>(line) {
            Ok(value) => {
                let text = value.get("text").and_then(|t| t.as_str()).unwrap_or(line);
                writeln!(out, "{text}")?;
            }
            Err(_) => writeln!(out, "{line}")?,
        }
    }
    out.flush()?;
    Ok(offset + read as u64)
}

async fn cancel(context: &Context, store: &RunStore, id: &str) -> Result<ExitCode> {
    let record = require(store, id)?;
    if record.status != RunStatus::Running {
        context.emit(
            &serde_json::json!({ "id": record.id, "status": record.status, "cancelled": false }),
            || format!("{} already finished ({})", record.id, record.status),
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let Some(pid) = record.pid else {
        // The row says running but nothing recorded a pid: the launcher died between the insert
        // and the spawn. Mark it so the list stops lying.
        store.finish(
            &record.id,
            RunStatus::Failed,
            None,
            Some("the launching process went away before the agent started"),
        )?;
        bail!("{} has no recorded pid; marked it failed", record.id);
    };

    // Claim the row *before* killing. The supervising process notices its agent die within the
    // SIGTERM grace and finalises the run itself; if it gets there first the guarded UPDATE in
    // `finish` keeps its verdict and this cancellation is recorded as a plain failure.
    let claimed = store.finish(&record.id, RunStatus::Cancelled, None, None)?;
    kill_process_group(pid).await;
    if !claimed {
        let now = store.get(&record.id)?;
        bail!(
            "{} finished on its own before it could be cancelled ({})",
            record.id,
            now.map(|r| r.status.to_string())
                .unwrap_or_else(|| "gone".into())
        );
    }
    context.emit(
        &serde_json::json!({ "id": record.id, "pid": pid, "cancelled": true }),
        || format!("cancelled {} (pid {pid})", record.id),
    )?;
    Ok(ExitCode::SUCCESS)
}

fn purge(context: &Context, store: &RunStore, older_than_days: i64) -> Result<()> {
    let cutoff = (chrono::Utc::now() - chrono::Duration::days(older_than_days)).to_rfc3339();
    // Collect the log paths first: once the rows are gone there is nothing left pointing at them.
    let doomed: Vec<RunRecord> = store
        .list(None, usize::MAX)?
        .into_iter()
        .filter(|record| record.status != RunStatus::Running && record.created_at < cutoff)
        .collect();
    let removed = store.purge_before(&cutoff)?;
    for record in &doomed {
        for path in [record.log_path.as_ref(), record.prompt_path.as_ref()]
            .into_iter()
            .flatten()
        {
            let _ = std::fs::remove_file(path);
        }
    }
    context.emit(
        &serde_json::json!({ "removed": removed, "cutoff": cutoff }),
        || {
            format!(
                "purged {removed} run{}",
                if removed == 1 { "" } else { "s" }
            )
        },
    )
}

fn truncate(text: &str, width: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= width {
        return flat;
    }
    let kept: String = flat.chars().take(width.saturating_sub(1)).collect();
    format!("{kept}…")
}
