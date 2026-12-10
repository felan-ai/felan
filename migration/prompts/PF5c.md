You are implementing unit PF5c of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: `migration/tools/perf-compare/memory/` (the tool and its README), `migration/research/session-memory.md`, and a new directory `migration/research/session-memory/` for patch files. Nothing under `crates/`, no Cargo.toml and no Cargo.lock in the worktree: every variant is built from a copy made with `git archive HEAD | tar -x -C <fresh /tmp dir>` and changed there. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- Two other units work in this worktree at the same time, in `crates/felan-daemon`, `crates/felan-store`, `crates/felan-ext-memory` and `crates/felan-daemon-bin`. You build from copies of HEAD, so their unfinished files do not reach you. They run the session comparison, whose timing suffers under load: do not run more than one build or one measurement at a time, and take each measurement only while no build of yours is running. Use only `-p <crate>` cargo commands, never `--workspace`. If a file you do not own fails to compile, do not touch it: wait a minute and try again, at most five times, then build from a copy of HEAD made with `git archive HEAD | tar -x -C <fresh /tmp dir>` with your changed files copied over it.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf5c CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true` (for this unit the network is allowed for one purpose, see the task), from the repository root, as crates/AGENTS.md shows.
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
The coordinating session keeps Docker volumes with a copy of the user's real store. Never read, list or mount a Docker volume whose name starts with `felan-store-copy-`, never read a directory under /tmp or /private/tmp whose name starts with `felan-store-copy`, and do not start the store check while a container named `felan-store-copy-*` exists.
Put a time limit around every test and comparison command. Start nothing in the background that outlives your last turn: an earlier unit left containers and a benchmark running after its report. By turn 86 stop starting work, and before your final message check `ps` and `docker ps` for what you started, stop it, and remove your scratch directories under /tmp (keep your Cargo target directory).


## Task: what keeps the daemon small when many sessions are opened quickly

Unit PF5c of `migration/MAP.md`. This unit measures and recommends. It ships nothing: no change under `crates/` reaches the worktree. Read `migration/research/session-memory.md` first, and the README of `migration/tools/perf-compare/memory`.

What happened. A driver opened the 3,167 sessions of a real store one after the other in a Linux container: attach, read the whole history and tree, detach, next. The original took about 0.4 s for a session and finished with a peak of 3,276 MiB. The Rust daemon is faster, about 1.6 sessions a second, and was killed for memory by the kernel at session 160 with about 3.4 GiB available: 544 MiB resident after the first session, 1,397 after 50, 2,345 after 100, 3,061 after 140, about 18 MiB for each session. With the driver waiting one second after each session it finished with a peak of 2,164 MiB. The transcripts average 1.2 MiB. The earlier work (sharing the model catalog, dropping history pages of a session without a client, fewer allocations at opening) gave about 10 percent there, and its measure, 200 small child sessions, did not stand for this store.

What is known about the cause, from the research note. A loaded session of 1 MiB costs about 22.6 MiB resident and 8.4 MiB live. A session without a client is evicted when it has been idle for 60 s (`crates/felan-daemon/src/eviction.rs`), so a fast client has every session of the last minute loaded at once. After an eviction the live bytes go back to the start value, and the resident size does not: glibc keeps the pages (`malloc_trim` returned 330 MiB of 420 in the test) and so does the macOS allocator, whose pressure-relief call returned nothing.

Measure these variants, each as a release build of `felan-daemon` from its own copy of HEAD:
0. HEAD unchanged.
1. A bound on what is loaded: when more than N sessions are loaded that no client is attached to and that could be evicted by every rule except the 60 s, the daemon evicts the one detached longest ago at once. N of 8 and 32.
2. Variant 0 with `malloc_trim(0)` on Linux after each eviction pass that evicted a session.
3. Variant 0 with the crate `mimalloc` as the global allocator, with its defaults.
4. Variant 0 with the crate `tikv-jemallocator` as the global allocator, with its defaults, and once with a decay time you choose and name.
5. Variant 1 with N of 8 combined with 2, and combined with 3.
And the original daemon on the same sweep, on macOS, and in the container if you can start it there within ten turns (the store check, `migration/tools/store-copy`, builds and runs the original in that image; read how). If not, say so and leave it out.

The network: `mimalloc`, `tikv-jemallocator` and what they need to build are not in the offline cache. For these crates only you may run `cargo fetch` or a build with `CARGO_NET_OFFLINE=false`, inside your copies under /tmp. Name each crate and version that was downloaded in the report. A copy that already has them builds offline again.

The sweep. Extend the generator of the memory tool: 400 root sessions of the version 3 session file format, 70 percent with a transcript of 300 KiB, 25 percent of 2 MiB, 5 percent of 10 MiB, in a fixed shuffled order, so that the mean is about 1.2 MiB. No real store, model or credentials. The driver attaches to each in listing order, pages through all of `session.history` and `session.tree`, detaches, and goes on without a pause. It samples the daemon's resident size after each session. Then it waits 90 s and samples again, opens the first 50 sessions a second time, and samples again.

Where. On macOS natively, and in the Linux container of `migration/tools/linux-check` (arm64, glibc) with `--memory 3400m` and no network, where a kill is a result to report with the session it happened at.

For each variant and place report: whether it finished, the peak resident size, the size after the last session, after the 90 s, and after the second pass; the time of the sweep and the median and 90th percentile time of one session; for variant 1 the number of evictions. One run each is enough if a second run of variants 0 and 1 shows how far two runs differ: give that spread and do not rank variants that lie inside it.

For variant 1 also say what a client can see of it: run `node migration/tools/session-compare/run.mjs compare --daemon-cmd <that build>` for the host `m1` and give the count and each failing case, and say which requests answer differently when a session was evicted earlier than after 60 s (`sessions.list` shows `residency`).

Deliver:
- The sweep mode in `migration/tools/perf-compare/memory/`, with its README: how to run it, how to check it.
- A section "A fast sweep of many sessions" in `migration/research/session-memory.md` with the method, the table, and a recommendation: which variant, for macOS and for Linux, and what it costs (a dependency with its size in the binary, an `unsafe` call, a visible difference from the original, time).
- Each variant's change as a patch against HEAD in `migration/research/session-memory/`, named after the variant, with one line in a README there on how to apply it. A patch must not name the home directory.
- No decision is yours: the choice of an allocator crate or of an `unsafe` call belongs to the user, and the report is what they decide from.
