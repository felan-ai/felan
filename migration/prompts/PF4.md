You are implementing unit PF4 of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: the new file `migration/research/session-memory.md` and the new directory `migration/tools/perf-compare/memory/` with the scripts that make your measurements. You change no crate and no existing tool in the worktree. To try a change, copy the tree with `git archive HEAD | tar -x -C <fresh /tmp directory>`, change the copy, and build it into your own target directory. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, any Cargo.toml or any TypeScript source. Do not commit, stash, reset or check out anything.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- Three other units work in this worktree at the same time and change files of crates/felan-daemon, crates/felan-store and crates/felan-ext-codemode. You build from a copy of HEAD, so their half-written files do not reach you. Use only `-p <crate>` cargo commands, never `--workspace`. If a file you do not own fails to compile, do not touch it: wait a minute and try again, at most five times, then build from a copy of HEAD made with `git archive HEAD | tar -x -C <fresh /tmp dir>` with your changed files copied over it.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf4 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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



## What you may not touch
A run of the store check (`migration/tools/store-copy`) on a copy of the user's real store is going on in Docker. Never read, list or mount a Docker volume whose name starts with `felan-store-copy-`, never start the store check, and never read a directory under /tmp or /private/tmp whose name starts with `felan-store-copy`. Your measurements run on this Mac in isolated fixtures, as `migration/tools/perf-compare` does, with stores you generate.

## Task: what a loaded session costs in memory, and what eviction gives back

Unit PF4 of `migration/MAP.md`. It is an investigation with measurements and a ranked proposal. You change nothing in the worktree's crates.

What was seen. The coordinating session opened the first 150 sessions of a copy of the user's store with each daemon in a Linux container, one after the other: attach, read the whole history and tree, detach. Resident memory of the daemon process, from `/proc/<pid>/status`:

| | original | Rust |
|---|---|---|
| after the first session (start included) | 1,269 MiB | 477 MiB |
| after 10 | 1,308 | 576 |
| after 50 | 1,450 | 1,419 |
| after 100 | 1,546 | 2,467 |
| after 150 | 1,664 | 3,451 |
| time for the 150 | 148 s | 75 s |

So the Rust daemon starts with a third of the memory and then grows about 20 MiB per opened session, the original under 3 MiB. Both evict a session that has been idle for 60 seconds (`apps/daemon/src/daemon/registry.ts` `evictIdle`, `crates/felan-daemon/src/eviction.rs`, checked every 15 seconds). The Rust run was over in 75 seconds, so most sessions were still loaded when it ended, and the original's run had time to evict. The store has 2,590 session rows and 35,000 message rows; most of the 150 sessions were child sessions of one root, with transcripts from a few hundred kilobytes to several megabytes; the host configuration is the packaged one (`apps/felan/src/host.json`), 31 tools, codemode on.

Questions, each answered with a number:
1. What is the resident memory of one loaded session in each daemon, as a function of its transcript size (for instance 100 KiB, 1 MiB, 10 MiB, 50 MiB of session file), on macOS and, if you can run a Linux container without the store check's volumes, on Linux with glibc?
2. What does eviction give back? Load N sessions, wait until all are evicted (state in `sessions.list`), and measure resident memory before, after, and after a second round of the same N. A daemon that returns to its level has no leak; one that keeps what it had has one, or an allocator that does not return memory. Tell these two apart (on macOS `vmmap --summary` and `heap`, or a scratch build with an allocator that reports; on Linux `malloc_trim` in a scratch build or `MALLOC_ARENA_MAX`).
3. What does a loaded session hold in the Rust daemon? Attribute the bytes: the parsed transcript and how often it is held (the engine's entries, the projection, the history pages, the tree), the catalog of tools with their JSON schemas and of models and commands (per session or shared?), the system prompt and context files, each extension's state, buffers of the store. Use a heap profile of a scratch build (for instance `dhat` or allocation counting behind a feature in your copy) and name the types and the files that allocate them.
4. What does the daemon hold that grows with the number of sessions ever opened and is not a loaded session (caches keyed by session, legacy summaries, projections in memory, logs)?
5. What is the same for every session of a root or of the daemon and could be shared (an `Arc` of the catalog, of schemas, of the system prompt) with no change in behavior, and what would each save per session?

Read first: `crates/felan-daemon/src/session_lifecycle.rs` (the entry a session keeps, the catalog cache near line 620), `crates/felan-daemon/src/registry.rs`, `eviction.rs`, `projection.rs`, `session_history.rs`, `crates/felan-engine/src`, and `migration/research/compat-vs-performance.md` with the results of PF1 and PF2 in `migration/MAP.md`, which made the large-session paths cheaper in time.

## Proof and report
- The scripts under `migration/tools/perf-compare/memory/` generate the stores (scripted providers, no network), drive both daemons and write the measurements, so the numbers can be made again. A README says how.
- `migration/research/session-memory.md` has the method, a table per question with both daemons, and a ranked list of changes: what to share or free, the files, the saving you measured in a scratch build for the top two or three, and the risk for recorded behavior (frames and their order must not change).
- Say plainly where a number is from one run or a noisy machine: three other units and a Docker run use this machine, so measure memory, which load does not change, and do not conclude from times.
- No change in the worktree outside your two paths. Remove your scratch copies and fixtures under /tmp when you finish, keep your target directory.
