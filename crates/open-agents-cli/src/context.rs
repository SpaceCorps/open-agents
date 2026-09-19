//! What every command needs: the resolved home, the config, and how to print.

use std::io::Write;

use anyhow::Result;
use open_agents_core::config::Config;
use open_agents_core::home::Home;

use crate::cli::Cli;

pub struct Context {
    pub home: Home,
    pub config: Config,
    pub json: bool,
}

impl Context {
    /// Resolve the home directory and read the config, creating neither until something writes.
    pub fn new(cli: &Cli) -> Result<Self> {
        let home = Home::resolve(cli.home.as_deref())?;
        let config = Config::load(&home.config_path())?;
        Ok(Self {
            home,
            config,
            json: cli.json,
        })
    }

    /// Create the home directory. Called by the commands that are about to write into it, so that
    /// a read-only command on a fresh machine does not leave a directory behind.
    ///
    /// Creating it also materialises the bundled promptwares, so the first thing a new user runs
    /// leaves them with something to look at rather than an empty `agents/`.
    pub fn ensure_home(&self) -> Result<()> {
        self.home.ensure()?;
        for name in crate::bundled::install(&self.home)? {
            self.note(format!(
                "installed the bundled promptware {name} in {}",
                self.home.agent_dir(&name).display()
            ));
        }
        Ok(())
    }

    /// Print `value` as JSON when `--json` is on, otherwise run `human`.
    pub fn emit<T, F>(&self, value: &T, human: F) -> Result<()>
    where
        T: serde::Serialize,
        F: FnOnce() -> String,
    {
        let mut out = std::io::stdout().lock();
        if self.json {
            serde_json::to_writer_pretty(&mut out, value)?;
            out.write_all(b"\n")?;
        } else {
            let text = human();
            if !text.is_empty() {
                out.write_all(text.as_bytes())?;
                if !text.ends_with('\n') {
                    out.write_all(b"\n")?;
                }
            }
        }
        out.flush()?;
        Ok(())
    }

    /// A status line for a human; suppressed entirely under `--json` so stdout stays parseable.
    pub fn note(&self, message: impl AsRef<str>) {
        if !self.json {
            eprintln!("{}", message.as_ref());
        }
    }
}

/// Read stdin to a string. Used by `memory write` and `tool write`, which is how the firmware's
/// heredoc reaches disk.
pub fn read_stdin() -> Result<String> {
    use std::io::Read;
    let mut buffer = String::new();
    std::io::stdin().read_to_string(&mut buffer)?;
    Ok(buffer)
}

/// Whether stdin is a pipe rather than a terminal. `run` reads its prompt from stdin when no
/// prompt argument was given, but only if something is actually piped in — otherwise it would hang
/// waiting for a person who is expecting an error message.
pub fn stdin_is_piped() -> bool {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        extern "C" {
            fn isatty(fd: i32) -> i32;
        }
        unsafe { isatty(std::io::stdin().as_raw_fd()) == 0 }
    }
    #[cfg(not(unix))]
    {
        true
    }
}
