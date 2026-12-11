You are implementing unit PF6 of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: `migration/tools/perf-compare/` (the runner, the workloads, the fixture provider it starts, the report, the tests and the README; not the directories of earlier runs `first-run`, `after-pf2`, `m7`, `m7-busy`, `g9`, `startup`, `trial`, `sync`, `memory`). You change no crate. To try a change of the daemon, make it in a copy of HEAD under `/tmp` and build that; report the change you would make with the file, the line and the measured effect. No Cargo.toml. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- No other unit works in this worktree at the same time.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf6 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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


## Task: where the extra time of a paced reply goes

Unit PF6 of `migration/MAP.md`. Read `migration/tools/perf-compare/README.md` first, all of it, and the report of 2026-12-11 in `migration/tools/perf-compare/g9/report.md`.

The daemon comparison has one kind of metric in which the Rust daemon is worse than the original: the wall time of a single paced reply. `stream.long` sends 20,000 one-character deltas, and the fixture's provider waits 1 ms after every 64, so 312 timers. On 2026-12-11, quiet machine, median of ten: 495 ms against 421 ms on the packaged host and 473 against 375 ms on the three-extension host, with a spread of about 150 ms on the Rust side and 20 ms on the original's. `stream.fanout` (the same reply to four clients) is 11 to 28 percent longer too. The daemon's CPU for the same reply is 0.20 s against 0.53 s, the same deltas without pauses (`stream.burst`) take 192 against 442 ms, and the time from the provider's write to the daemon's write of one delta is 0.115 against 0.234 ms. The Rust daemon writes about 1,830 frames for the reply and the original about 20.

Two explanations stand in the README, neither measured directly. One: the fixture's own timers. The 312 pauses take about 311 ms when the fixture's Node process stays busy and about 355 ms when it idles between bursts. Two: the system runs a mostly idle process on slower cores; two busy loops beside the run removed the difference on 2026-12-04. Tried on 2026-12-11 and without effect: a quality-of-service class of `user initiated` or `user interactive` for the daemon's thread (medians 468 and 508 ms against 524 ms without, on the packaged host, in three runs one after the other; the first of them started under a load of 10, which by the second explanation flatters it).

Find out where the time goes, by measuring it and not by reasoning:

1. Split the wall time of one paced reply. Make the fixture's provider record when it wrote the first and the last delta and how long each of its 312 pauses took, and the client record when it received the first and the last frame. Report, for each daemon and host: the provider's own span from first to last write; the sum of the pauses and their distribution (median, p95, the longest); the time between the provider's last write and the client's last frame; and the wall time as the tool reports it today. Ten trials, with the median and the spread, as the tool does.
2. If the provider's span is what differs: say why its timers take longer beside the Rust daemon. Candidates: the provider and the measuring client are one Node process, and with 1,830 frames arriving its event loop handles a read between two timers where with 20 frames it does not; a timer of 1 ms on an idle process is rounded up by the system; back pressure of the HTTP response. Separate them: a provider in a process of its own, a client that only counts bytes, a pause made by a busy wait instead of a timer. Each as an option of the tool, measured.
3. If the daemon is what differs (the time after the provider's last write, or reads of the provider's response that arrive late): say where, with a sample of the daemon (`sample`, as the tool already takes) and with the frame times, and try in a scratch copy what follows from it: reading the provider's response in larger pieces, writing the frames of one read in one `write`, or another way of waking the task. Report the measured effect. Do not change the worktree's crates.
4. Run every comparison alternating between the two daemons and, where you compare two builds or two options, alternating between those, on a quiet machine: check `sysctl -n vm.loadavg` before each run and wait when it is above 4. Give the load with each result.
5. Leave the tool with the split as part of its report, so that the next comparison shows it, with a test, and write into the README what was found, with the numbers, in place of the two unmeasured explanations.

## Proof
- The split for both daemons on both hosts, as a table, with the load.
- Each experiment of steps 2 and 3 with its numbers, also those that showed nothing.
- `node --test migration/tools/perf-compare/perf-compare.test.mjs` and a full run of the tool at the end, with its report kept under `migration/tools/perf-compare/results/` (that directory is ignored by git) and its path in your report.
- `git status --short` shows your directory only.
