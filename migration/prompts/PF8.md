You are implementing unit PF8 of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-040 in docs/rust/DECISIONS.md, and the section "Second sync with main" of migration/MAP.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: in `crates/felan-daemon` the code that runs when a session is created or started (source, tests), but not `processes.rs`, `process_runtime.rs` or anything about stored process rows; `crates/felan-daemon-bin/src/setup_dependencies.rs`; the code that looks for an installed program in `crates/felan-ext-claude-code`, `felan-ext-antigravity`, `felan-ext-rtk-optimizer`, `felan-ext-markitdown` and `felan-ext-browser` (source, tests); in `migration/tools/perf-compare` only a new measurement and its test. No manifest. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, migration/research, any manifest or lockfile unless your scope names it, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- Other units may work in this worktree at the same time, each in its own crates or tools. Yours: what a session start costs since the merge. You do not touch a crate or a tool of another unit, and they do not touch yours. If a build fails in a crate that is not yours, that unit is in the middle of an edit: wait two minutes and build again, up to five times, and do not edit the crate. Build with `--locked`. Every HTTP client is built through the crate `felan-tls`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf8 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
- Expected values come from running the original under Node 22. Never write an expected value by hand. The TypeScript workspace is built. Do not run pnpm install or pnpm build. The TypeScript sources of this worktree are main at `92bcfcc8`, merged on 2026-12-12: `@felan-ai/felan` 0.43.1, the daemon 0.9.1, Pi 1.10.0. Pi 1.8.0, which the Rust crates copied until now, is unpacked under `/tmp/ra-out/sync2/pi-1.8.0` beside `/tmp/ra-out/sync2/pi-1.10.0` for reading a diff; the build runs the installed 1.10.0.
- The merged original can install add-ons at the start of its daemon and can find a Claude Code or Antigravity program of this machine's user. The comparison tools deny that (`FELAN_DEPENDENCY_INSTALLS=deny`, stand-ins for `claude` and `agy` first on `PATH`). A recorder you write does the same: it never lets either build reach the network, a real installer, or a program outside its fixture.
- The user's real data is off limits to you. Never read, list, copy or open `~/.felan`, `~/.felan-rust-trial`, a `.env` file, or any directory whose name starts with `felan-store-copy` under /tmp or /private/tmp (the coordinating session keeps a copy of the user's real store there). No real services and no real credentials.
- Never signal, stop or restart a process you did not start. These run on this machine and are not yours: the production daemons (`node <...>/felan/apps/felan/dist/daemon-host.js {"kind":"production"...`), the user's trial daemon (`~/.local/libexec/felan-rs/felan --internal-daemon {"kind":"trial","directory":"<home>/.felan-rust-trial"}`) with its clients, and the tmux servers and daemons of other runs.
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names. A README.md in a new directory says how to run and how to check, in plain sentences.
- A tracked file must not name the home directory or this machine. `git grep -l -e "$HOME" -e "$(scutil --get LocalHostName)" -e "Mac\.localdomain" -- .` must still list exactly ten files, and new untracked files must not name them either.
- Do not ask questions. Where something is open, pick the most reasonable option yourself, keep going, and name each assumption in the task result.
- You may add and change tests in your scope when the change requires it, also tests that encode the old behavior. Name each changed test and the reason in the task result.
- The comparison tools use fixed directories and their timing suffers under load. Before a run of one of them check `ps` for `session-compare/run.mjs`, `cli-compare/run.mjs`, `acp-compare/run.mjs`, `tui-compare/run.mjs`, `verify/run.sh` and `linux-check/run.sh`, and wait while one is running.

## Budget and report
You have at most 90 assistant turns. Batch commands. By turn 76 stop starting new work: make your scope compile, pass format and lint, remove scratch directories you created under /tmp (keep your CARGO_TARGET_DIR), confirm no process you started is still running, and write the final report. A partial result with an exact report is better than running out of turns.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.
7. Defects you found and fixed, in the Rust port, in the original or in a comparison tool, each with the symptom, how you found it, the cause, and the test or scenario that holds it now. The coordinating session copies them into migration/BUGS.md.



## What you may not touch, and how to leave
Do not use Docker in this unit: no `docker run`, no store check, no Linux check. Never read, list or mount a Docker volume whose name starts with `felan-store-copy-`, and never read a directory under /tmp or /private/tmp whose name starts with `felan-store-copy`.
Put a time limit around every test and comparison command. Start nothing in the background that outlives your last turn: an earlier unit left containers and a benchmark running after its report. Never start a queue or a script that runs on after the command that started it returns: four earlier units left one running. The comparison tools share one slot: when it is taken, wait for it, up to 20 minutes, and do not report a check as not run because the slot was taken once. By turn 74 stop starting work, and before your final message check `ps` and `docker ps` for what you started, stop it, and remove your scratch directories under /tmp (keep your Cargo target directory).

## Task: creating a session got four times slower on the packaged host

Unit PF8 of `migration/MAP.md`. Read first: the rows G7, PF8, S13 and PF2 of `migration/MAP.md`, `migration/tools/perf-compare/README.md`, `migration/research/compat-vs-performance.md`, ADR-021 (a difference is allowed when it makes the Rust build faster, and it is reported), and `scripts/test-isolated.sh`.

What was measured. `migration/tools/perf-compare/results/verify/report.md`, written by the whole verification on 2026-12-13 on `8dbc81bf`, ten trials at a load of 2 to 3:

| Metric | The original | The Rust daemon | Before the merge of 2026-12-12 |
| --- | --- | --- | --- |
| `packaged/sessions.create.wall` | 259 ms | 179 ms | 93 ms and 39 ms |
| `m1/sessions.create.wall` | 46 ms | 21 ms | the same |

So on the host with every extension, creating a session costs the Rust daemon 140 ms more than before the merge, and the first host, with three extensions, is unchanged. The merge brought main's dependency policy: at a session start the build looks for installed programs (Claude Code, Antigravity, RTK, MarkItDown, the browser helper), and the comparison tools put stand-ins for `claude` and `agy` first on `PATH` that fail. The guess, not yet shown: a failed probe is not remembered, so every session starts the same programs again, one after another. A user makes a session for every subagent, so this is paid often.

1. Show where the 140 ms go, with a measurement and not by reading: which programs the Rust daemon starts for one `sessions.create` on the packaged host of the performance comparison, in what order, how long each takes, and what waits for what. A stand-in that writes a line with a time for each start is one way; a sample of the daemon is another. Do the same once for the original, to know what it starts for each session and what it remembers between sessions (for the life of the daemon, per path, a failed result too?).
2. Make the Rust daemon pay less, in this order of preference: (a) remember what the original also remembers; (b) remember more than the original where the result cannot change within a daemon's life, or where a change is noticed cheaply (the file's path, size and time of change); (c) run probes that do not depend on each other at the same time; (d) answer `sessions.create` before a probe has finished when neither the answer nor the first view of a client depends on its result. (a) and (c) change nothing a client sees. For (b) and (d), say for each exactly what differs from the original and who could notice; a difference you cannot describe that way is not made.
3. A measurement that would have caught this: in the performance comparison, a case or a check that fails or reports when a second `sessions.create` on the packaged host starts a program that the first one already started with the same result. Keep it small.

Do not change what an attach shows, what a setup dialog asks, or when an installer may run. `FELAN_DEPENDENCY_INSTALLS=deny` stays as it is. The comparison tools run with stand-ins that fail, and a user's machine has the real programs or none, so also say what a session start costs with a real `claude` on `PATH` if one is installed on this machine (run it at most three times, with `--version` only, and never with a prompt).

## Proof
- The table of step 1 for both builds, before the change.
- `packaged/sessions.create.wall` and `m1/sessions.create.wall` for the Rust daemon before and after, measured in one run of the performance comparison at the same load (the README says how to compare an unchanged build with a changed one; build the unchanged one first from a clean copy of HEAD under your own target directory), with the number of trials and the spread.
- The session comparison on the Rust release build for the hosts `packaged`, `m1`, `k4` and `k8`: every case matches, or the cases that no longer match with the difference of step 2 that explains each.
- Format, lint with `-D warnings` in both feature modes, and the tests of every crate you changed, with counts.
- Each difference from the original, in one sentence each, or "none".
