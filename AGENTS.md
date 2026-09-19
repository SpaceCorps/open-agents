# Working on open-agents

Conventions and invariants that are not obvious from the code, for whoever (or whatever) edits it
next.

## Build and check

```bash
cargo test                                   # 56 tests, all fast, no network
cargo clippy --all-targets -- -D warnings
cargo fmt --all
```

CI runs exactly these three. There is no integration suite that needs a real agent installed: the
supervisor tests drive shell-script stubs, which is deliberate — a test that needs `claude` on the
PATH is a test that does not run.

## Layout

```
crates/open-agents-core/     library: providers, promptware, runs
  providers/                 argv/env/stdin per vendor CLI  (pure, synchronous)
  promptware/                Program.md + Memory/ -> firmware prompt
  runs/                      spawn, stream, supervise, record
crates/open-agents-cli/      the binary; one module per subcommand
agents/Reflect/              the promptware compiled into the binary
```

`open-agents-cli` is a library plus two thin `src/bin` shims, so `open-agents` and `oa` cannot
drift apart.

## Invariants

**The firmware template is the product.** `promptware/compiler.rs` holds `FIRMWARE_TEMPLATE`. The
self-learning loop has no implementation beyond that prose: nothing validates, ranks, summarises or
expires a memory. Delete the Reflection section and memory silently stops being written, with no
test failing and no error anywhere. Edit it deliberately, and keep
`the_memory_loop_instructions_name_this_cli_and_this_promptware` passing.

**`promptware show` must equal what `run` sends.** Both call `commands::promptware::render`. If they
diverge, `show` becomes a lie and a bad run becomes very hard to debug.

**Spec building is pure.** `build_spec` does no I/O beyond writing temp files it reports in
`spec.temp_files`, which is what lets `--dry-run` print a real command and then clean up. Keep
async out of it.

**A run is finished exactly once.** `RunStore::finish` is guarded by `WHERE status = 'running'` and
returns whether it won. The canceller claims the row *before* killing, because the supervising
process notices its agent die within the SIGTERM grace and would otherwise record its own verdict
first.

**The pid is written from `on_spawn`, not after.** A detached run outlives the process that launched
it, and `runs cancel` has nothing but the recorded pid. The callback opens its own `RunStore`
connection — a rusqlite `Connection` is not `Sync`, and WAL mode is what makes the second connection
safe. Writing the pid after `run_agent` returns would record it exactly too late.

**Two kill graces, for two different situations.** `KILL_GRACE` (3s) is for *asking* a live agent to
stop. `ORPHAN_GRACE` (200ms) is for what is left after a clean exit — an orphaned grandchild with
nobody waiting on its shutdown, where waiting the full grace would add three seconds of dead time to
every successful run.

**Terminal result, not process exit.** Several of these CLIs idle for tens of seconds after their
final answer, flushing telemetry. `runs/events.rs` recognises the result event across every
spelling the providers use; the supervisor then allows a 20s post-result grace before killing.

**Memory filenames are attacker-controlled.** The agent picks them mid-run, unattended.
`sanitize_memory_filename` is the only thing between that and a write primitive outside the
promptware. Do not add a call site that skips it.

**Bundled promptwares never overwrite.** `bundled.rs` materialises `agents/` into the user's home on
first write, and once a file exists it belongs to the user. An upgrade that reset an edited
`Program.md` would throw away the thing they came here to write.

**stdout is for data, stderr is for people.** `--json` output goes to stdout alone; tracing, notes
and progress go to stderr at every verbosity, so a piped `--json` stays parseable.

## Adding a provider

1. A variant in `Provider`, plus `id`/`label`/`install_hint`/`efforts` in `providers/mod.rs`.
2. An arm in `providers/spec.rs` building its argv. Check whether it takes the prompt on stdin or as
   an argument, and whether it has a system-prompt flag — if not, fold it into the prompt.
3. Its result-event spelling in `runs/events.rs`, if it is a new one.
4. Its models in `providers/catalog.rs`. This is advertising, not validation: any model string the
   provider accepts must still work.

## Style

Comments explain *why*, and only where the reason is not evident from the code — a surprising
ordering, a workaround, a rule that will be broken by accident. No comment restates what the line
does. Doc comments on public items say what the caller needs, including the failure modes.

Tests are named as sentences describing the guarantee
(`a_clean_exit_does_not_wait_out_the_kill_grace`), not after the function under test.
