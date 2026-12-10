You are implementing unit PF5b of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: `crates/felan-daemon/src/registry.rs`, `projection.rs`, `projection/`, `eviction.rs`, `provider/`, `crates/felan-daemon-bin/src/`, `crates/felan-session/src/`, `crates/felan-engine/src/`, `crates/felan-agent/src/`, tests beside these files, and `migration/tools/perf-compare/memory/` with `migration/research/session-memory.md`. You do not own `crates/felan-daemon/src/session_lifecycle.rs`, `executions.rs`, `executions/`, `run_hold.rs` or `commands.rs`: another unit works there. A new third-party crate is not yours to add: measure it in a scratch copy and report it. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any Cargo.toml, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- One other unit works in this worktree at the same time, in crates/felan-daemon/src/session_lifecycle.rs, executions.rs, run_hold.rs and commands.rs. Use only `-p <crate>` cargo commands, never `--workspace`. If a file you do not own fails to compile, do not touch it: wait a minute and try again, at most five times, then build from a copy of HEAD made with `git archive HEAD | tar -x -C <fresh /tmp dir>` with your changed files copied over it.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf5b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
- Expected values come from running the original under Node 22. Never write an expected value by hand. The TypeScript workspace is built. Do not run pnpm install or pnpm build.
- The user's real data is off limits to you. Never read, list, copy or open `~/.felan`, `~/.felan-rust-trial`, a `.env` file, or any directory whose name starts with `felan-store-copy` under /tmp or /private/tmp (the coordinating session keeps a copy of the user's real store there). No real services and no real credentials.
- Never signal, stop or restart a process you did not start. These run on this machine and are not yours: the production daemons (`node <...>/felan/apps/felan/dist/daemon-host.js {"kind":"production"...`), the user's trial daemon (`~/.local/libexec/felan-rs/felan --internal-daemon {"kind":"trial","directory":"<home>/.felan-rust-trial"}`) with its clients, and the tmux servers and daemons of other runs.
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names. A README.md in a new directory says how to run and how to check, in plain sentences.
- A tracked file must not name the home directory or this machine. `git grep -l -e "$HOME" -e "$(scutil --get LocalHostName)" -e "Mac\.localdomain" -- .` must still list exactly ten files, and new untracked files must not name them either.
- Do not ask questions. Where something is open, pick the most reasonable option yourself, keep going, and name each assumption in the task result.
- You may add and change tests in your scope when the change requires it, also tests that encode the old behavior. Name each changed test and the reason in the task result.
- The comparison tools use fixed directories and their timing suffers under load. Before a run of one of them check `ps` for `session-compare/run.mjs`, `cli-compare/run.mjs`, `acp-compare/run.mjs`, `tui-compare/run.mjs`, `verify/run.sh` and `linux-check/run.sh`, and wait while one is running.

## Budget and report
You have at most 100 assistant turns. Batch commands. By turn 86 stop starting new work: make your scope compile, pass format and lint, remove scratch directories you created under /tmp (keep your CARGO_TARGET_DIR), confirm no process you started is still running, and write the final report. A partial result with an exact report is better than running out of turns.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.
7. Defects you found and fixed, in the Rust port, in the original or in a comparison tool, each with the symptom, how you found it, the cause, and the test or scenario that holds it now. The coordinating session copies them into migration/BUGS.md.



## What you may not touch, and how to leave
A run of the store check (`migration/tools/store-copy`) on a copy of the user's real store is going on in Docker. Never read, list or mount a Docker volume whose name starts with `felan-store-copy-`, never read a directory under /tmp or /private/tmp whose name starts with `felan-store-copy`, and do not start the store check while a container named `felan-store-copy-*` exists.
Put a time limit around every test and comparison command. Start nothing in the background that outlives your last turn: an earlier unit left containers and a benchmark running after its report. By turn 86 stop starting work, and before your final message check `ps` and `docker ps` for what you started, stop it, and remove your scratch directories under /tmp (keep your Cargo target directory).

## Task: what unit PF5 left of the memory of a loaded session

Unit PF5b of `migration/MAP.md`. Read `migration/research/session-memory.md` to its end first: PF4 measured, PF5 (`beca04b6`) shared the model catalog between sessions and drops the projected history when the last client detaches. Its numbers, one run each: a sweep of 200 child sessions at two per second peaks at 189 and 204 MiB (before 442 and 415, the original 355 and 325); a loaded session of 100 KiB holds 2.4 MiB live and adds 14.4 MiB of resident memory (the original adds 4.1 MiB); after eviction the Rust daemon's resident memory stays at about 200 MiB.

What is left, in this order, each with a measurement before and after from the tools under `migration/tools/perf-compare/memory/`:

1. **The 12 MiB between live and resident for a small session.** Opening a session allocates much more than it keeps. Find the peak (a heap profile of a scratch build with the high-water mark per call stack: reading and parsing the transcript, building the agent context, the projection, the catalog, the system prompt, extension start), and lower it: parse without an intermediate copy, build what is kept directly, reuse buffers. Nothing a client receives may change, and opening a large session must not get slower (measure with `migration/tools/perf-compare`, the large-session workloads; read its README).
2. **Give evicted memory back.** On glibc PF4 measured 419 MiB resident after eviction and 87 MiB after `malloc_trim`. Decide with numbers and build it: a trim after an eviction pass that freed a session (how long does it take on a heap of 400 MiB and of 3 GiB, on which thread does it run, and does a running turn of another session stall meanwhile?), or settings at start (`mallopt`). `libc` is a dependency already; if its version lacks a declaration, declare the function yourself with `unsafe extern "C"` under the crate's rule for unsafe code (read ADR-018 in docs/rust/DECISIONS.md first, it names the one exception that exists and how a new one is recorded; if the rule forbids it, report and stop this item). On macOS say what the system allocator offers (`malloc_zone_pressure_relief` returned zero in PF4) and whether anything is worth building.
3. **The figures on glibc after PF5 and after your changes**, in a Linux container of your own (the image `felan-linux-check:rust1.100.0-node22.23.4` has the toolchain; mount no volume of the store check): one loaded session at 100 KiB, 1 MiB and 10 MiB, the sweep of 200, and memory after eviction in two rounds.
4. **Sharing message content between the transcript and the agent's context** (PF4's second change, 14 MiB of a 10 MiB session), only if turns remain after the first three and you can prove it against the model request recordings and the compaction cases byte for byte. Otherwise leave it and say so.

## Proof
- The numbers above, before and after, and a line for each that comes from one run.
- Nothing a client sees changes: `FELAN_COMPARE_HOST` `m1`, `k4`, `k7`, `k8` and `packaged` of the session comparison on your release build, the cases under `migration/session-cases/restored-powerline`, `restored-reads` and `k33`.
- Format, lint and tests of every crate you changed.
- `migration/research/session-memory.md` gains a section with what you changed, the numbers, and what you left and why.
