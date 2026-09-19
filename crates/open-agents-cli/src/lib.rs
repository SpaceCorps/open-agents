//! `open-agents`, installed under two names.
//!
//! The binaries in `src/bin` are both one call to [`main`]; the work lives here so that the two
//! names cannot drift apart.

mod bundled;
mod cli;
mod commands;
mod context;

use anyhow::Result;
use clap::Parser;

use cli::{Cli, Command};
use context::Context;

pub fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    init_tracing(cli.verbose);

    match run(cli) {
        Ok(code) => code,
        Err(error) => {
            // The chain matters: the bottom of it is usually the path or the flag that was wrong.
            eprintln!("error: {error}");
            for cause in error.chain().skip(1) {
                eprintln!("  caused by: {cause}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<std::process::ExitCode> {
    let context = Context::new(&cli)?;
    match cli.command {
        Command::Run(args) => {
            // Only `run` needs an async runtime; building one for `config path` would be silly.
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            runtime.block_on(commands::run::execute(&context, *args))
        }
        Command::Providers(command) => {
            commands::providers::execute(&context, command)?;
            Ok(std::process::ExitCode::SUCCESS)
        }
        Command::Models(command) => {
            commands::models::execute(&context, command)?;
            Ok(std::process::ExitCode::SUCCESS)
        }
        Command::Runs(command) => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(commands::runs::execute(&context, command))
        }
        Command::Promptware(command) => {
            commands::promptware::execute(&context, command)?;
            Ok(std::process::ExitCode::SUCCESS)
        }
        Command::Memory(command) => {
            commands::memory::execute(&context, command)?;
            Ok(std::process::ExitCode::SUCCESS)
        }
        Command::Tool(command) => {
            commands::tool::execute(&context, command)?;
            Ok(std::process::ExitCode::SUCCESS)
        }
        Command::Config(command) => {
            commands::config::execute(&context, command)?;
            Ok(std::process::ExitCode::SUCCESS)
        }
        Command::Doctor => commands::doctor::execute(&context),
        Command::Completions { shell } => {
            commands::completions::execute(shell);
            Ok(std::process::ExitCode::SUCCESS)
        }
    }
}

/// Tracing goes to stderr so that `--json` on stdout stays machine-readable at any verbosity.
fn init_tracing(verbosity: u8) {
    let default = match verbosity {
        0 => "warn",
        1 => "info",
        _ => "debug",
    };
    let filter = tracing_subscriber::EnvFilter::try_from_env("OPEN_AGENTS_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init();
}
