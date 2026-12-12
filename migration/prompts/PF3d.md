You are implementing unit PF3d of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only, in `crates/felan-daemon`: a new `src/session_threads.rs`, `src/lib.rs`, `src/supervisor.rs`, `src/supervisor/`, `src/admission.rs`, `src/registry.rs`, `src/session_lifecycle.rs`, `src/session_management.rs`, `src/commands.rs`, `src/server.rs`, `src/server/`, `src/run_hold.rs`, `src/executions.rs`, `src/workers.rs`, `src/lifecycle/service.rs`, the tests of these and new tests under `tests/`; and `migration/tools/perf-compare/` (the runner already rotates a build at 1, 2, 4 and 8 threads; not the directories of earlier runs). Not `src/projection.rs` or `src/projection/`, not `eviction.rs`, `processes.rs`, `remote.rs`, `broker.rs`, `configuration.rs`, `session_services.rs`: if one of those has to change for yours to compile or to be correct with one thread, make the smallest change and name it in the report. No manifest. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- No other unit edits the worktree while you work. Build with `--locked`. Every HTTP client is built through the crate `felan-tls`, and `clippy.toml` rejects one built directly.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf3d CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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


## Task: worker threads, the routing of a root to its worker, and a writer on each worker

Unit PF3d of `migration/MAP.md`, the second implementation unit of PF3. Read first: ADR-045 in `docs/rust/DECISIONS.md`, all of it. Then `migration/research/pf3-inventory.md`, sections 2, 4, 6 and 7, and `migration/research/pf3-prototype.md` with `migration/research/pf3-prototype.patch`. The patch is where you start, not what you deliver: it was made to measure, it chooses the worker by a hash, and it leaves the writing of every socket on the main thread, which is why a single stream got slower with it.

What the daemon does today: one current-thread runtime runs everything (`src/supervisor/unix.rs`). What it does after this unit, when the environment variable `FELAN_DAEMON_THREADS` is 2 or more:

1. Workers. That many worker threads, each with its own current-thread runtime, named, started when the daemon starts and stopped and joined when it has drained. Without the variable, or with 1, there is no worker and no handoff, and the daemon takes exactly today's path: no task, channel or lock is added to it. A value that is not a number from 1 to 64 is an error at start.
2. The directory. A root session is given the worker with the fewest loaded roots, the lowest index among equals, when the first session of its tree is loaded. It keeps that worker while any session of the tree is resident and gives it up when the last one is evicted or closed. A session's root comes from its stored lineage (section 6 of the inventory) and is resolved before the session is opened or restored. A root never moves while it is loaded.
3. Where work runs. On the root's worker: creating, opening and restoring a session (also the held runs restored at start), every command of a session once it is admitted, attaching and detaching, the frame pump, child executions and session workers. A child and a session worker run on their parent's worker also when the request that opens them comes from the main thread. On the main thread: the listener, reading every socket, admission, the lifecycle, the registry's directory, host maintenance without a parent, and everything this unit does not move.
4. The path of a request. The main thread reads a request and admits it. Every later step of that request runs on the session's worker in today's order of steps: the handler, queuing the reply and the header for native clients, and the gate that lets the work behind the reply start. For an attach, the snapshot, the subscription and the queued reply are one uninterrupted step on the worker, as they are on the one thread today.
5. Output. `src/server/output.rs` has one writer task for all connections. Give each worker a writer task of its own, and let a connection's queue schedule its flush on the writer of the thread that queued the frame; the main thread keeps today's writer. The queue already allows two flushers: `flush` takes the write half out of the shared state, a second flusher finds it gone and returns, and the first schedules again when frames are left. Do not change the merging of adjacent text, the limits, the back pressure, the acknowledgements or the one scheduler pass the writer takes before it drains. A socket is registered with the main thread's reactor and is written from a worker: check in Tokio's source of the pinned version that a write half may be used from a task of another runtime, and say what happens when the socket's buffer is full.
6. What this unit leaves to the next ones, and must not break with one thread: the cutoff of a worker's output at a stop, the limit of ADR-043 and the idle pass across workers, acknowledged eviction and drain, the registration of processes, the remote connector, and the two counted yields in `configuration.rs`. With several threads the daemon must still start, serve, stop and drain without a hang or a panic. Where an order can differ with several threads because of what is left, say where and why.

7. Waiting on the store. The unit before this one took the store's lock off the path of a streamed delta (`migration/research/pf3-store-lock.md`). A command still holds it for up to 22 ms and opening a session for up to 14 ms, and a worker that needs the store for another root waits that long. In a scratch build with 4 threads, measure how long the workers wait for the store's lock during `stream.concurrent-16` and `tools.many` on both hosts: count, total, 99th percentile, the longest wait, and which operation held the lock during the longest waits. Report it. Do not change the store or its callers for it in this unit.

## Budgets, with 4 threads against 1 thread of the same build
Measured with `migration/tools/perf-compare`, alternating inside one run, with the load given:
- One session: the wall time and the daemon's CPU of `stream.burst` and `stream.long`, and start, create, attach and `sessions.list`, are within 3 percent or within the spread of the measurement.
- The number of text frames of one reply is within 5 percent, which shows that the merging is intact.
- `stream.concurrent-16` is faster with 4 threads than with 1 on both hosts. Give the factor, and the same for 2 and 8 threads.
If a budget is not met, say what you measured, what causes it, and what you tried. Do not trade it against another.

## Proof
- Format, lint with `-D warnings` and the tests of `felan-daemon` and `felan-daemon-bin`, with counts. New tests: the directory (the fewest loaded roots, a tree keeps its worker, release at the last eviction), a daemon with 2 workers in which two roots with a child each run and each tree stays on one thread, and one connection attached to two roots on two workers that receives the frames of each in order.
- With one thread: the session recordings of the hosts `m1`, `k4` and `packaged` (`migration/tools/session-compare/README.md`), every case matches, and the command-line and ACP comparisons as `migration/tools/verify/run.sh` runs them in its stages `cli` and `acp`.
- With 4 threads: the same recordings, with the count and the cause of each case that differs. The prototype differed in six (`restart-question`, `restart-running`, `s06` on two hosts, `markitdown-command`, `prompt-history`): say which of them match now and why.
- The budgets as a table, and the report of the tool kept under `migration/tools/perf-compare/results/` with its path.
- `git status --short` shows your scope only, and `git diff --stat` at the end of the report.
