//! `open-agents run` — the command everything else exists to support.
//!
//! The shape of a run:
//!
//! 1. Resolve provider/model/effort from the command line, the promptware's config block, and the
//!    global config, in that order of precedence.
//! 2. Compile the prompt. With `--promptware`, that means wrapping it in the firmware, which lists
//!    the promptware's current memory and instructs the agent to write back what it learns.
//! 3. Build the provider's argv. This is pure, so `--dry-run` can print it without side effects.
//! 4. Insert a `running` row, spawn, stream every line to stdout and to `<id>.jsonl` at once.
//! 5. Finish the row exactly once, using the agent's own verdict rather than the exit code.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::process::ExitCode;

use anyhow::{bail, Context as _, Result};
use open_agents_core::config::Overrides;
use open_agents_core::promptware::{prompt_archive_path, Promptware};
use open_agents_core::providers::{
    build_spec, locate_provider, AgentLaunchConfig, AgentProcessSpec, Provider,
};
use open_agents_core::runs::{
    log_path, run_agent, OutputLine, RunOutcome, RunRecord, RunStatus, RunStore,
    RunSupervisorOptions, Termination,
};

use super::{parse_provider, promptware::render};
use crate::cli::RunArgs;
use crate::context::{read_stdin, stdin_is_piped, Context};

/// How a detaching parent hands its allocated run id to the child it re-execs.
const ADOPT_ID_ENV: &str = "OPEN_AGENTS_ADOPT_RUN_ID";

pub async fn execute(context: &Context, args: RunArgs) -> Result<ExitCode> {
    let prompt = resolve_prompt(&args)?;
    let promptware = resolve_promptware(context, &args)?;

    let resolved = context.config.resolve(
        promptware.as_ref().map(|pw| pw.name.as_str()),
        &Overrides {
            provider: args.provider.clone(),
            model: args.model.clone(),
            effort: args.effort.clone(),
            timeout_seconds: args.timeout,
            base_url: args.base_url.clone(),
        },
    );
    let provider = parse_provider(&resolved.provider)?;

    let working_directory = match &args.cwd {
        Some(dir) => dir
            .canonicalize()
            .with_context(|| format!("resolving --cwd {}", dir.display()))?,
        None => std::env::current_dir()?,
    };

    // The promptware's firmware replaces the prompt; the user's prompt becomes the task inside it.
    let (compiled, promptware_name) = match &promptware {
        Some(pw) => {
            let mut header = BTreeMap::new();
            header.insert("Task".to_string(), prompt.clone());
            header.insert("Provider".to_string(), provider.id().to_string());
            if let Some(model) = &resolved.model {
                header.insert("Model".to_string(), model.clone());
            }
            header.insert(
                "WorkingDirectory".to_string(),
                working_directory.display().to_string(),
            );
            (render(pw, &header)?, Some(pw.name.clone()))
        }
        None => (prompt.clone(), None),
    };

    let launch = AgentLaunchConfig {
        prompt: compiled.clone(),
        working_directory: working_directory.clone(),
        model: resolved.model.clone(),
        effort: resolved.effort.clone(),
        permission_mode: Some(args.permission_mode.as_str().to_string()),
        allowed_tools: args.allowed_tools.clone(),
        denied_tools: args.denied_tools.clone(),
        writable_directories: args.writable_directories.clone(),
        environment_variables: parse_environment(&args.environment)?,
        extra_arguments: args.extra_arguments.clone(),
        system_prompt: args.system_prompt.clone(),
        mcp_servers: Vec::new(),
        timeout_seconds: resolved.timeout_seconds,
        sandbox: sandbox_choice(&args),
        network_access: Some(!args.no_network),
        base_url: resolved.base_url.clone(),
    };

    let spec = build_spec(provider, &launch);

    if args.dry_run {
        // build_spec may have written temp files; nothing is going to consume them.
        for path in &spec.temp_files {
            let _ = std::fs::remove_file(path);
        }
        return dry_run(context, provider, &spec, &compiled).map(|()| ExitCode::SUCCESS);
    }

    if locate_provider(provider).is_none() {
        for path in &spec.temp_files {
            let _ = std::fs::remove_file(path);
        }
        bail!(
            "{} is not installed: no `{}` on PATH.\n  {}",
            provider.label(),
            spec.command,
            provider.install_hint()
        );
    }

    context.ensure_home()?;
    let store = RunStore::open(&context.home.database_path())?;
    // A detached run is this same command re-executed without `--detach`; the parent has already
    // allocated the id and inserted the row, so the child adopts both rather than making a second.
    let adopted = std::env::var(ADOPT_ID_ENV).ok().filter(|id| !id.is_empty());
    let id = match &adopted {
        Some(id) => id.clone(),
        None => store.next_id()?,
    };
    let runs_dir = context.home.runs_dir();
    let log = log_path(&runs_dir, &id);
    let archive = prompt_archive_path(&runs_dir, &id);
    std::fs::write(&archive, &compiled)
        .with_context(|| format!("archiving the prompt to {}", archive.display()))?;

    if adopted.is_none() {
        store.insert(&RunRecord {
            id: id.clone(),
            status: RunStatus::Running,
            provider: provider.id().to_string(),
            model: resolved.model.clone(),
            effort: resolved.effort.clone(),
            promptware: promptware_name.clone(),
            prompt: prompt.clone(),
            working_directory: working_directory.display().to_string(),
            command: spec.display_command(),
            created_at: chrono::Utc::now().to_rfc3339(),
            finished_at: None,
            exit_code: None,
            log_path: Some(log.display().to_string()),
            prompt_path: Some(archive.display().to_string()),
            error: None,
            pid: None,
        })?;
    }

    if args.detach {
        return detach(context, &id);
    }

    context.note(format!("run {id} -> {}", log.display()));
    let outcome = supervise(
        &context.home.database_path(),
        &id,
        &spec,
        &log,
        resolved.timeout_seconds,
        args.quiet,
    )
    .await;

    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            store.finish(&id, RunStatus::Failed, None, Some(&error.to_string()))?;
            return Err(error);
        }
    };

    let status = match outcome.termination {
        Termination::Cancelled => RunStatus::Cancelled,
        Termination::TimedOut => RunStatus::TimedOut,
        _ if outcome.is_success() => RunStatus::Succeeded,
        _ => RunStatus::Failed,
    };
    store.finish(&id, status, outcome.exit_code, None)?;

    report(context, &id, status, &outcome, &log)?;
    Ok(if status == RunStatus::Succeeded {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The prompt, from the argument or from stdin.
///
/// Reading stdin only when something is actually piped in matters: with no prompt and no pipe the
/// user has made a mistake, and hanging on a terminal read is a worse way to say so than an error.
fn resolve_prompt(args: &RunArgs) -> Result<String> {
    if let Some(prompt) = &args.prompt {
        let trimmed = prompt.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if stdin_is_piped() {
        let piped = read_stdin()?;
        if !piped.trim().is_empty() {
            return Ok(piped.trim().to_string());
        }
    }
    bail!("no prompt: pass one as an argument or pipe it on stdin")
}

fn resolve_promptware(context: &Context, args: &RunArgs) -> Result<Option<Promptware>> {
    if let Some(path) = &args.promptware_path {
        return Ok(Some(Promptware::at(path)?));
    }
    match &args.promptware {
        Some(name) => Ok(Some(super::open_promptware(context, name)?)),
        None => Ok(None),
    }
}

/// `--sandbox` / `--no-sandbox` / neither. Neither is `None`, which means the provider's own
/// default — those differ per provider, so this never guesses on the user's behalf.
fn sandbox_choice(args: &RunArgs) -> Option<bool> {
    match (args.sandbox, args.no_sandbox) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

fn parse_environment(pairs: &[String]) -> Result<BTreeMap<String, String>> {
    pairs
        .iter()
        .map(|pair| match pair.split_once('=') {
            Some((key, value)) if !key.is_empty() => Ok((key.to_string(), value.to_string())),
            _ => bail!("--env expects KEY=VALUE, got '{pair}'"),
        })
        .collect()
}

fn dry_run(
    context: &Context,
    provider: Provider,
    spec: &AgentProcessSpec,
    compiled: &str,
) -> Result<()> {
    let payload = serde_json::json!({
        "provider": provider.id(),
        "command": spec.display_command(),
        "workingDirectory": spec.working_directory,
        "environment": spec.environment,
        "stdin": spec.redirect_stdin,
        "prompt": compiled,
    });
    context.emit(&payload, || {
        format!("{}\n\n--- prompt ---\n{compiled}", spec.display_command())
    })
}

/// Spawn the agent, stream its output to stdout and to the log at the same time.
///
/// Takes the database path rather than an open store because the pid has to be written from inside
/// the spawn callback: `runs cancel` on a detached run has nothing but that pid to work with, and
/// recording it after the run finishes would be recording it exactly too late. A rusqlite
/// connection is not `Sync`, so the callback opens its own -- WAL mode is what makes that safe.
async fn supervise(
    database: &std::path::Path,
    id: &str,
    spec: &AgentProcessSpec,
    log: &std::path::Path,
    timeout_seconds: Option<u64>,
    quiet: bool,
) -> Result<RunOutcome> {
    let mut file =
        std::fs::File::create(log).with_context(|| format!("creating {}", log.display()))?;

    let database = database.to_path_buf();
    let run_id = id.to_string();
    let options = RunSupervisorOptions {
        timeout: timeout_seconds.map(std::time::Duration::from_secs),
        on_spawn: Some(Box::new(move |pid| {
            // Best effort: a run whose pid could not be stored is still a valid run, it just
            // cannot be cancelled from another terminal.
            if let Ok(store) = RunStore::open(&database) {
                let _ = store.set_pid(&run_id, Some(pid));
            }
        })),
        ..Default::default()
    };

    let outcome = run_agent(spec, options, move |line: OutputLine| {
        // The log keeps both streams, tagged, because a provider's diagnostics on stderr are
        // usually what explains a failure that stdout reported as a clean result.
        let _ = writeln!(
            file,
            "{}",
            serde_json::json!({
                "stream": if line.is_stderr { "stderr" } else { "stdout" },
                "text": line.text,
            })
        );
        if !quiet {
            if line.is_stderr {
                eprintln!("{}", line.text);
            } else {
                println!("{}", line.text);
            }
        }
    })
    .await?;

    Ok(outcome)
}

/// `--detach`: re-exec ourselves without `--detach`, and return once the child is launched.
///
/// Re-execing rather than backgrounding the supervisor in-process keeps one code path for actually
/// running an agent -- the detached run is the same `run` command, just not waited on.
fn detach(context: &Context, id: &str) -> Result<ExitCode> {
    let executable = std::env::current_exe().context("finding this executable")?;
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|arg| arg != "--detach")
        .collect();

    let log = log_path(&context.home.runs_dir(), id);
    let mut command = std::process::Command::new(executable);
    command
        .args(&args)
        .env("OPEN_AGENTS_HOME", context.home.path())
        .env(ADOPT_ID_ENV, id)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Its own session, so closing this terminal does not take the run with it.
        command.process_group(0);
    }
    let child = command.spawn().context("launching the detached run")?;

    context.emit(
        &serde_json::json!({ "id": id, "pid": child.id(), "log": log, "detached": true }),
        || {
            format!(
                "{id} (pid {})\n  open-agents runs logs {id} --follow",
                child.id()
            )
        },
    )?;
    Ok(ExitCode::SUCCESS)
}

fn report(
    context: &Context,
    id: &str,
    status: RunStatus,
    outcome: &RunOutcome,
    log: &std::path::Path,
) -> Result<()> {
    let payload = serde_json::json!({
        "id": id,
        "status": status,
        "exitCode": outcome.exit_code,
        "termination": format!("{:?}", outcome.termination).to_lowercase(),
        "log": log,
    });
    if context.json {
        return context.emit(&payload, String::new);
    }
    let detail = match outcome.termination {
        Termination::TimedOut => " (timed out)".to_string(),
        Termination::Cancelled => " (cancelled)".to_string(),
        Termination::GraceExceeded => " (agent reported a result but did not exit)".to_string(),
        Termination::Exited => match outcome.exit_code {
            Some(0) | None => String::new(),
            Some(code) => format!(" (exit {code})"),
        },
    };
    context.note(format!("run {id}: {status}{detail}"));
    Ok(())
}
