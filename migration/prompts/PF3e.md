You are implementing unit PF3e of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: in `crates/felan-daemon`: `src/server.rs`, `src/server/`, `src/admission.rs`, `src/commands.rs`, `src/broker.rs`, `src/configuration.rs`, `src/lifecycle/service.rs`, `src/lifecycle.rs`, `src/session_threads.rs`, with their tests and new tests under `tests/`. Not `src/projection.rs` or `src/projection/`, `eviction.rs`, `processes.rs`, `remote.rs`, `session_services.rs`, `session_lifecycle.rs`, `registry.rs`, `executions.rs`, `workers.rs`: if one of those has to change for yours to be correct, make the smallest change and name it in the report. No manifest. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- One other unit runs at the same time: PF3s repairs the stress tool `migration/tools/perf-compare/stress.mjs` and runs it against the release build `/tmp/felan-verify-pf3d/felan-daemon`. It edits no crate, and you do not edit `migration/tools/perf-compare/`. Build with `--locked`. Every HTTP client is built through the crate `felan-tls`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf3e CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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


## Task: the orders that cross threads

Unit PF3e of `migration/MAP.md`, the third implementation unit of PF3. Read first: ADR-045 in `docs/rust/DECISIONS.md`, the row PF3d of `migration/MAP.md`, section 2 of `migration/research/pf3-inventory.md`, and I-022 in `migration/INCOMPATIBILITIES.md`. Then read `crates/felan-daemon/src/session_threads.rs` and the paths of `server.rs`, `admission.rs` and `server/output.rs` that are taken only when the registry has session threads.

Where things stand. With `FELAN_DAEMON_THREADS` at 2 or more, a root session with its descendants runs on a worker thread, a request stays on that worker after admission, and each worker writes the frames its sessions queue. Without the variable, or with 1, the daemon takes the old path, and every recorded case matches. With 4 threads 103 of 109 session recordings match. A release build of the current head is at `/tmp/felan-verify-pf3d/felan-daemon`, and `/tmp/felan-verify-pf3d/t4/felan-daemon` is a wrapper that starts it with 4 threads; the session comparison takes either as its daemon command. The command-line comparison needs the binary itself, not a wrapper.

The rule for all of this unit: with one thread nothing changes. A path that is taken with one thread keeps its code, unless you can show that the new code gives the same order in every case and every recording still matches.

1. A command's reply and the frames the command produced. With 4 threads `process-control` and `shell` differ on the hosts `m1` and `k4` at `server-frames.jsonl:22:35`: the reply to the shell command comes before the `presentation.updated` that the command produced before it returned. With one thread the frame pump of the session runs before the connection's task queues the reply, by the order of the scheduler. On a worker the reply is queued by the admission job itself, ahead of the pump. Make the order explicit on the worker: what a handler produced before it returned is published before its reply is queued. Find out which commands this concerns and which it must not (a prompt's reply comes first and its run's frames after the gate), by reading and by the recordings.
2. The output of a worker after the reply to a stop. With 4 threads `restart-question` and `restart-running` differ on the host `m1`: frames reach the connection after the reply to the stop, where the recording has none. Read I-022: with one thread both daemons publish a session's last changes while they shut down, and whether those frames reach a client depends on how much there is to dispose, so the recordings of one host have them and those of another do not, and the Rust daemon matches both. A worker's writer flushes at once, while the main thread is still disposing. Find a rule that gives the one-thread result on both hosts, and say why it does. One to try first: from the moment a stop or a restart is accepted, every connection's flush is scheduled on the main thread's writer again, so that a frame queued during the shutdown is written only if the main thread comes round to it, as today.
3. The counted yields. `configuration.rs` waits two scheduler passes so that the reply to the request that let a caller continue is written first, and `broker.rs` yields after an answer that is not reply-first. Both sides of each are on the session's worker now. Find the recorded cases that hold these orders, run them 20 times each with 4 threads, and say whether the count still holds. Where it does not, or where it holds only by accident, replace the count with a wait for the thing itself: the reply queued, or the write acknowledged.
4. Anything else you find on the way in which an order that one thread gives by scheduling is not given with several. Section 2 of the inventory lists candidates. Fix what is in your files, report the rest with file and line.

## Proof
- Format, lint with `-D warnings` and the tests of `felan-daemon` (with and without the feature `migration`) and of `felan-daemon-bin`, with counts. New tests for steps 1 and 2 that fail without your change and do not depend on timing: hold the writer or the pump where the order is decided.
- With one thread: the session recordings of the hosts `m1`, `k4` and `packaged`, all matching, and the command-line and ACP comparisons as `migration/tools/verify/run.sh` runs them in its stages `cli` and `acp`.
- With 4 threads: the same recordings. The six that differed match, or you say for each why it cannot and what a client sees. Run the six 10 times each.
- `git status --short` shows your scope only, and `git diff --stat` at the end of the report.
