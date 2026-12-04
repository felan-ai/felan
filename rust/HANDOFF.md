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

Kept current by the coordinating session. Last written on 2026-12-04 at 12:50, after the restart. If this section is stale, `git log`, `git status` and the session task list say what happened since.

Done and committed on `feat/rust-port` since the restart:
- PF1 merged (`e2106ce0`). K11, the `acp-strict` policy (`e04b257f`). K10, the Google, Vertex, Bedrock and Mistral adapters in the daemon (`b2dcff0f`, with ADR-035). The Rust daemon matches 160 session recordings on eight hosts (34, 51, 2, 15, 4, 36, 11, 7).
- The TUI crates: `felan-tui-forms`, `-panels`, `-dialogs`, `-agents`, and `felan-tui` with `run_tui` in `felan-cli`, two rounds (`f335dd3b`, `30512acb`). With the Rust client on the TypeScript daemon 26 of the 31 default tmux scenarios matched in single runs.
- P6 `felan-models-bedrock`, P7 `felan-models-mistral` with `SURVEY.md`.
- L0 `tools/linux-check`, W0 `tools/windows-check` with `WORKLIST.md`, E1 `rust/packaging`.

Running when this was written, none of it verified or committed:
- V2 third round: the remaining default scenarios, the Rust daemon pair, then the k4 and packaged catalogs. Its instructions were given in the start message and build on `handoff/prompts/V2-round2.md`. It owns the six application crates and the TUI start in `felan-cli`, and it is the only user of the tmux comparison while it runs.
- A1 (`A1.md`): ACP login. Changes `felan-acp`, the daemon's setup jobs and `tools/acp-compare`.
- P8 (`P8.md`, `crates/felan-models-pi-messages`) and P9 (`P9.md`, `crates/felan-models-classifiers`).
- PF2 ended with five optimizations uncommitted in the second worktree (`felan-rust-perf`, branch `perf/rust-daemon` at `f7edce6d`). Its after-benchmark was still running. Not gated, not committed, not merged.
After a restart treat their files as unfinished: read the task result if there is one, run the unit's gate, and restart the unit with its prompt if the gate fails.

Next, in this order:
1. Gate PF2 in the second worktree: format, workspace lint, workspace tests (three daemon tests need node_modules and fail there), then commit it on `perf/rust-daemon`, merge `feat/rust-port` into that branch, build a release daemon and run the session comparison on eight hosts from the main worktree. Read `tools/perf-compare/results/pf2-before` and `pf2-after`. Merge into `feat/rust-port` when A1 has been committed, because both change `felan-daemon`, and then run the tests of the changed crates in the main worktree.
2. When the tmux comparison is free (between two rounds of V2): the three catalogs with the TypeScript clients and the current release daemon. That closes K10 and PF2. Commands below.
3. V2 goes on in rounds until the three catalogs pass with the Rust client on both daemons. Each round starts from the scenario table the last one wrote into the result or notes of T-415CE9. V3 then wires ACP into `felan-cli` and closes the four `tui-*` command-line cases.
4. After P8 and P9: K12 wires them into the daemon. After A1 and PF2: L1 (Linux follow-up), PF3, then W1 from the work list.
5. T-F02964 collects fixes that application units need in committed TUI crates.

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
