You are implementing unit PF3b of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: `migration/research/pf3-prototype.md`, `migration/research/pf3-prototype.patch`, and `migration/tools/perf-compare/` (only to add a workload with more sessions or an option the measurement needs; the existing workloads keep their meaning and their numbers stay comparable; not the directories of earlier runs). You change no crate of the worktree: the prototype lives in a scratch clone under /tmp (`git clone` of the worktree, not `git worktree`), and its change comes back as the patch file. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- Two other units run at the same time. L1d changes the dependency lines of `reqwest` and `tokio-tungstenite` in the worktree's manifests and `Cargo.lock`: clone the commit `HEAD`, not the working tree. PF3a reads the daemon and writes `migration/research/pf3-inventory.md`: you do not edit its file and it does not edit yours. If that file exists when you need it, read it.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf3b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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


## Task: a prototype that runs root sessions on several threads, and what it gains

Unit PF3b of `migration/MAP.md`. Read first: `migration/tools/perf-compare/README.md`, `migration/research/compat-vs-performance.md`, and ADR-022 and ADR-043 in `docs/rust/DECISIONS.md`.

The Rust daemon runs every session on one thread: `crates/felan-daemon/src/supervisor/unix.rs` builds one current-thread Tokio runtime for the process. Measured on 2026-12-11 (`migration/tools/perf-compare/g9/report.md`): 16 concurrent streams of 1,600 deltas take 330 ms of wall time with 0.31 s of daemon CPU on the three-extension host, so the one thread is the limit, and 1.49 s with 0.97 s of CPU on the packaged host. The user asked on 2026-12-12 for the unit PF3: sessions on several threads, with every recorded case still matching.

The design to examine first: several threads, each with its own current-thread runtime. A root session and all of its descendants (child sessions, subagents, workers) always run on the same one of them. What belongs to the process is shared between the threads or stays on a main thread: the listener, admission, the lifecycle, the registry, the store, the broker. The reason for this shape is that the order of what one root publishes rests on the current-thread scheduler in many places today (task-locals, counted `yield_now`, the attach snapshot of a restored session), and inside a root that order would stay exactly as it is. Only what crosses threads needs an order of its own. One thread must mean exactly today's behaviour. The other shape, one multi-thread runtime with an explicit order for everything, is the alternative to hold against it.

First counts by the coordinating session, to save you the search: the daemon's crates have almost no `Rc` or `RefCell` (`felan-ext-codemode` 4, `felan-tools` 3, `felan-remote` 2, `felan-daemon` 1) and no `LocalSet` or `spawn_local` outside the terminal clients. `felan-daemon` has about 29 uses of the standard `Mutex`, 13 of Tokio's, 56 of atomics, 4 `task_local!` (`process_runtime.rs`, `context_ui.rs`, `ui_vocabulary.rs`, and one in `felan-engine/src/selection.rs`) and `yield_now` in `session_history.rs`, `configuration.rs` (two in a row, with a comment about two scheduler passes), `server/output.rs`, `workers.rs`, `broker.rs` and `felan-agent/src/execution.rs`. The store is one `Arc<Mutex<ControlStore>>` handed to the registry (`lifecycle/service.rs`, `registry.rs`).

The question this unit answers with numbers: what does that design gain, what does it cost, and what breaks. The prototype is for measuring, not for merging. Write down every shortcut it takes.

1. Clone `HEAD` of the worktree into a scratch directory under /tmp and build the release daemon there twice: unchanged, as the baseline, and with the prototype.
2. The prototype: the smallest change that makes the sessions of different roots run on different threads. The number of threads comes from the environment variable `FELAN_DAEMON_THREADS`. With 1, or without the variable, the daemon takes exactly today's path. Find where the work of a session starts (creation, restoration, a client's request, a timer, a child's start) and move it to the thread of the session's root. Leave the listener, admission and the lifecycle where they are. Whether a connection's reads and writes should run on the main thread or on the root's thread is for you to find out: measure both if that is cheap, and say which you kept.
3. Measure with `migration/tools/perf-compare`, alternating the builds inside one run so that both see the same machine: the baseline, the prototype with 1 thread, and the prototype with 2, 4 and 8 threads. Report the concurrent workloads (1, 4 and 16 sessions, and 64 if you add it) with wall time, daemon CPU and frames, and the single-session metrics that must not get worse: start, create, attach, the long reply, the burst, `sessions.list`. The machine is not quiet: a store check runs in Docker for hours and another unit builds. Measure anyway, give the load with every number, and repeat a comparison whose two sides saw different loads. The coordinating session repeats the final numbers on a quiet machine.
4. What stops matching. Run the session recordings of the hosts `m1`, `k4` and `packaged` against the prototype with 4 threads and with 1 (`migration/tools/session-compare/README.md`), then, as far as your turns allow, the cases with their own runner that `migration/tools/verify/run.sh` lists in its stage `extra`. For every case that differs give the cause: a race, an order that crossed threads, or something that also fails with 1 thread. Run a failing case five times on each build before you call it one or the other.
5. A stress run. A script that drives 32 roots at once, each through a prompt, a tool call, a child session, a close, a reopening and a deletion, for 20 rounds, against the prototype with 8 threads. Report panics, hangs (take a `sample` of the daemon when a round does not finish in its time limit) and lost or duplicated frames, and compare each session's final history with the same script against the build with 1 thread.
6. Write `migration/research/pf3-prototype.md`: what the patch changes with files and line counts, what it does not handle, the numbers of steps 3 to 5 as tables with the load, each hazard you hit with its file and line, and what the real implementation has to do differently from the prototype. Save the patch as `migration/research/pf3-prototype.patch` (`git diff` of the scratch clone against the commit you cloned).

## Proof
- The numbers of step 3 as a table, with the load, and the report of the tool kept under `migration/tools/perf-compare/results/` (git ignores that directory) with its path.
- The counts of step 4 for both thread counts, and each differing case with its cause.
- The result of step 5.
- `node --test migration/tools/perf-compare/perf-compare.test.mjs` if you changed the tool.
- `git status --short` in the worktree shows your files only.
