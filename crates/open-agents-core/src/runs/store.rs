//! The run index: what was run, with what, and how it went.
//!
//! SQLite rather than JSON files because two concurrent `open-agents run` invocations must be able
//! to allocate ids and claim dedupe keys without racing, and rather than a server database because
//! this has to work from `cargo install` with no daemon.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::{Error, Result};

/// Bumped whenever [`migrate`] gains a step. Migrations are forward-only and numbered.
const SCHEMA_VERSION: i64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Running => "running",
            RunStatus::Succeeded => "succeeded",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
            RunStatus::TimedOut => "timed_out",
        }
    }

    fn parse(raw: &str) -> Self {
        match raw {
            "succeeded" => RunStatus::Succeeded,
            "cancelled" => RunStatus::Cancelled,
            "timed_out" => RunStatus::TimedOut,
            "running" => RunStatus::Running,
            _ => RunStatus::Failed,
        }
    }
}

impl std::fmt::Display for RunStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    /// Zero-padded 5-digit id, so runs sort lexically as well as numerically.
    pub id: String,
    pub status: RunStatus,
    pub provider: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub promptware: Option<String>,
    pub prompt: String,
    pub working_directory: String,
    pub command: String,
    pub created_at: String,
    pub finished_at: Option<String>,
    pub exit_code: Option<i32>,
    pub log_path: Option<String>,
    pub prompt_path: Option<String>,
    pub error: Option<String>,
    /// The agent process's pid while it is running, so `runs cancel` can reach a detached run.
    /// Cleared on finish; meaningless once `status` has left `running`.
    pub pid: Option<u32>,
}

pub struct RunStore {
    connection: Connection,
}

impl RunStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| Error::Io {
                context: format!("creating {}", parent.display()),
                source,
            })?;
        }
        let connection = Connection::open(path).map_err(sqlite)?;
        // WAL lets a `run --follow` reader coexist with a concurrent writer.
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .map_err(sqlite)?;
        connection
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(sqlite)?;
        let store = Self { connection };
        store.migrate()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        let store = Self {
            connection: Connection::open_in_memory().map_err(sqlite)?,
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        let current: i64 = self
            .connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(sqlite)?;
        if current >= SCHEMA_VERSION {
            return Ok(());
        }
        if current < 1 {
            self.connection
                .execute_batch(
                    "CREATE TABLE runs (
                        id                TEXT PRIMARY KEY,
                        status            TEXT NOT NULL,
                        provider          TEXT NOT NULL,
                        model             TEXT,
                        effort            TEXT,
                        promptware        TEXT,
                        prompt            TEXT NOT NULL,
                        working_directory TEXT NOT NULL,
                        command           TEXT NOT NULL,
                        created_at        TEXT NOT NULL,
                        finished_at       TEXT,
                        exit_code         INTEGER,
                        log_path          TEXT,
                        prompt_path       TEXT,
                        error             TEXT,
                        pid               INTEGER
                     );
                     CREATE INDEX runs_created_at ON runs (created_at DESC);
                     CREATE INDEX runs_status ON runs (status);",
                )
                .map_err(sqlite)?;
        }
        self.connection
            .pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(sqlite)?;
        Ok(())
    }

    /// Allocate the next id. Ids are sequential rather than random so a person can type one.
    pub fn next_id(&self) -> Result<String> {
        let highest: Option<String> = self
            .connection
            .query_row("SELECT id FROM runs ORDER BY id DESC LIMIT 1", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(sqlite)?;
        let next = highest
            .and_then(|id| id.parse::<u64>().ok())
            .unwrap_or(0)
            .saturating_add(1);
        Ok(format!("{next:05}"))
    }

    pub fn insert(&self, record: &RunRecord) -> Result<()> {
        self.connection
            .execute(
                "INSERT INTO runs (id, status, provider, model, effort, promptware, prompt,
                                   working_directory, command, created_at, finished_at,
                                   exit_code, log_path, prompt_path, error, pid)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                params![
                    record.id,
                    record.status.as_str(),
                    record.provider,
                    record.model,
                    record.effort,
                    record.promptware,
                    record.prompt,
                    record.working_directory,
                    record.command,
                    record.created_at,
                    record.finished_at,
                    record.exit_code,
                    record.log_path,
                    record.prompt_path,
                    record.error,
                    record.pid,
                ],
            )
            .map_err(sqlite)?;
        Ok(())
    }

    /// Record the end of a run. Only ever moves a run out of `running`, so a late-arriving
    /// finaliser cannot overwrite the reason a run was cancelled.
    pub fn finish(
        &self,
        id: &str,
        status: RunStatus,
        exit_code: Option<i32>,
        error: Option<&str>,
    ) -> Result<bool> {
        let changed = self
            .connection
            .execute(
                "UPDATE runs SET status = ?2, exit_code = ?3, error = ?4, finished_at = ?5,
                        pid = NULL
                 WHERE id = ?1 AND status = 'running'",
                params![
                    id,
                    status.as_str(),
                    exit_code,
                    error,
                    chrono::Utc::now().to_rfc3339()
                ],
            )
            .map_err(sqlite)?;
        Ok(changed > 0)
    }

    /// Record the live pid once the child has been spawned.
    pub fn set_pid(&self, id: &str, pid: Option<u32>) -> Result<()> {
        self.connection
            .execute(
                "UPDATE runs SET pid = ?2 WHERE id = ?1 AND status = 'running'",
                params![id, pid.map(|pid| pid as i64)],
            )
            .map_err(sqlite)?;
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<Option<RunRecord>> {
        self.connection
            .query_row(
                "SELECT id, status, provider, model, effort, promptware, prompt,
                        working_directory, command, created_at, finished_at,
                        exit_code, log_path, prompt_path, error, pid
                 FROM runs WHERE id = ?1",
                params![id],
                row_to_record,
            )
            .optional()
            .map_err(sqlite)
    }

    /// Most recent first.
    pub fn list(&self, status: Option<RunStatus>, limit: usize) -> Result<Vec<RunRecord>> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, status, provider, model, effort, promptware, prompt,
                        working_directory, command, created_at, finished_at,
                        exit_code, log_path, prompt_path, error, pid
                 FROM runs
                 WHERE (?1 IS NULL OR status = ?1)
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?2",
            )
            .map_err(sqlite)?;
        let rows = statement
            .query_map(
                params![status.map(|s| s.as_str()), limit as i64],
                row_to_record,
            )
            .map_err(sqlite)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(sqlite)
    }

    /// Delete finished runs older than `cutoff`, returning how many went.
    pub fn purge_before(&self, cutoff: &str) -> Result<usize> {
        let removed = self
            .connection
            .execute(
                "DELETE FROM runs WHERE status != 'running' AND created_at < ?1",
                params![cutoff],
            )
            .map_err(sqlite)?;
        Ok(removed)
    }
}

fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunRecord> {
    let status: String = row.get(1)?;
    Ok(RunRecord {
        id: row.get(0)?,
        status: RunStatus::parse(&status),
        provider: row.get(2)?,
        model: row.get(3)?,
        effort: row.get(4)?,
        promptware: row.get(5)?,
        prompt: row.get(6)?,
        working_directory: row.get(7)?,
        command: row.get(8)?,
        created_at: row.get(9)?,
        finished_at: row.get(10)?,
        exit_code: row.get(11)?,
        log_path: row.get(12)?,
        prompt_path: row.get(13)?,
        error: row.get(14)?,
        pid: row.get::<_, Option<i64>>(15)?.map(|pid| pid as u32),
    })
}

fn sqlite(error: rusqlite::Error) -> Error {
    Error::Other(anyhow::Error::new(error).context("run database"))
}

/// Where a run's streamed output is archived.
pub fn log_path(runs_dir: &Path, id: &str) -> PathBuf {
    runs_dir.join(format!("{id}.jsonl"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str) -> RunRecord {
        RunRecord {
            id: id.to_string(),
            status: RunStatus::Running,
            provider: "claude".into(),
            model: Some("opus".into()),
            effort: None,
            promptware: Some("Researcher".into()),
            prompt: "find things".into(),
            working_directory: "/tmp".into(),
            command: "claude --print -".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            finished_at: None,
            exit_code: None,
            log_path: None,
            prompt_path: None,
            error: None,
            pid: None,
        }
    }

    #[test]
    fn finishing_a_run_clears_its_pid() {
        let store = RunStore::open_in_memory().unwrap();
        store.insert(&record("00001")).unwrap();
        store.set_pid("00001", Some(4242)).unwrap();
        assert_eq!(store.get("00001").unwrap().unwrap().pid, Some(4242));
        store
            .finish("00001", RunStatus::Succeeded, Some(0), None)
            .unwrap();
        assert_eq!(store.get("00001").unwrap().unwrap().pid, None);
    }

    #[test]
    fn ids_are_sequential_and_zero_padded() {
        let store = RunStore::open_in_memory().unwrap();
        assert_eq!(store.next_id().unwrap(), "00001");
        store.insert(&record("00001")).unwrap();
        assert_eq!(store.next_id().unwrap(), "00002");
    }

    #[test]
    fn a_run_can_only_be_finished_once() {
        let store = RunStore::open_in_memory().unwrap();
        store.insert(&record("00001")).unwrap();
        assert!(store
            .finish("00001", RunStatus::Cancelled, None, None)
            .unwrap());
        // A late finaliser must not overwrite the cancellation.
        assert!(!store
            .finish("00001", RunStatus::Succeeded, Some(0), None)
            .unwrap());
        assert_eq!(
            store.get("00001").unwrap().unwrap().status,
            RunStatus::Cancelled
        );
    }

    #[test]
    fn listing_filters_by_status_and_returns_newest_first() {
        let store = RunStore::open_in_memory().unwrap();
        for (id, created) in [
            ("00001", "2026-01-01T00:00:00Z"),
            ("00002", "2026-02-01T00:00:00Z"),
        ] {
            let mut r = record(id);
            r.created_at = created.into();
            store.insert(&r).unwrap();
        }
        store
            .finish("00001", RunStatus::Succeeded, Some(0), None)
            .unwrap();
        let all = store.list(None, 10).unwrap();
        assert_eq!(all[0].id, "00002");
        let done = store.list(Some(RunStatus::Succeeded), 10).unwrap();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].id, "00001");
    }

    #[test]
    fn purge_spares_running_runs() {
        let store = RunStore::open_in_memory().unwrap();
        store.insert(&record("00001")).unwrap();
        let mut finished = record("00002");
        finished.status = RunStatus::Succeeded;
        store.insert(&finished).unwrap();
        assert_eq!(store.purge_before("2027-01-01T00:00:00Z").unwrap(), 1);
        assert!(store.get("00001").unwrap().is_some());
    }

    #[test]
    fn a_reopened_database_keeps_its_runs_and_does_not_remigrate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("runs.sqlite3");
        RunStore::open(&path)
            .unwrap()
            .insert(&record("00001"))
            .unwrap();
        let reopened = RunStore::open(&path).unwrap();
        assert!(reopened.get("00001").unwrap().is_some());
    }
}
