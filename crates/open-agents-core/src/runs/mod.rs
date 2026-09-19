//! Running an agent and recording what happened.
//!
//! [`supervisor`] owns the child process: it streams stdout and stderr line by line, notices when
//! the agent has emitted its terminal result event, and makes sure nothing is left running when the
//! run ends for any reason. [`store`] is the SQLite index of past runs.

mod events;
mod store;
mod supervisor;

pub use events::{parse_terminal_result, TerminalResult};
pub use store::{log_path, RunRecord, RunStatus, RunStore};
pub use supervisor::{
    kill_process_group, run_agent, OutputLine, RunOutcome, RunSupervisorOptions, Termination,
    DEFAULT_POST_RESULT_GRACE, KILL_GRACE,
};
