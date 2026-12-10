You are implementing unit PF5 of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: `crates/felan-daemon/src/` (the registry, the projection, eviction, the session lifecycle and what else holds a loaded session), `crates/felan-daemon-bin/src/` for a call at start or after eviction, `crates/felan-engine/src/`, `crates/felan-session/src/` and `crates/felan-agent/src/` as far as the third change below needs them, tests beside these files, and `migration/tools/perf-compare/memory/` with `migration/research/session-memory.md`, which you extend with your results. No other unit works in the worktree now. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any Cargo.toml, any recording, or any TypeScript source. Do not commit, stash, reset or check out anything. A new third-party crate is not yours to add: if an allocator crate is the answer, measure it in a scratch copy and report it.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- No other unit works in this worktree at the same time. The coordinating session runs the store check in Docker meanwhile. Use only `-p <crate>` cargo commands, never `--workspace`. If a file you do not own fails to compile, do not touch it: wait a minute and try again, at most five times, then build from a copy of HEAD made with `git archive HEAD | tar -x -C <fresh /tmp dir>` with your changed files copied over it.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf5 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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
A run of the store check (`migration/tools/store-copy`) on a copy of the user's real store is going on in Docker. Never read, list or mount a Docker volume whose name starts with `felan-store-copy-`, never read a directory under /tmp or /private/tmp whose name starts with `felan-store-copy`, and do not start the store check, not on its synthetic store either, while a container named `felan-store-copy-*` exists. Your measurements run on this Mac with the tools under `migration/tools/perf-compare/memory/`, and in a Linux container of your own without those volumes for the glibc numbers.

## Task: a loaded session costs less memory, and evicted memory goes back

Unit PF5 of `migration/MAP.md`. Read `migration/research/session-memory.md` first: unit PF4 measured what a loaded session holds and ranked four changes, and `migration/tools/perf-compare/memory/` has its tools.

Why it is urgent. The coordinating session ran the Rust daemon over a copy of the user's store in a Linux container with 3.4 GiB of memory available: a client attaches to one session after the other, reads its history and tree, detaches, about two sessions a second. The daemon's resident memory grew by about 20 MiB per session, 616 MiB after the first, 2,505 MiB after 100, 3,297 MiB after 140, and the kernel killed it (SIGKILL) at session 141 of 3,167. The original daemon went through all 3,167 and peaked at 3,276 MiB. Most of those sessions are child sessions of a few roots with transcripts of some hundred kilobytes, where PF4 measured 18.8 MiB for the Rust daemon against 6.7 MiB for the original. Sessions idle for 60 seconds are evicted in both; at two sessions a second about 120 are loaded at once. Setting glibc's `MALLOC_ARENA_MAX=2`, `MALLOC_TRIM_THRESHOLD_` and `MALLOC_MMAP_THRESHOLD_` to 131072 changed nothing (killed at session 141 again), so what grows is live memory of loaded sessions, not only pages the allocator keeps.

What to do, in this order, each with a measurement before and after from the PF4 tools (extend them where a number is missing):

1. **Find where the 18.8 MiB of a small loaded session are.** PF4 attributed a 10 MiB transcript (transcript 14.8, agent context 14.0, projected history 11.6 MiB) and not the fixed cost of a session with a transcript of 100 KiB. Profile that case with a heap profile of a scratch build: per-session providers and services, the extension runner and the registrations of 28 extensions, tool executors with their schemas, the codemode declarations, UI vocabulary, buffers. Say what is resident and not live as well (pages the allocator keeps from the open). Fix the largest items that can be shared between sessions or built when first used, without changing any frame a client receives or its order.
2. **Drop the projected history when the last client detaches** (PF4's first change, 9.8 MiB per session of 10 MiB), and anything else a session with no client attached does not need until the next attachment or the next event of a run. A session with a running turn keeps what the run needs.
3. **Share the message content between the transcript and the agent's context** (PF4's second change), only if the first two leave the cost of a long session far above the original's and you can keep per-branch edits and per-request hook mutations separate. This one touches what a model request is built from: the model request recordings and the compaction cases must match byte for byte. If you run short of turns, leave this one and say so.
4. **Give evicted memory back.** On glibc the resident memory stayed at 419 MiB after eviction and fell to 87 MiB after `malloc_trim` (PF4). Decide with numbers what the daemon does: a trim after an eviction pass that freed more than some amount (what does it cost in time on a large heap, and does it stall a running turn?), the allocator's settings at start (`mallopt`), or neither. On macOS PF4 saw 452 to 395 MiB with a pressure relief call that did nothing; say what is possible there. `libc` and `nix` are already dependencies.

## Proof
- Numbers from the tools, both daemons, before and after: resident and live memory of one loaded session at 100 KiB, 1 MiB and 10 MiB of transcript on macOS and (Rust) on glibc; a sweep that opens 200 small child sessions of one root at two per second and reports the peak, which is the user's case in small; memory after all are evicted, in two rounds.
- A target to report against, not a promise: a small loaded session at or under the original's 6.7 MiB, and a sweep whose peak stays under the original's.
- Nothing a client sees changes: `FELAN_COMPARE_HOST` `m1`, `k4`, `k7`, `k8` and `packaged` of the session comparison on your release build, the cases under `migration/session-cases/restored-powerline`, `restored-reads`, `k33`, `k37` (its two cases fail today in a known way: the root's revision 31 against 35, and a timeout; they must not get worse) and `store-reopen`, and the daemon performance comparison's large-session workloads (`migration/tools/perf-compare`, read its README; they must not get slower beyond noise, and say what you measured).
- Format, lint and tests of every crate you changed.
- `migration/research/session-memory.md` gains a section with what you changed, the numbers, and what you left and why.
