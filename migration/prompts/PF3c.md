You are implementing unit PF3c of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: `crates/felan-daemon/src/projection.rs` and the directory `crates/felan-daemon/src/projection/`, with their tests. No other file of the crate, no manifest. Measurements that need a change elsewhere are made in a scratch clone under /tmp (`git clone` of the worktree's `HEAD` plus your diff, not `git worktree`). Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- The worktree has uncommitted changes of the unit L1d (the manifests, `Cargo.lock`, a new crate `felan-tls`, client constructors, `packaging/`, `clippy.toml`) which the coordinating session is checking and will commit while you work. They are not yours: do not edit, stage or revert them, and build with `--locked`. No other unit edits `felan-daemon` while you work.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf3c CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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
A run of the store check (`migration/tools/store-copy`) on a copy of the user's real store is going on in Docker and takes hours. Do not use Docker at all in this unit: no `docker run`, no store check, no Linux check. Never read, list or mount a Docker volume whose name starts with `felan-store-copy-`, never read a directory under /tmp or /private/tmp whose name starts with `felan-store-copy`, and do not start the store check while a container named `felan-store-copy-*` exists.
Put a time limit around every test and comparison command. Start nothing in the background that outlives your last turn: an earlier unit left containers and a benchmark running after its report. Never start a queue or a script that runs on after the command that started it returns: four earlier units left one running. The comparison tools share one slot: when it is taken, wait for it, up to 20 minutes, and do not report a check as not run because the slot was taken once. By turn 80 stop starting work, and before your final message check `ps` and `docker ps` for what you started, stop it, and remove your scratch directories under /tmp (keep your Cargo target directory).


## Task: a streamed delta does not take the lock of the control store

Unit PF3c of `migration/MAP.md`, the first implementation unit of PF3. Read first: ADR-045 in `docs/rust/DECISIONS.md`, and in `migration/research/pf3-inventory.md` the row "Store" of section 1, hop 3 of the streamed delta in section 4, section 5, and row 1 of the table in section 7.

What is there today. `crates/felan-daemon/src/projection/live.rs` subscribes to the engine's events. For a `SessionEvent::MessageUpdate` it calls `b.apply(|p| p.receive_update(message, event, &mut b.store.lock().unwrap()))`, so every streamed delta locks the one `ControlStore` of the process. `SessionProjection::delta` in `projection.rs` uses the store only when a stream is lost or reaches a limit, where it publishes the marker `stream.completion_only`. `Bound::event` holds the lock for the whole of `receive`, and the timer holds it for the whole of `refresh`, including the work that only builds a view or a JSON value. About a third of the daemon's CPU for 16 concurrent streams is inside that region, and with worker threads it is what the threads would queue for.

1. A delta of text, of thinking or of a tool call's arguments is applied without locking the store. The store is locked on that path only where it is read or written: the marker at a limit and at a lost unit. Frames, offsets, the limits and the order of the marker relative to the deltas before it stay exactly as they are.
2. Measure before you narrow anything else. In a scratch clone, count how often and for how long the store's lock is held, by operation: a delta, the timer's `refresh`, `receive` by event type, and whatever else takes it on the path of a reply (admission, commands, attach, the frame pump), during the workloads `stream.concurrent-16`, `stream.long` and `tools.many` of `migration/tools/perf-compare` on both hosts. Give count, total, median, 99th percentile and maximum for each, and the share of the daemon's CPU that is under the lock, before and after step 1. The instrumentation is not committed.
3. With those numbers, narrow `refresh` and `receive` where the lock is held across work that does not touch the store and that work is a real share of the hold time. Keep every sequence that today reads the store and then writes it under one acquisition: a revision is taken and the change published without another session's write in between only as far as that is true today, and no further. Say for each place what you moved out and why it is safe, or why you left it.
4. Tests. One that holds the store's mutex on another thread while a delta is applied: the delta's frame is produced within a bounded wait and the test fails with a clear message if it blocks. One that shows the marker of a limit still comes after the deltas before it and before the frames after it. The existing tests of the projection keep passing unchanged, or you name each one you changed and why.

## Proof
- Format, lint with `-D warnings` and the tests of `felan-daemon`, with counts.
- The session recordings of the hosts `m1`, `k4` and `packaged` against a release build of the daemon with your change (`migration/tools/session-compare/README.md`): every case matches.
- The table of step 2, before and after, with the load.
- The stream metrics of `migration/tools/perf-compare` for the unchanged release build of `HEAD` and for yours, alternating inside one run, with the load: nothing gets slower with one thread.
- `git status --short` shows your files beside those of L1d, and `git diff --stat -- crates/felan-daemon/src/projection.rs crates/felan-daemon/src/projection` at the end of the report.
