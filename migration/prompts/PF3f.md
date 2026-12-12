You are implementing unit PF3f of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: in `crates/felan-daemon`: `src/registry.rs`, `src/executions.rs`, `src/processes.rs`, `src/run_hold.rs`, `src/session_lifecycle.rs`, `src/session_threads.rs`, and in `src/configuration.rs`, `src/broker.rs` and `src/commands.rs` the places that publish a frame directly, with their tests and new tests under `tests/`. Also `migration/tools/perf-compare/stress.mjs` with its test, only where you find a defect of the tool, which you name. No other file of the crate, no manifest. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- No other unit edits the worktree while you work. Build with `--locked`. Every HTTP client is built through the crate `felan-tls`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf3f CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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


## Task: a session's frames reach an attachment in the order of their revisions

Unit PF3f of `migration/MAP.md`. Read first: ADR-045 in `docs/rust/DECISIONS.md`, the rows PF3d, PF3e and PF3s of `migration/MAP.md`, and the paragraph on the stress run in `migration/tools/perf-compare/README.md`.

What was found. The stress tool `migration/tools/perf-compare/stress.mjs` drives 32 root sessions at once, each through a prompt, a tool call that starts a child session, a close, a reopening and a deletion. Against the original, every attachment receives its frames with revisions that rise by one. Against the Rust daemon, with one thread as with eight, every first attachment to a child session (640 of 640 in 20 rounds) receives `run.updated` at revision 21 after revision 13 and then `executions.changed` at revision 14: seven frames arrive after a frame with a higher revision. A client that drops what is older than what it has seen loses messages of a subagent. No recorded case shows it.

The cause as far as it is read. A session's projection queues its frames, and a pump task sends them to the attachments (`Entry::publish_queued` and the pump, `src/registry.rs` near line 196 and `src/session_lifecycle.rs`). Some code publishes a frame with a revision directly with `Entry::publish`, past that queue: `update_execution` in `src/executions.rs` near line 312 (`run.updated`, the one the stress run hit), and the same shape in `src/configuration.rs` near 120, `src/commands.rs` near 92, `src/run_hold.rs` near 150, `src/broker.rs` near 558 and `src/processes.rs` near 153 and 290. The revision of a direct frame was taken from the store after those of the queued frames. The original has no queue: its projection publishes at once (`apps/daemon/src/daemon/projection.ts`, `publish`), so there a frame cannot be overtaken.

1. A test that fails today: a session whose projection has frames queued when `update_execution` publishes, and an attachment that then receives a lower revision after a higher one. No timing: hold the pump.
2. Fix it in the one place that makes it impossible, not at each caller: a frame with a revision reaches the attachments after everything the projection queued before it. Choose between draining the queue inside `Entry::publish` and sending the direct frames through the queue, and say why. Look at: `publish_queued` calls `publish` while it holds the queue's lock; what the pump does with an error in the queue, which a drain elsewhere must do too; a direct publisher that runs on another thread than the session's worker (process watchers, recovery, the main thread); the attach step, which takes its snapshot and then publishes what is queued; and frames without a revision (streamed text, native frames), whose place relative to the queue must stay what it is.
3. With one thread every recorded case keeps matching: the order changes only where it was wrong. With 4 threads the same.
4. The stress run, 20 rounds, against the release build with one thread and with eight. The original's reference runs of 2026-12-12 are under `migration/tools/perf-compare/results/pf3s-ts*.json`; run the original again only if the tool cannot use them. Report: revisions out of order (there must be none), and what still differs from the original and between one thread and eight, each kind with its count and its cause. The first attachment to a root had 31 revisions against the original's 30, one `executions.changed` more, and another order at positions 12 to 17 and 23 to 32 of its frames by kind: after the fix say whether that is the same defect, the timing of a child against its parent, or something else.
5. With eight threads one child of 640 stored an assistant error `Connection error.` before it went on (round 9, root 13 of the run of 2026-12-12). Run 60 rounds with eight threads and 60 with one and count such errors. If they come only with several threads, find where the connection fails (the fixture provider's accept queue, a pooled connection of one runtime used by another, a connection opened on a worker that stopped) with the daemon's log and the fixture's, and fix what is in your files or report it with file and line.

## Proof
- Format, lint with `-D warnings` and the tests of `felan-daemon` (with and without the feature `migration`) and of `felan-daemon-bin`, with counts.
- The session recordings of the hosts `m1`, `k4` and `packaged` with one thread and with 4: all match.
- The stress runs of steps 4 and 5 with their counts and the paths of their output files under `migration/tools/perf-compare/results/`.
- `git status --short` shows your scope only, and `git diff --stat` at the end of the report.
