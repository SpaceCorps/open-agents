//! Spawning an agent CLI and making sure it does not outlive its run.

use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

use super::events::{parse_terminal_result, TerminalResult};
use crate::error::{Error, Result};
use crate::providers::AgentProcessSpec;

/// How long to wait after the agent's terminal result before killing it.
///
/// Several of these CLIs print their answer and then spend a while flushing telemetry or tearing
/// down MCP servers. Waiting forever means a hung child holds the run open; not waiting at all
/// truncates output that is still arriving.
pub const DEFAULT_POST_RESULT_GRACE: Duration = Duration::from_secs(20);

/// SIGTERM, then this long, then SIGKILL — when the agent is being asked to stop.
pub const KILL_GRACE: Duration = Duration::from_secs(3);

/// The same, for a group whose leader has already exited.
///
/// Anything still alive there is an orphaned grandchild with nobody waiting on its shutdown, so
/// there is no graceful exit worth waiting for. Using [`KILL_GRACE`] here instead would add three
/// seconds of dead time to the end of every successful run.
const ORPHAN_GRACE: Duration = Duration::from_millis(200);

/// One line of agent output.
#[derive(Debug, Clone)]
pub struct OutputLine {
    pub text: String,
    pub is_stderr: bool,
}

/// Why the run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Termination {
    /// The process exited on its own.
    Exited,
    /// The caller cancelled it.
    Cancelled,
    /// The overall timeout elapsed.
    TimedOut,
    /// The agent reported a result but did not exit within the grace period.
    GraceExceeded,
}

#[derive(Debug, Clone)]
pub struct RunOutcome {
    pub exit_code: Option<i32>,
    pub termination: Termination,
    /// The agent's self-reported verdict, when it emitted one.
    pub result: Option<TerminalResult>,
}

impl RunOutcome {
    /// A run succeeded if the agent said so; failing that, if it exited zero.
    ///
    /// The agent's own verdict wins because several of these CLIs exit 0 having reported a failed
    /// turn — the exit code describes the CLI, not the work.
    pub fn is_success(&self) -> bool {
        if self.termination != Termination::Exited && self.termination != Termination::GraceExceeded
        {
            return false;
        }
        match self.result {
            Some(result) => result.is_success,
            None => self.exit_code == Some(0),
        }
    }
}

pub struct RunSupervisorOptions {
    /// Hard ceiling on the whole run.
    pub timeout: Option<Duration>,
    /// How long the agent may take to exit after reporting its result.
    pub post_result_grace: Duration,
    /// Flips to `true` to cancel the run.
    pub cancel: watch::Receiver<bool>,
    /// Called once with the child's pid, as soon as it is spawned. The run store records it so
    /// that `runs cancel` can reach a run whose launching process has already gone away.
    pub on_spawn: Option<Box<dyn FnOnce(u32) + Send>>,
}

impl Default for RunSupervisorOptions {
    fn default() -> Self {
        let (_tx, rx) = watch::channel(false);
        Self {
            timeout: None,
            post_result_grace: DEFAULT_POST_RESULT_GRACE,
            on_spawn: None,
            // A dropped sender must not park the cancel arm forever, so the receiver is kept alive
            // by leaking its sender — the alternative silently disables cancellation.
            cancel: {
                let (tx, rx2) = watch::channel(false);
                std::mem::forget(tx);
                drop(rx);
                rx2
            },
        }
    }
}

/// Run one agent to completion, calling `on_line` for every line it prints.
///
/// The child is spawned into its own process group so that a timeout or a cancel kills the agent's
/// own subprocesses too; an agent that shelled out to a build is otherwise orphaned and keeps the
/// working tree busy long after the run is reported finished.
pub async fn run_agent<F>(
    spec: &AgentProcessSpec,
    mut options: RunSupervisorOptions,
    mut on_line: F,
) -> Result<RunOutcome>
where
    F: FnMut(OutputLine) + Send + 'static,
{
    let outcome = run_inner(spec, &mut options, &mut on_line).await;
    // Temp files belong to the spec, and this is the only place that knows the child is gone.
    for path in &spec.temp_files {
        let _ = std::fs::remove_file(path);
    }
    outcome
}

async fn run_inner<F>(
    spec: &AgentProcessSpec,
    options: &mut RunSupervisorOptions,
    on_line: &mut F,
) -> Result<RunOutcome>
where
    F: FnMut(OutputLine) + Send + 'static,
{
    let mut command = Command::new(&spec.command);
    command
        .args(&spec.args)
        .envs(
            spec.environment
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str())),
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if spec.redirect_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    if !spec.working_directory.as_os_str().is_empty() {
        command.current_dir(&spec.working_directory);
    }
    #[cfg(unix)]
    {
        // New process group, so signals reach the agent's children as well.
        command.process_group(0);
    }

    let mut child = command.spawn().map_err(|source| Error::Spawn {
        command: spec.command.clone(),
        source,
    })?;
    let pid = child.id();
    if let (Some(on_spawn), Some(pid)) = (options.on_spawn.take(), pid) {
        on_spawn(pid);
    }

    if let (Some(mut stdin), Some(content)) = (child.stdin.take(), spec.stdin_content.clone()) {
        tokio::spawn(async move {
            let _ = stdin.write_all(content.as_bytes()).await;
            // Dropping stdin is what tells the agent the prompt is complete.
            let _ = stdin.shutdown().await;
        });
    }

    let (tx, mut rx) = mpsc::channel::<OutputLine>(100);
    if let Some(stdout) = child.stdout.take() {
        spawn_reader(stdout, tx.clone(), false);
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_reader(stderr, tx.clone(), true);
    }
    drop(tx);

    let deadline = options.timeout.map(|t| tokio::time::Instant::now() + t);
    let mut result: Option<TerminalResult> = None;
    let mut grace_deadline: Option<tokio::time::Instant> = None;
    let killed = Arc::new(AtomicBool::new(false));

    loop {
        let sleep_until = match (deadline, grace_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        tokio::select! {
            // Biased so that pending output is always drained before a deadline fires; otherwise a
            // run that finishes exactly on its timeout loses its last lines.
            biased;

            Some(line) = rx.recv() => {
                if result.is_none() && !line.is_stderr {
                    if let Some(parsed) = parse_terminal_result(&line.text) {
                        result = Some(parsed);
                        grace_deadline = Some(tokio::time::Instant::now() + options.post_result_grace);
                    }
                }
                on_line(line);
            }

            status = child.wait() => {
                let exit_code = status.ok().and_then(|s| s.code());
                // Drain whatever the readers still hold before returning.
                while let Ok(line) = rx.try_recv() {
                    if result.is_none() && !line.is_stderr {
                        if let Some(parsed) = parse_terminal_result(&line.text) {
                            result = Some(parsed);
                        }
                    }
                    on_line(line);
                }
                reap(pid, &killed, ORPHAN_GRACE).await;
                return Ok(RunOutcome { exit_code, termination: Termination::Exited, result });
            }

            changed = options.cancel.changed(), if !*options.cancel.borrow() => {
                if changed.is_ok() && *options.cancel.borrow() {
                    reap(pid, &killed, KILL_GRACE).await;
                    let exit_code = child.wait().await.ok().and_then(|s| s.code());
                    return Ok(RunOutcome { exit_code, termination: Termination::Cancelled, result });
                }
            }

            _ = sleep_maybe(sleep_until) => {
                let hit_grace = grace_deadline.is_some_and(|g| sleep_until == Some(g));
                reap(pid, &killed, KILL_GRACE).await;
                let exit_code = child.wait().await.ok().and_then(|s| s.code());
                let termination = if hit_grace { Termination::GraceExceeded } else { Termination::TimedOut };
                return Ok(RunOutcome { exit_code, termination, result });
            }
        }
    }
}

async fn sleep_maybe(until: Option<tokio::time::Instant>) {
    match until {
        Some(instant) => tokio::time::sleep_until(instant).await,
        // No deadline: park this arm forever rather than spinning.
        None => std::future::pending().await,
    }
}

fn spawn_reader<R>(reader: R, tx: mpsc::Sender<OutputLine>, is_stderr: bool)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(text)) = lines.next_line().await {
            if tx.send(OutputLine { text, is_stderr }).await.is_err() {
                break;
            }
        }
    });
}

/// SIGTERM a run's whole process group, wait, then SIGKILL.
///
/// Public because a detached run outlives the process that launched it: `runs cancel` has only the
/// pid recorded in the run store to work with.
pub async fn kill_process_group(pid: u32) {
    kill_tree(pid, KILL_GRACE).await;
}

/// SIGTERM the whole process group, wait, then SIGKILL. Idempotent.
async fn reap(pid: Option<u32>, killed: &AtomicBool, grace: Duration) {
    if killed.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(pid) = pid else { return };
    kill_tree(pid, grace).await;
}

#[cfg(unix)]
async fn kill_tree(pid: u32, grace: Duration) {
    // Negative pid addresses the process group created by `process_group(0)`.
    let group = -(pid as i32);
    unsafe {
        libc_kill(group, 15);
    }
    tokio::time::sleep(grace).await;
    unsafe {
        libc_kill(group, 9);
    }
}

#[cfg(unix)]
unsafe fn libc_kill(pid: i32, signal: i32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let _ = kill(pid, signal);
}

#[cfg(not(unix))]
async fn kill_tree(pid: u32, _grace: Duration) {
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .output()
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    fn sh(script: &str) -> AgentProcessSpec {
        AgentProcessSpec {
            command: "/bin/sh".to_string(),
            args: vec!["-c".to_string(), script.to_string()],
            environment: BTreeMap::new(),
            working_directory: std::env::temp_dir(),
            stdin_content: None,
            redirect_stdin: false,
            temp_files: Vec::new(),
        }
    }

    fn collector() -> (
        Arc<Mutex<Vec<String>>>,
        impl FnMut(OutputLine) + Send + 'static,
    ) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        (lines, move |line: OutputLine| {
            sink.lock().unwrap().push(line.text);
        })
    }

    #[tokio::test]
    async fn output_is_streamed_and_the_exit_code_is_reported() {
        let (lines, sink) = collector();
        let outcome = run_agent(
            &sh("echo one; echo two 1>&2; exit 3"),
            RunSupervisorOptions::default(),
            sink,
        )
        .await
        .unwrap();
        assert_eq!(outcome.exit_code, Some(3));
        assert_eq!(outcome.termination, Termination::Exited);
        assert!(!outcome.is_success());
        let captured = lines.lock().unwrap().clone();
        assert!(captured.contains(&"one".to_string()));
        assert!(captured.contains(&"two".to_string()));
    }

    #[tokio::test]
    async fn the_agents_own_verdict_beats_a_zero_exit_code() {
        let (_lines, sink) = collector();
        let outcome = run_agent(
            &sh(r#"echo '{"type":"result","is_error":true}'; exit 0"#),
            RunSupervisorOptions::default(),
            sink,
        )
        .await
        .unwrap();
        assert_eq!(outcome.exit_code, Some(0));
        assert!(!outcome.is_success());
    }

    #[tokio::test]
    async fn a_clean_exit_does_not_wait_out_the_kill_grace() {
        // The reaper still runs after a normal exit, to catch orphaned grandchildren -- but it
        // must not spend KILL_GRACE doing it, or every fast run pays three seconds for nothing.
        let started = std::time::Instant::now();
        let (_lines, sink) = collector();
        run_agent(&sh("echo done"), RunSupervisorOptions::default(), sink)
            .await
            .unwrap();
        assert!(
            started.elapsed() < KILL_GRACE,
            "a clean exit took {:?}, which is at least the kill grace",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn a_hung_agent_is_killed_once_its_grace_period_expires() {
        let (_lines, sink) = collector();
        let options = RunSupervisorOptions {
            post_result_grace: Duration::from_millis(200),
            ..Default::default()
        };
        let outcome = run_agent(
            &sh(r#"echo '{"type":"result","is_error":false}'; sleep 30"#),
            options,
            sink,
        )
        .await
        .unwrap();
        assert_eq!(outcome.termination, Termination::GraceExceeded);
        assert!(outcome.result.is_some());
    }

    #[tokio::test]
    async fn the_overall_timeout_terminates_a_silent_agent() {
        let (_lines, sink) = collector();
        let options = RunSupervisorOptions {
            timeout: Some(Duration::from_millis(200)),
            ..Default::default()
        };
        let outcome = run_agent(&sh("sleep 30"), options, sink).await.unwrap();
        assert_eq!(outcome.termination, Termination::TimedOut);
        assert!(!outcome.is_success());
    }

    #[tokio::test]
    async fn cancelling_stops_the_run() {
        let (_lines, sink) = collector();
        let (tx, rx) = watch::channel(false);
        let options = RunSupervisorOptions {
            cancel: rx,
            ..Default::default()
        };
        let handle = tokio::spawn(async move { run_agent(&sh("sleep 30"), options, sink).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        tx.send(true).unwrap();
        let outcome = handle.await.unwrap().unwrap();
        assert_eq!(outcome.termination, Termination::Cancelled);
    }

    #[tokio::test]
    async fn the_prompt_reaches_the_agent_on_stdin() {
        let (lines, sink) = collector();
        let mut spec = sh("cat");
        spec.stdin_content = Some("hello from the prompt".to_string());
        spec.redirect_stdin = true;
        run_agent(&spec, RunSupervisorOptions::default(), sink)
            .await
            .unwrap();
        assert_eq!(
            lines.lock().unwrap().first().unwrap(),
            "hello from the prompt"
        );
    }

    #[tokio::test]
    async fn temp_files_are_removed_when_the_run_ends() {
        let (_lines, sink) = collector();
        let temp = std::env::temp_dir().join(format!("open-agents-test-{}", uuid::Uuid::new_v4()));
        std::fs::write(&temp, "x").unwrap();
        let mut spec = sh("true");
        spec.temp_files = vec![temp.clone()];
        run_agent(&spec, RunSupervisorOptions::default(), sink)
            .await
            .unwrap();
        assert!(!temp.exists());
    }

    #[tokio::test]
    async fn a_missing_binary_is_reported_as_a_spawn_failure() {
        let (_lines, sink) = collector();
        let spec = AgentProcessSpec {
            command: "definitely-not-a-real-agent-binary".to_string(),
            working_directory: std::env::temp_dir(),
            ..Default::default()
        };
        let error = run_agent(&spec, RunSupervisorOptions::default(), sink)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Spawn { .. }));
    }
}
