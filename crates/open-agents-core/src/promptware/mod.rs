//! Promptware: a prompt program with self-learning memory.
//!
//! A promptware is a directory, nothing more:
//!
//! ```text
//! <name>/
//!   Program.md   what the agent should do
//!   Memory/      what the agent learned last time, written by the agent itself
//!   Tools/       scripts the program tells the agent to run
//! ```
//!
//! [`compile_firmware`] wraps `Program.md` in an immutable framing prompt that lists the current
//! memory files and instructs the agent to end every run by writing back what it learned. The loop
//! closes through this CLI: the firmware tells the agent to call `open-agents memory write ...`,
//! and the next run's firmware lists whatever it wrote. No code ranks, summarises or expires
//! memory — curation is the agent's job, and the reflection prose is what asks for it.

mod compiler;
mod memory;
mod store;

pub use compiler::{compile_firmware, prompt_archive_path, FirmwareInput, FIRMWARE_TEMPLATE};
pub use memory::{
    delete_memory, list_memory, read_memory, sanitize_memory_filename, write_memory, write_tool,
};
pub use store::{list, scaffold, Promptware, PROGRAM_FILE};
