# Handoff

Written on 2026-12-04 for a session that continues the port after a restart. It points to files and repeats little from them. Load the `ultracode` skill before continuing. `MAP.md` has every unit and its state under "Units of the last stage". `DECISIONS.md` has the reasons, `INCOMPATIBILITIES.md` every accepted difference.

## What the user said last

- 2026-12-04: continue with the remaining work and run it in parallel (ADR-031).
- Do not touch felan-platform yet. The cloud units D0, D1 and M6 are on hold. Nothing was read or written there.
- The user wants performance comparisons and maximum performance, accepts less than full compatibility where it pays, and left the choices to the coordinating session ("use your best judgement"). ADR-034 has the plan: PF1, PF2, PF3.
- 2026-12-04, after the restart: "please resume the work". The pause is over.
- Subagents run on `openai-codex/gpt-6.2-sol`.

## Where the port stands

- The Rust daemon replaces the TypeScript daemon under the TypeScript clients. Gates M1 to M4 are closed.
- The last stage has 37 units. `MAP.md` marks each as done, open or on hold.
- Two worktrees exist. `/Users/milkoslavov/workspace/felan-ai/felan-rust` on `feat/rust-port` is the main one. `/Users/milkoslavov/workspace/felan-ai/felan-rust-perf` on `perf/rust-daemon` holds the performance units (ADR-034). The coordinating session verifies a performance unit there, commits it there and merges the branch into `feat/rust-port`. Nothing is pushed.
- The section "State" at the end of this file says what is committed, what is running and what comes next.

## How the session runs subagents

- The session admits four running subagents and two queued ones. A call that starts a seventh blocks until a place is free, so start at most as many as there are free places.
- Each unit prompt is the preamble in `handoff/prompts/_common.md` followed by the unit's own text. `handoff/prompts/` keeps the full prompt of every unit that is running or not started. The prompt of PF1 is described by ADR-034.
- A subagent does not commit. The coordinating session runs format, lint and tests for the crate itself, reads the listed differences, commits, and marks the unit in `MAP.md`.

## What to start next, in this order

1. Whatever was running when the session stopped (see the last section).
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

## State

Kept current by the coordinating session. Last written on 2026-12-04 at 13:55, after the restart. If this section is stale, `git log`, `git status` and the session task list say what happened since.

Done and committed on `feat/rust-port` since the restart:
- Daemon: PF1 (`e2106ce0`) and PF2 (`94fe35db`) merged. K11 `acp-strict`. K10 Google, Vertex, Bedrock and Mistral. K12 Radius, the classifier and the built-in image models. L1a the Linux test failures. The Rust daemon matches 165 session recordings on nine hosts (34, 51, 2, 15, 4, 36, 11, 7, and 5 on `k12` with `FELAN_COMPARE_ONLY`, see `session-cases/k12/README.md`). The tmux catalogs with the TypeScript clients passed 31, 51 and 77 on the daemon before K12 and with PF2.
- Clients: the six TUI application crates, `felan-tui` in three rounds, `run_tui` and `run_acp` in `felan-cli`. The `felan` binary serves ACP: 52 of 52 against both daemons (ADR-036 joins poll runs).
- Adapters as crates: Bedrock, Mistral, Radius (`felan-models-pi-messages`), classifiers and OpenRouter images (`felan-models-classifiers`).
- Tools and notes: `tools/linux-check`, `tools/windows-check` with `WORKLIST.md`, `rust/packaging`.

Running when this was written:
- V2 fourth round: the k4 and packaged tmux catalogs with the Rust client. Its instructions were given in the start message and build on `handoff/prompts/V2-round2.md`. It owns the six application crates and the TUI start in `felan-cli`, and it is the only user of the tmux comparison while it runs. It writes its scenario table into the notes of T-415CE9.
- The coordinating session's gate of the PF2 merge on the port branch: lint and tests of the nine changed crates (with the three tests that need node_modules), 165 session recordings, the command-line comparison and the ACP comparison with the `felan` binary. Log `/tmp/ra-out/pf2-merge-gate.log`. If it was cut off, run it again: `/tmp/ra-out/pf2-merge-gate.sh` holds the commands, and the "Check the state" section above has the same ones.

Next, in this order:
1. Read the gate. Close PF2 (T-E90DB0) or fix what it shows.
2. V2 goes on in rounds until the three catalogs pass with the Rust client on both daemons. Then M5: command-line cases, ACP and tmux with the Rust clients, all run by the coordinating session. The third round's claim that all 31 default scenarios match has not been rerun by the coordinating session, and four of them matched only in a targeted rerun.
3. Small core units, one at a time in the main worktree: fixes that K12 asked for in `felan-extension` and `felan-auth` and the gaps of `felan-catalog` in I-005 (no prompt yet), and L1b (session comparison across platforms, no prompt yet).
4. Measure the release profile that packaging proposes (thin LTO, one codegen unit) with `tools/perf-compare` before putting it into `rust/Cargo.toml`. Packaging measured only startup.
5. Held for the user: PF3 (sessions on several threads), W1 (Windows), the cloud units, F1 (the real store), publishing. PF3 is held by the coordinating session's own judgement: it is the riskiest unit, and its gain is for many concurrent sessions, which is the cloud case the user put on hold.
6. T-F02964 collects fixes that application units need in committed TUI crates.

tmux catalogs, exact commands (the k4 one needs the file under `tui/`, the session host file of the same name fails eight scenarios on both sides):

```sh
export FELAN_TUI_RUST_DAEMON=$R/felan-daemon
node rust/tools/tui-compare/run.mjs --pair ts,rust
node rust/tools/tui-compare/run.mjs --host-config rust/session-cases/tui/host.k4.json --pair ts,rust
node rust/tools/tui-compare/run.mjs --host-config apps/felan/src/host.json --pair ts,rust
```

Open, with the reason:
- The four `tui-*` cases of the command-line comparison fail until the TUI is wired into `felan-cli` (V2) and closed (V3).
- D0, D1 and M6 are on hold by the user's instruction. felan-platform holds uncommitted work of the user under `apps/web`. Leave it alone.
- On 2026-12-04 the user asked when to measure whether the port is worth continuing. The coordinating session proposed two points: the daemon alone now, with a real-session measurement, and the whole product when the Rust TUI passes the tmux catalogs, before Windows, the cloud host and cutover. The user has not decided whether units are held until then.
- Under load the TypeScript daemon itself fails `unauthenticated-catalog` and sometimes `prewalk-idle` on the k4 host (two frames around the 25 ms flush in the other order). Rerun on a quiet machine before reading it as a change.
- I-026: Shift+Enter in Apple Terminal needs a native helper and therefore one more approved `unsafe` exception. The user has not decided.
- ADR-017 lists three declared differences of the session comparison that still need the user's approval.
- The permission hook of this session rejects any shell command whose text contains the words for pushing with git, even inside a prompt file. Write such text with the file tools.

Session task ids of the last stage: U1 T-280A12, U2 T-A9ED87, U3 T-D6FFC4, U4 T-541460, U5 T-482212, U6 T-4844B2, U7 T-9B6792, C1 T-9264F4, C2 T-FBFF3B, C3 T-A29B36, T2 T-76E211, T3 T-B69471, T4 T-220058, V1 T-3338F0, V1b T-738053, V1c T-0A80BB, V2a T-4B3CF4, V2b T-328C7B, V2 T-415CE9, V3 T-18DCFE, M5 T-63F730, P5 T-6E9805, P6 T-39597A, P7 T-35941D, K10 T-1AFD1B, K11 T-2EE88A, L0 T-5710D7, W0 T-E76E5A, W1 T-EBEF90, D0 T-1579C9, D1 T-8E8CEE, M6 T-19B266, E1 T-14F90E, F1 T-8CC881, M7 T-27DDED, B1 T-FA35B5, B2 T-52C989, PF1 T-D2335A, PF2 T-E90DB0, PF3 T-248063, fixes T-F02964. `MAP.md` is the record that counts.
