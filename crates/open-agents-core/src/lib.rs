//! Core of `open-agents`: pick a CLI coding agent, wrap a prompt program around it, and run it.
//!
//! Three layers, each usable on its own:
//!
//! * [`providers`] turns a provider name plus an [`AgentLaunchConfig`](providers::AgentLaunchConfig)
//!   into the exact argv, environment and stdin for that vendor's CLI.
//! * [`promptware`] compiles a folder (`Program.md` + `Memory/` + `Tools/`) into the firmware prompt
//!   that gives an agent self-learning memory.
//! * [`runs`] supervises the spawned process and records what happened.

pub mod config;
pub mod error;
pub mod home;
pub mod promptware;
pub mod providers;
pub mod runs;

pub use error::{Error, Result};

/// The name of the shipped binary.
///
/// The firmware prompt tells an agent how to read and write its own memory, and the only way it can
/// do that is by shelling out to this CLI by name. Tendril hard-coded its own binary name into the
/// template text, which made a rename a find-and-replace across every prompt; here the name has one
/// definition and the template interpolates it.
pub const CLI_NAME: &str = "open-agents";

/// Environment variable holding the root of all local state.
pub const HOME_ENV: &str = "OPEN_AGENTS_HOME";
