use std::path::PathBuf;

/// Errors surfaced to the CLI. Anything that is genuinely just "the filesystem said no" stays an
/// `Io` and carries the path, because a bare `No such file or directory` is useless in a tool whose
/// whole job is juggling directories.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("unknown agent provider '{0}'")]
    UnknownProvider(String),

    #[error("agent '{name}' is not installed: no `{command}` on PATH ({hint})")]
    AgentNotInstalled {
        name: String,
        command: String,
        hint: String,
    },

    #[error("promptware '{name}' not found under {root}")]
    PromptwareNotFound { name: String, root: PathBuf },

    #[error("promptware '{name}' has no Program.md (looked in {path})")]
    MissingProgram { name: String, path: PathBuf },

    #[error("'{0}' is not a usable memory filename: {1}")]
    InvalidMemoryName(String, &'static str),

    #[error("failed to spawn agent '{command}': {source}")]
    Spawn {
        command: String,
        #[source]
        source: std::io::Error,
    },

    #[error("{0}")]
    Config(String),

    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Attach a path and an action to an io error. Used everywhere in place of `?` on raw `std::fs`.
pub(crate) fn io<T>(
    result: std::result::Result<T, std::io::Error>,
    context: impl FnOnce() -> String,
) -> Result<T> {
    result.map_err(|source| Error::Io {
        context: context(),
        source,
    })
}
