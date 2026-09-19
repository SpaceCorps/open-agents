//! The command tree.
//!
//! Every subcommand takes `--json`, because the point of this CLI is that another program can
//! drive it. Human output is a convenience layered on top of the same data, never the only shape.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "open-agents",
    bin_name = "open-agents",
    version,
    about = "Run CLI coding agents as self-learning prompt programs",
    long_about = "open-agents drives locally installed agent CLIs (claude, codex, gemini, \
opencode, copilot, agy, an OpenAI-compatible proxy) from one interface, and wraps a prompt in a \
'promptware' — a program folder whose agent reads its own memory at the start of a run and writes \
back what it learned at the end.",
    propagate_version = true
)]
pub struct Cli {
    /// Override `$OPEN_AGENTS_HOME` (default `~/.open-agents`).
    #[arg(long, global = true, value_name = "DIR", env = "OPEN_AGENTS_HOME")]
    pub home: Option<PathBuf>,

    /// Emit JSON instead of human-readable text.
    #[arg(long, global = true)]
    pub json: bool,

    /// Print more about what is happening. Repeat for debug tracing.
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run one agent to completion.
    // Boxed because `run` has an order of magnitude more options than any other subcommand, and
    // inline it would make every `Command` the size of a `RunArgs`.
    Run(Box<RunArgs>),

    /// Inspect the agent providers this machine can drive.
    #[command(subcommand)]
    Providers(ProvidersCommand),

    /// List the models a provider advertises.
    #[command(subcommand)]
    Models(ModelsCommand),

    /// Inspect and manage past runs.
    #[command(subcommand, alias = "job")]
    Runs(RunsCommand),

    /// Create and inspect promptwares.
    #[command(subcommand, alias = "pw")]
    Promptware(PromptwareCommand),

    /// Read and write a promptware's self-learning memory.
    ///
    /// These are the commands the firmware tells the agent to call; `memory write` takes its body
    /// on stdin so an agent can heredoc a reflection into it.
    #[command(subcommand)]
    Memory(MemoryCommand),

    /// Manage the scripts a promptware's program can call.
    #[command(subcommand)]
    Tool(ToolCommand),

    /// Read and write defaults in `config.yaml`.
    #[command(subcommand)]
    Config(ConfigCommand),

    /// Check that the home directory, the database and the provider binaries are usable.
    Doctor,

    /// Print a shell completion script.
    Completions {
        #[arg(value_enum)]
        shell: CompletionShell,
    },
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// What the agent should do. Omit to read the prompt from stdin.
    #[arg(value_name = "PROMPT")]
    pub prompt: Option<String>,

    /// Agent provider: claude, codex, gemini, opencode, copilot, antigravity, proxy.
    #[arg(short, long, value_name = "ID")]
    pub provider: Option<String>,

    /// Model id, as the provider names it. `default` lets the provider choose.
    #[arg(short, long, value_name = "ID")]
    pub model: Option<String>,

    /// Reasoning effort. Which levels exist depends on the provider; see `providers show`.
    #[arg(short, long, value_name = "LEVEL")]
    pub effort: Option<String>,

    /// Wrap the prompt in this promptware's firmware, giving the run its memory.
    #[arg(short = 'w', long, value_name = "NAME")]
    pub promptware: Option<String>,

    /// Use a promptware directory directly, instead of one under the home.
    #[arg(long, value_name = "DIR", conflicts_with = "promptware")]
    pub promptware_path: Option<PathBuf>,

    /// Working directory for the agent. Defaults to the current directory.
    #[arg(short = 'C', long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,

    /// Give up after this many seconds.
    #[arg(short, long, value_name = "SECONDS")]
    pub timeout: Option<u64>,

    /// How much the agent may do unattended.
    #[arg(long, value_enum, default_value_t = PermissionMode::FullAuto)]
    pub permission_mode: PermissionMode,

    /// Additional directory the agent may write to. Repeatable.
    #[arg(long = "add-dir", value_name = "DIR")]
    pub writable_directories: Vec<String>,

    /// Restrict the agent to these tools. Repeatable. Empty means the provider's default.
    #[arg(long = "allow-tool", value_name = "TOOL")]
    pub allowed_tools: Vec<String>,

    /// Forbid these tools. Repeatable.
    #[arg(long = "deny-tool", value_name = "TOOL")]
    pub denied_tools: Vec<String>,

    /// Extra `KEY=VALUE` for the agent's environment. Repeatable.
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub environment: Vec<String>,

    /// Pass an argument straight through to the underlying CLI. Repeatable.
    #[arg(long = "arg", value_name = "ARG", allow_hyphen_values = true)]
    pub extra_arguments: Vec<String>,

    /// Prepend a system prompt. Providers with no system-prompt flag get it folded into the prompt.
    #[arg(long, value_name = "TEXT")]
    pub system_prompt: Option<String>,

    /// Base URL for the `proxy` provider.
    #[arg(long, value_name = "URL")]
    pub base_url: Option<String>,

    /// Run the agent sandboxed. `--no-sandbox` disables it; omitting both takes the provider's own
    /// default, which differs between providers and is therefore never guessed.
    #[arg(long, overrides_with = "no_sandbox")]
    pub sandbox: bool,
    #[arg(long = "no-sandbox", overrides_with = "sandbox")]
    pub no_sandbox: bool,

    /// Deny the agent network tools.
    #[arg(long)]
    pub no_network: bool,

    /// Print the command that would run, and the compiled prompt, without running anything.
    #[arg(long)]
    pub dry_run: bool,

    /// Return when the agent is launched instead of when it finishes; prints the run id.
    #[arg(long)]
    pub detach: bool,

    /// Do not echo the agent's output; the run is still recorded and logged.
    #[arg(short, long)]
    pub quiet: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PermissionMode {
    /// Act without asking. What an unattended run needs.
    #[value(name = "full-auto")]
    FullAuto,
    /// Edit files without asking, but ask for anything else.
    #[value(name = "accept-edits")]
    AcceptEdits,
    /// Plan only; make no changes.
    #[value(name = "plan")]
    Plan,
    /// Ask before acting. Only useful when a human is watching.
    #[value(name = "ask")]
    Ask,
}

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionMode::FullAuto => "full-auto",
            PermissionMode::AcceptEdits => "accept-edits",
            PermissionMode::Plan => "plan",
            PermissionMode::Ask => "ask",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ProvidersCommand {
    /// Every provider, whether its binary is on PATH, and where.
    List,
    /// One provider's models, efforts and the argv it would run.
    Show {
        #[arg(value_name = "ID")]
        provider: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    /// Models advertised by one provider, or by all of them.
    List {
        #[arg(short, long, value_name = "ID")]
        provider: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum RunsCommand {
    /// Past runs, most recent first.
    List {
        #[arg(short, long, value_name = "STATUS")]
        status: Option<String>,
        #[arg(short, long, default_value_t = 20)]
        limit: usize,
    },
    /// Everything recorded about one run.
    Show {
        #[arg(value_name = "ID")]
        id: String,
    },
    /// The agent's streamed output for one run.
    Logs {
        #[arg(value_name = "ID")]
        id: String,
        /// Keep printing as the run writes more.
        #[arg(short, long)]
        follow: bool,
    },
    /// Terminate a running run and everything it spawned.
    Cancel {
        #[arg(value_name = "ID")]
        id: String,
    },
    /// Delete finished runs and their logs.
    Purge {
        /// Only runs older than this many days.
        #[arg(long, value_name = "DAYS", default_value_t = 30)]
        older_than_days: i64,
    },
}

#[derive(Debug, Subcommand)]
pub enum PromptwareCommand {
    /// Every promptware in the home directory.
    List,
    /// A promptware's compiled firmware, exactly as the agent would receive it.
    Show {
        #[arg(value_name = "NAME")]
        name: String,
    },
    /// Create a promptware directory with a starter program.
    New {
        #[arg(value_name = "NAME")]
        name: String,
        /// Use this file as Program.md instead of the starter.
        #[arg(long, value_name = "FILE")]
        from: Option<PathBuf>,
    },
    /// Open the promptware's Program.md in `$EDITOR`.
    Edit {
        #[arg(value_name = "NAME")]
        name: String,
    },
    /// Delete a promptware, its memory and its tools.
    Remove {
        #[arg(value_name = "NAME")]
        name: String,
        /// Required; deleting a promptware destroys everything it has learned.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum MemoryCommand {
    /// Memory filenames for a promptware.
    List {
        #[arg(value_name = "PROMPTWARE")]
        promptware: String,
    },
    /// Print memory files. With no filenames, prints all of them.
    Read {
        #[arg(value_name = "PROMPTWARE")]
        promptware: String,
        #[arg(value_name = "FILE")]
        files: Vec<String>,
    },
    /// Write one memory file, reading its body from stdin.
    Write {
        #[arg(value_name = "PROMPTWARE")]
        promptware: String,
        #[arg(value_name = "FILE")]
        file: String,
        /// Use this text instead of reading stdin.
        #[arg(long, value_name = "TEXT")]
        content: Option<String>,
    },
    /// Delete one memory file.
    Delete {
        #[arg(value_name = "PROMPTWARE")]
        promptware: String,
        #[arg(value_name = "FILE")]
        file: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum ToolCommand {
    /// Scripts available to a promptware.
    List {
        #[arg(value_name = "PROMPTWARE")]
        promptware: String,
    },
    /// Write an executable script into a promptware's Tools directory, body from stdin.
    Write {
        #[arg(value_name = "PROMPTWARE")]
        promptware: String,
        #[arg(value_name = "NAME")]
        name: String,
        #[arg(long, value_name = "TEXT")]
        content: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print one key, or every key.
    Get {
        #[arg(value_name = "KEY")]
        key: Option<String>,
    },
    /// Set one key. An empty value clears it.
    Set {
        #[arg(value_name = "KEY")]
        key: String,
        #[arg(value_name = "VALUE")]
        value: String,
    },
    /// Print the path of the config file.
    Path,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    PowerShell,
    Elvish,
}
