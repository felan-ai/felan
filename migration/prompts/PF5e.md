You are implementing unit PF5e of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: `migration/tools/perf-compare/memory/` and `migration/research/session-memory.md`. You change no crate. To measure with a diagnostic change, make it in a copy of HEAD under `/tmp` and build that; report the change you would make to a crate with the file, the line and the measured effect. No Cargo.toml. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- Two other units work in this worktree at the same time: K46c in `crates/felan-daemon` and `migration/session-cases/k46` and `k44`, and K42e in `crates/felan-models-responses` and `migration/session-cases/k42`. Neither touches your files. Build from a copy of HEAD (`git archive HEAD`), not from the worktree, so that their unfinished changes are not in what you measure. Use only `-p <crate>` cargo commands, never `--workspace`. If a file you do not own fails to compile, do not touch it: wait a minute and try again, at most five times, then build from a copy of HEAD made with `git archive HEAD | tar -x -C <fresh /tmp dir>` with your changed files copied over it.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf5e CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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


## Task: what stays after a session is evicted

Unit PF5e of `migration/MAP.md`. Read `migration/research/session-memory.md` and `migration/tools/perf-compare/memory/README.md` first, and ADR-043 in docs/rust/DECISIONS.md.

A client attached to each of 3,167 sessions of a real store, one after the other, read it and detached. The Rust daemon keeps at most eight sessions loaded without a client. Its resident memory, measured in a Linux container: 803 MiB after the first session (a very large one), 993 after 100, 1,098 after 1,000, 1,673 after 3,167. So with the bound in place it still grows by about 0.27 MiB for each session opened after the first thousand. The original on the same store: 1,338, 1,573, 1,951 and 2,803 MiB, which is 0.46 MiB per session, so the Rust daemon is not worse. The question is what the growth is, and whether it ends.

About 550 of those sessions are session files without a row in the control store, which both daemons register when a client attaches. The store had 2,590 session rows and 35,000 message rows before the sweep. The median transcript is small and the mean is 1.2 MiB.

1. Reproduce on macOS without Docker, with the sweep of the memory tool: several thousand synthetic sessions (child sessions and roots, some as session files without a row, sizes like the real ones), each attached, read and detached. Give resident memory and, with the allocator statistics the tool already reads, live bytes after 100, 500, 1,000, 2,000 and 4,000 sessions. If the growth does not show on macOS, say so and say what differs from the Linux run (the allocator, the legacy files, the size of the control store).
2. Find what grows. Candidates, none checked: maps of the registry and of the server that are keyed by a session and never shrink (the registry's own entries were changed in `f75047cd`; look for every `HashMap`, `IndexMap` and `Vec` that gets an entry when a session is opened, attached or registered, and for what removes it); the listing and the legacy summaries (`a76ebfa6` added a cache); the projection store and its caches; the control store's SQLite page cache and prepared statements, and the size of its in-memory snapshot (`snapshot()` in `felan-store`) as rows are added; subscriptions and broadcast channels of clients that detached; and pages the allocator keeps. A count of the entries of each such map after the sweep, from a diagnostic build, separates these quickly.
3. For each cause that is a leak (something that grows with every session ever opened and is never needed again), report the fix with the file and the line and measure its effect with a diagnostic build. For growth that is the store itself (rows that both daemons keep), say how much of the 0.27 MiB it is.
4. Write the findings into `migration/research/session-memory.md`, with the figures and the commands, and extend the tool where a measurement was missing (with its test).

## Proof
- The sweep before and after each diagnostic change, with the figures in a table, and the command lines.
- The tool's own tests.
- No crate changed in the worktree: `git status --short` shows your two paths only.
