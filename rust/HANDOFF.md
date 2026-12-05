# Handoff

Written on 2026-12-04 for a session that continues the port. It points to files and repeats little from them. Load the `ultracode` skill before continuing. `MAP.md` has every unit and its state under "Units of the last stage". `DECISIONS.md` has the reasons, `INCOMPATIBILITIES.md` every accepted difference.

## What the user said last

- 2026-12-04: continue with the remaining work and run it in parallel (ADR-031).
- Do not touch felan-platform yet. The cloud units D0, D1 and M6 are on hold. Nothing was read or written there. felan-platform holds uncommitted work of the user under `apps/web`.
- The user wants performance comparisons and maximum performance, accepts less than full compatibility where it pays, and left the choices to the coordinating session ("use your best judgement"). ADR-034 has the plan.
- The user asked at which point to measure whether the port is worth continuing. The answer given: the daemon alone, and the whole product once the Rust TUI passes the tmux catalogs. Both measurements now exist (see "State"). The user has not said yet whether to continue.
- Subagents run on `openai-codex/gpt-6.2-sol`, at most four at a time.
- Nothing is published or sent to a remote. The session asks before it does either.

## Where the port stands

- The Rust `felan` binary holds the command line, the headless client, the TUI, ACP and the daemon. It matches the original in every comparison on macOS, on both daemons and when it starts its own daemon. `MAP.md`, "State after M7", has the numbers.
- The last stage has 72 units. 59 are done, K19, X11 and V8 are running or being gated, K20 and L1f follow, and the other eight are on hold or with the user: PF3, W1, D0, D1, M6, F1, L1d and K15.
- Two worktrees exist. `/Users/milkoslavov/workspace/felan-ai/felan-rust` on `feat/rust-port` is the main one. `/Users/milkoslavov/workspace/felan-ai/felan-rust-perf` on `perf/rust-daemon` held the performance units and is merged. It has no `node_modules`.

## How the session runs subagents

- The session admits four running subagents and two queued ones. A call that starts a seventh blocks until a place is free, so start at most as many as there are free places.
- Each unit prompt is the preamble in `handoff/prompts/_common.md` followed by the unit's own text. `handoff/prompts/` keeps the prompt of every unit of the last stage.
- A subagent does not commit. The coordinating session runs format, lint and tests for the crate itself, reads the listed differences, commits, and marks the unit in `MAP.md`.

## Check the state

A machine restart empties `/tmp`, so every build directory is rebuilt on first use. `tools/verify/run.sh` runs every gate on the current commit, one after the other, in about two hours. `tools/verify/README.md` lists its stages and how to run a subset:

```sh
rust/tools/verify/run.sh > /tmp/felan-verify.log 2>&1
STAGES="build session" rust/tools/verify/run.sh
```

Each comparison tool uses one fixed `/tmp` directory. Never run two runs of the same tool at once. The TypeScript workspace must be built (`dist` directories and `node_modules` exist in the main worktree). Do not rebuild it while a task runs. `AGENTS.md` explains the cargo command forms.

## Known traps

- `RULES.md` holds the port rules. Read `AGENTS.md` before starting a daemon or a client. The production daemon on this machine must never be touched.
- Subagents run out of turns in about a third of the tasks. Tell each task when to stop adding work and to reserve its last turns for the report. A unit that ends "blocked" on its own gate is often complete enough to verify and commit.
- A subagent's numbers are not evidence. Rerun the checks. Under load one comparison case can fail once and pass on the rerun: repeat at a gate.
- A subagent added the `openssl` crate for one signature, which would have made the shipped binary link Homebrew's OpenSSL. `AGENTS.md` now forbids that. Check `otool -L` on the release binaries after adding dependencies.
- The command-line comparison must not compare the bytes a TUI writes. Their count depends on render timing.
- A daemon that cannot open its store stays alive in the blocked state and refuses a drain, as the original does (`apps/daemon/src/daemon/lifecycle.ts:270`). A comparison that opens a new control store with SQLite before the daemon has switched it to WAL causes exactly that. Read the header bytes first (`walMode` in `tools/tui-compare/fixture.mjs`), and end a blocked fixture daemon with SIGKILL by its exact pid.
- A test or a tool that completes a login must set `PI_OFFLINE`, or the daemon refreshes the model catalog from the public catalog host.
- The wall time of one paced stream in `tools/perf-compare` depends on how busy the machine is, not on the daemon. `tools/perf-compare/README.md` says how to read it.
- Developer mode is disabled on this machine (`DevToolsSecurity -status`). A tool that attaches to another process (`lldb -p`, and `sample` on a binary with the hardened runtime such as Node) raises a password dialog on the user's screen. Tell every unit that profiles: `sample` on a process it started from a binary built here, nothing else.
- The permission hook of this session rejects any shell command whose text contains the words for pushing with git, even inside a prompt file. Write such text with the file tools.

## State

Kept current by the coordinating session. Last written on 2026-12-05 at 06:40. If this section is stale, `git log`, `git status` and the session task list say what happened since.

Gate M7 is closed on `a2be8234`. The commits after it changed a test harness, tools and documents only, so the binaries built from the head are the ones M7 verified.

After the gate it turned out that the comparisons do not see what a default scripted session does not use. Fixed since: Mermaid diagrams (V4), the llama.cpp provider (P10, K16) and hyperlinks (V5). An audit of every switch of the original (A2) then found a list of settings, preferences and host keys that the Rust build accepts and does not act on. I-005 has the list. The `codemode` tool (K15) waits for the user's choice of a JavaScript engine.

llama.cpp runs in the daemon since `7edfa514` (K16), with six scenarios on a tenth session host, `k16`. Both daemons match 174 recordings.

Committed on 2026-12-05: the stored-only settings (K18, `0e625717`), Anthropic workload federation and DiscreteStack overlays (P11, `dcbcb399`) and the MCP stream (X10, `e851e906`). Both daemons match 189 session recordings on eleven hosts, `k18` being the new one. The audits A3 and A4 are closed, and I-005 holds what they found.

Running when this was written, nothing of it committed:
- V8 (T-9C0FCC): the screen paths in `felan-tui`, with five scenarios in `tools/tui-compare/scenarios/v8.mjs` that are already in the catalog. The subagent has finished and did not run the rebuilt client in tmux. The coordinating session's gate is `/tmp/ra-out/v8-gate.sh` with its log beside it: format, lint, tests, the five scenarios on both daemon setups, then the three catalogs (38, 61 and 87 expected). Commit `crates/felan-tui`, `v8.mjs` and `catalog.mjs` when it passes.
- K19 (T-03B921): dynamic thinking and the llama.cpp fallback classifier, as a subagent. It owns the daemon crates, `felan-engine` and `felan-models-classifiers`. Gate it with all session recordings on both daemons, 189 before it, with a daemon built in the worktree and not in a copy: the llama.cpp command source holds the build path, and the six recordings of `k16` fail otherwise.
- X11 (T-050F15): the powerline footer mid-turn, as a subagent. It owns `felan-ext-powerline` and `tools/tui-compare/scenarios/prewalk-review.mjs`. Until it lands, the three `prewalk-review` scenarios can fail on the packaged host with the client on its own daemon (`ctx 15/128k` against `ctx 11k/128k` at the checkpoint `entry`). The binary from before K18 fails the same way, so it is a race and not a regression.
Next, one after the other because each changes what the one before has: K20 (T-185F42, the daemon items in `MAP.md`, prompt not written), then L1f (no task yet). The README bullets that A3 and A4 found stale are not corrected yet: the lists are in the results of T-7FA2FF and T-AE0875.
Treat any uncommitted file as unfinished work of the unit that owns it. To build a `felan` binary while a unit has the daemon crates in an unfinished state, archive the head into a scratch directory and copy the finished unit's files over it, as `tools/client-perf/README.md` describes.

Waiting for the user:
1. Whether to continue past this point. The measurements: `tools/perf-compare/m7/report.md` (daemons), `tools/client-perf/m7/report.md` (clients and the whole product), and `research/compat-vs-performance.md`, section "State on 2026-12-04", for what was traded and what is left.
2. Decisions: the `codemode` tool needs a JavaScript engine in the binary (K15: QuickJS compiled in, a Rust engine, or the optional Node helper that Claude Code already uses), Shift+Enter in Apple Terminal (I-026, needs one more approved `unsafe` exception), the npm package name (`packaging/README.md`), the TLS library of the Linux binary (L1d, `packaging/RESULTS.md`), the release profile (thin LTO is 39 percent smaller and not faster, same file), and the eight license texts the package still lacks.
3. Units on hold: PF3 (sessions on several threads, held by the coordinating session because its gain is for many concurrent sessions, which is the cloud case), W1 (Windows, work list in `tools/windows-check/WORKLIST.md`), D0, D1 and M6 (cloud host), F1 (the opt-in on the real store, needs the user's confirmation before any use against `~/.felan`), and publishing.

Known gaps that no unit covers yet (`INCOMPATIBILITIES.md`, I-005, has the full list): `felan update` cannot check for or install a release, no provider was run against a real account, existing-browser authorization was not run against a real Chrome, and user Pi extensions written in JavaScript are not loaded (I-002, permanent).

tmux catalogs, exact commands (the k4 one needs the file under `tui/`, the session host file of the same name fails eight scenarios on both sides). `FELAN_TUI_RUST_DAEMON=self` makes the Rust client start the daemon from its own executable:

```sh
export FELAN_TUI_RUST_CLIENT=$R/felan FELAN_TUI_RUST_DAEMON=self
node rust/tools/tui-compare/run.mjs --clients ts,rust --pair ts,rust
node rust/tools/tui-compare/run.mjs --clients ts,rust --host-config rust/session-cases/tui/host.k4.json --pair ts,rust
node rust/tools/tui-compare/run.mjs --clients ts,rust --host-config apps/felan/src/host.json --pair ts,rust
```

Session task ids of the last stage: U1 T-280A12, U2 T-A9ED87, U3 T-D6FFC4, U4 T-541460, U5 T-482212, U6 T-4844B2, U7 T-9B6792, C1 T-9264F4, C2 T-FBFF3B, C3 T-A29B36, T2 T-76E211, T3 T-B69471, T4 T-220058, V1 T-3338F0, V1b T-738053, V1c T-0A80BB, V2a T-4B3CF4, V2b T-328C7B, V2 T-415CE9, V3 T-18DCFE, M5 T-63F730, P5 T-6E9805, P6 T-39597A, P7 T-35941D, K10 T-1AFD1B, K11 T-2EE88A, L0 T-5710D7, W0 T-E76E5A, W1 T-EBEF90, D0 T-1579C9, D1 T-8E8CEE, M6 T-19B266, E1 T-14F90E, F1 T-8CC881, M7 T-27DDED, B1 T-FA35B5, B2 T-52C989, PF1 T-D2335A, PF2 T-E90DB0, PF3 T-248063, fixes T-F02964. `MAP.md` is the record that counts.
