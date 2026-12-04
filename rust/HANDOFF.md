# Handoff

Written on 2026-12-04 for a session that continues the port after a restart. It points to files and repeats little from them. Load the `ultracode` skill before continuing. `MAP.md` has every unit and its state under "Units of the last stage". `DECISIONS.md` has the reasons, `INCOMPATIBILITIES.md` every accepted difference.

## What the user said last

- 2026-12-04: continue with the remaining work and run it in parallel (ADR-031).
- Do not touch felan-platform yet. The cloud units D0, D1 and M6 are on hold. Nothing was read or written there.
- The user wants performance comparisons and maximum performance, accepts less than full compatibility where it pays, and left the choices to the coordinating session ("use your best judgement"). ADR-034 has the plan: PF1, PF2, PF3.
- Pause after the running subagents finish. The user wants to restart. Start nothing new until the user says so.
- Subagents run on `openai-codex/gpt-6.2-sol`.

## Where the port stands

- The Rust daemon replaces the TypeScript daemon under the TypeScript clients. Gates M1 to M4 are closed.
- The last stage has 37 units. `MAP.md` marks each as done, open or on hold.
- Two worktrees exist. `/Users/milkoslavov/workspace/felan-ai/felan-rust` on `feat/rust-port` is the main one. `/Users/milkoslavov/workspace/felan-ai/felan-rust-perf` on `perf/rust-daemon` holds the performance units (ADR-034). The coordinating session verifies a performance unit there, commits it there and merges the branch into `feat/rust-port`. Nothing is pushed.
- The section "State at the pause" at the end of this file says what was committed and what was left uncommitted.

## How the session runs subagents

- The session admits four running subagents and two queued ones. A call that starts a seventh blocks until a place is free, so start at most as many as there are free places.
- Each unit prompt is the preamble in `handoff/prompts/_common.md` followed by the unit's own text. `handoff/prompts/` keeps the full prompts of the units that were running or not started at the pause: C3, V1 and U7 (running), L0, P6, P7 and W0 (not started). The prompt of PF1 is described by ADR-034.
- A subagent does not commit. The coordinating session runs format, lint and tests for the crate itself, reads the listed differences, commits, and marks the unit in `MAP.md`.

## What to start next, in this order

1. Whatever the pause left unfinished (see the last section).
2. L0, the Linux check. Then W0, the Windows type check, which reuses its container setup. E1 (packaging) needs L0.
3. V1b (ask-user form) and V1c (panels) as soon as V1 is committed. Their prompts are not written yet. `MAP.md` lists their files. Then V2, the TUI application, which also needs U7. Split V2 if it is too large: it covers about 4,600 lines of `apps/felan/src/tui` plus `subagents/agent-navigator.ts`.
4. V3 wires the TUI and ACP into `felan-cli` (`run_tui` and `run_acp` are stubs there) and closes the tmux catalogs with the Rust client: `node rust/tools/tui-compare/run.mjs --clients ts,rust` with `FELAN_TUI_RUST_CLIENT`.
5. After PF1 is merged: P6 (Bedrock) and P7 (Mistral), then K10, which wires the Google, Bedrock and Mistral adapters into `crates/felan-daemon/src/provider/local/models.rs`. Then PF2 and PF3 in the second worktree.
6. A rerun of `node rust/tools/perf-compare/run.mjs --rust <release daemon>` on a quiet machine. The archived first run was taken while other builds ran.
7. F1, the opt-in to the Rust daemon on the real store, is last and needs the user's confirmation before any use against `~/.felan`.

## Check the state

A machine restart empties `/tmp`, so every build directory is rebuilt on first use. Run from `rust/`, one command at a time. `AGENTS.md` explains the cargo command forms.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/parent CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt --all --check
cargo-clippy clippy --workspace --all-targets -- -D warnings
/opt/homebrew/bin/cargo test --workspace
/opt/homebrew/bin/cargo build --release -p felan-daemon-bin -p felan-cli
```

Then from the worktree root, with `R=/tmp/felan-rust-target/parent/release`:

```sh
node rust/tools/session-compare/run.mjs compare --daemon-cmd $R/felan-daemon    # also with FELAN_COMPARE_HOST=k4, k4-title, k7, k7b, k8, packaged, k9: 147 scenarios
node rust/tools/cli-compare/run.mjs compare --client-cmd $R/felan --daemon ts
node rust/tools/cli-compare/run.mjs compare --client-cmd $R/felan --daemon-cmd $R/felan-daemon
node rust/tools/acp-compare/run.mjs compare --client ts
FELAN_TUI_RUST_DAEMON=$R/felan-daemon node rust/tools/tui-compare/run.mjs --pair ts,rust
```

Each comparison tool uses one fixed `/tmp` directory. Never run two runs of the same tool at once. The TypeScript workspace must be built (`dist` directories and `node_modules` exist in the main worktree). Do not rebuild it while a task runs.

## Known traps

- `RULES.md` holds the port rules. Read `AGENTS.md` before starting a daemon or a client. The production daemon on this machine must never be touched.
- Subagents run out of turns in about a third of the tasks. Tell each task when to stop adding work and to reserve its last turns for the report. A unit that ends "blocked" on its own gate is often complete enough to verify and commit.
- A subagent's numbers are not evidence. Rerun the checks. Under load one comparison case can fail once and pass on the rerun: repeat at a gate.
- A subagent added the `openssl` crate for one signature, which would have made the shipped binary link Homebrew's OpenSSL. `AGENTS.md` now forbids that. Check `otool -L` on the release binaries after adding dependencies.
- The command-line comparison must not compare the bytes a TUI writes. Their count depends on render timing.
- Felan's TUI runs in the alternate screen (`apps/felan/src/tui/run.ts`), so U7 is on the critical path, not an extra.
- `apps/felan/src/tui` is 10,499 lines with its renderer subdirectories.

## State at the pause

To be completed when the running subagents have finished.
