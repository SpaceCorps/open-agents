# open-agents: one CLI for Claude Code, Codex, Gemini and other coding agents

[![CI](https://github.com/SpaceCorps/open-agents/actions/workflows/ci.yml/badge.svg)](https://github.com/SpaceCorps/open-agents/actions/workflows/ci.yml)
[![License: FSL-1.1-ALv2](https://img.shields.io/badge/license-FSL--1.1--ALv2-blue)](LICENSE)

**open-agents drives any locally installed coding-agent CLI from one interface, and gives it memory
that survives the run.** Switch between Claude Code, Codex, Gemini, OpenCode, Copilot and others without
relearning flags, and turn a task you repeat into an agent that remembers what it learned.

[What it is](#what-it-is) · [Usage](#usage) · [Providers](#providers) · [Configuration](#configuration) · [Writing a promptware](#writing-a-promptware)

```bash
cargo install --git https://github.com/SpaceCorps/open-agents open-agents-cli
oa doctor
oa run --promptware=Reflect "find the slowest test in this repo and say why it is slow"
```

`oa` and `open-agents` are the same binary under two names.

## What it is

Two ideas, and everything else is plumbing.

**One interface over seven CLIs.** `claude`, `codex`, `gemini`, `opencode`, `copilot`, `agy` and any
OpenAI-compatible proxy all take a prompt and stream back JSON, and all of them spell it
differently. open-agents knows each one's argv, its environment, its stdin convention, its
reasoning-effort levels and how it signals that it is done. You pick a provider and a model; the
flags stay the same.

**Promptware.** A promptware is a folder — a `Program.md`, a `Memory/` directory and a `Tools/`
directory. When you run one, open-agents compiles it into a single immutable prompt ("firmware")
that lists the agent's current memory, tells it how to read those files, and ends with a Reflection
step instructing it to write back what it learned. Next run, that memory is in the prompt. The agent
gets better at your particular task over repeated runs, without you retraining anything.

```
~/.open-agents/
  agents/Reflect/Program.md      what this agent is for
  agents/Reflect/Memory/*.md     what it learned, written by the agent mid-run
  agents/Reflect/Tools/*         scripts its program may call
  runs/00007.prompt.md           the exact firmware that was sent
  runs/00007.jsonl               the raw event stream
  runs.sqlite3                   the run index
  config.yaml                    provider defaults
```

The learning loop is prompt-driven, not code-driven. Nothing in this repo parses a reflection,
scores a memory or expires one — the agent writes them by shelling back into `open-agents memory
write`, because the firmware told it to. That is the whole mechanism, and it means you can change
how your agents learn by editing prose.

## Usage

```bash
# What is installed on this machine
oa doctor
oa providers list
oa models list --provider=codex

# A one-off run, no memory
oa run --provider=codex --effort=high "explain this crate's error handling"
echo "review the diff on stdin" | oa run --provider=claude

# A promptware run, with memory
oa promptware new Researcher
oa promptware edit Researcher
oa run --promptware=Researcher "what changed in the API between v2 and v3?"

# See exactly what would be sent, without sending it
oa run --promptware=Researcher --dry-run "..."
oa promptware show Researcher

# Long jobs
oa run --promptware=Researcher --detach "audit every endpoint"
oa runs list
oa runs logs 00007 --follow
oa runs cancel 00007

# The memory, by hand
oa memory list Researcher
oa memory read Researcher lockfile-gotcha.md
oa memory write Researcher lockfile-gotcha.md <<'EOF'
pnpm install --frozen-lockfile fails here unless NODE_ENV is unset first.
EOF
oa memory delete Researcher stale-note.md
```

Every command takes `--json`, so anything you can do interactively you can script. Shell completion:
`oa completions zsh > ~/.zfunc/_oa`.

## Providers

| id | binary | notes |
|---|---|---|
| `claude` | `claude` | [Claude Code](https://claude.com/claude-code) |
| `codex` | `codex` | [Codex](https://github.com/openai/codex) |
| `gemini` | `gemini` | [Gemini CLI](https://github.com/google-gemini/gemini-cli) — no effort levels |
| `opencode` | `opencode` | [opencode.ai](https://opencode.ai) |
| `copilot` | `gh` | [Copilot CLI](https://github.com/github/copilot-cli) |
| `antigravity` | `agy` | [Antigravity](https://antigravity.google) |
| `proxy` | `opencode` | any OpenAI-compatible endpoint, via `--base-url` |

open-agents never installs or authenticates these; it drives the binary you already have, with the
credentials it already has. `oa doctor` reports which ones are on your PATH and links the rest.

Effort levels differ per provider (`oa providers show claude`), and models are whatever the provider
accepts — `oa models list` prints what one advertises, not a whitelist.

## Configuration

`~/.open-agents/config.yaml`, with per-promptware overrides:

```yaml
provider: claude
model: claude-opus-5
effort: high
timeoutSeconds: 1800
promptwares:
  Researcher:
    provider: codex
    effort: xhigh
```

Precedence is global < per-promptware < command line. `oa config set provider codex`,
`oa config get`, `oa config path`.

## Writing a promptware

`Program.md` is an ordinary markdown document written in the imperative — no templating language,
no schema. The one thing worth knowing is that the firmware wrapped around it already contains the
Reflection instructions, so your program should say *what to do*, and let the wrapper handle *what
to remember*. The bundled `Reflect` promptware is a working example; copy it:

```bash
oa promptware new MyAgent --from ~/.open-agents/agents/Reflect/Program.md
```

Memory files are one fact each, named for the fact, cross-referenced with `[[other-file]]`. They are
plain markdown in a plain directory: commit them, diff them, edit them by hand, delete the ones that
have gone stale.

## Development

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all --check
```

`open-agents-core` is the library — providers, the firmware compiler, the run supervisor and store —
and is usable on its own. `open-agents-cli` is the binary. See [AGENTS.md](AGENTS.md) for the
invariants that are easy to break.

## Related projects

- [open-browser](https://github.com/SpaceCorps/open-browser): a persistent Chrome session for AI agents, one shell command per action
- [open-apply](https://github.com/SpaceCorps/open-apply): run a job search with an AI agent
- [Claude Sessions CLI](https://github.com/SpaceCorps/Claude-Sessions-Cli): recover Claude desktop Code sessions after switching accounts
- [rux](https://github.com/SpaceCorps/rux): one tool for Rust toolchains, builds and disk use

Built by [SpaceCorps](https://spacecorps.tech). More projects: [github.com/SpaceCorps](https://github.com/SpaceCorps).

## Licence

[FSL-1.1-ALv2](LICENSE). Functional Source License: source-available, free for any use that is not
a competing product, converting to Apache 2.0 two years after each release.
