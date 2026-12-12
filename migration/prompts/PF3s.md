You are implementing unit PF3s of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: `migration/tools/perf-compare/stress.mjs`, a test for it beside the tool's tests, and the paragraph of `migration/tools/perf-compare/README.md` that describes it. You change no crate and no other tool. You build nothing: the daemon under test is the release build `/tmp/felan-verify-pf3d/felan-daemon`, and the original is the built TypeScript workspace, started the way `migration/tools/perf-compare/daemon.mjs` starts it. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- One other unit runs at the same time: PF3e changes `crates/felan-daemon` and builds into its own target directory. It does not edit your files, and you do not use its builds: only the binary named in your scope.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf3s CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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


## Task: a stress run that proves something

Unit PF3s of `migration/MAP.md`. Read first: ADR-045 in `docs/rust/DECISIONS.md`, the section on the stress run in `migration/research/pf3-prototype.md`, and `migration/tools/perf-compare/stress.mjs` with the modules it imports.

The tool drives 32 root sessions at once, each through a prompt, a tool call, a child session, a close, a reopening and a deletion, for up to 20 rounds, against a Rust daemon with 1 or 8 threads (`FELAN_DAEMON_THREADS`). It came with a prototype and has two defects that make its result worthless.

It reports a "backward revision" for every child session, 320 in 10 rounds, with one thread exactly as with eight. The frames are right and the check is wrong: a revision that was never stored (the original's `advanceTransientRevision`, used for `executions.changed` among others) is gone when a session is closed and reopened, in both daemons, so the first frames after a reopening carry lower revisions than the last before the close. The check has to start again at each attach snapshot, from the snapshot's revision.

And it has no reference: it compares a session's final history between one thread and eight, and never with the original.

1. Repair the revision check. Inside one attachment a revision never repeats and never goes back, and the first frame after a snapshot continues from the snapshot's revision. Write down the rule you check and where the original gives it (file and line of `apps/daemon/src/daemon`).
2. Run the original as the reference. The same script, against the TypeScript daemon. Say what has to be normalized between the three runs (ids, times) and normalize nothing else.
3. Compare, for every root and child of every round: the final history of the session, and the order of the frames of each attachment by kind. The count of text frames is not compared: the daemons merge text differently. Report each difference between the original and the Rust daemon with one thread, and each between one thread and eight, with the round, the root and the first differing position.
4. A round that does not finish in its time limit is a failure with its evidence: a `sample` of the daemon, the state of each root, and the daemon's log. The tool must not report a time limit of the caller as a failure of the daemon: give it a limit of its own for a round and for the whole run, and let it be resumed (`--start-round`).
5. Run it: 20 rounds against the original, against the Rust daemon with one thread and with eight. The machine is busy; a round takes about 3 to 6 seconds. Give the counts and every difference. A difference with eight threads that one thread does not have is the finding this unit exists for: give it with everything needed to reproduce it, and do not try to fix the daemon.
6. A test of the checker itself beside the tool's tests, with a planted backward revision inside one attachment (reported) and a reopening (not reported). Update the README's paragraph.

## Proof
- `node --test` for the tool's tests, with counts.
- The three runs of step 5 with their counts, and the path of each output file under `migration/tools/perf-compare/results/` (git ignores that directory).
- `git status --short` shows your files only.
