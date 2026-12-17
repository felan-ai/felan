You are implementing unit PF3p of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-050 in docs/rust/DECISIONS.md, the section "The original leaves the branch, and the third sync" of migration/MAP.md, and the rows of migration/research/main-sync3-felan.md that your task names. That note is a source review of main's commits `92bcfcc8..4706dedd`: its TypeScript paths and line numbers are those of `original/`, which is at `4706dedd`, and its Rust line numbers are from before this round, so find the code again.

Do not use the session task tools: the task graph is full. Your final message is the report. Do not ask questions: pick the most reasonable option, continue, and list each assumption in the report.

## Rules that matter most here
- You own the Rust source that your diagnosis leads to, inside `crates/felan-daemon`, and tests for it. Nothing else is being changed in `crates/` now. You also own the scenario `execution-cancel-tree` of the host `k4` and its reference, if the task ends there.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/s21 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, with `--locked` and only `-p <crate>`. If a build fails in a file that is not yours, the other unit is in the middle of an edit: wait two minutes and build again, up to three times.
- The daemon runs sessions on four threads by default since today (ADR-053), which is where this fails. The release daemon of the head is `/tmp/felan-verify-g10/felan-daemon`: reproduce with it before you build anything. `FELAN_DAEMON_THREADS=1` in the daemon's environment gives one thread, where everything below passes. A comparison tool may not pass that variable on to the daemon: where you need one thread for a comparison, give the tool a two-line shell script as the daemon command that exports the variable and then runs the binary with `exec`.
- Runtime speed matters: no sleeps or polling to settle an order, no copies of large values per frame. An order is made certain by what waits for what.
- The coordinating session runs the verification tiers. Do not run `node migration/tools/verify/run.mjs` in any tier, and never run a whole catalog or a whole workspace: run the single scenarios, cases and crates your task names. `migration/AGENTS.md` and the READMEs of `migration/tools/tui-compare` and `migration/tools/session-compare` say how to run one scenario or one case.
- Other work goes on in this machine and worktree at the same time: one other unit. Start every cargo command with `nice -n 15`, run one build at a time, and never create load on purpose.
- Export `FELAN_COMPARE_SLOT=7` in every shell that runs a comparison. Never use another slot. See `migration/AGENTS.md` for fixed-port limits: the host `k8` uses fixed ports, so run one comparison of that host at a time, and do not start one while `/tmp/felan-verify-locks/port-41081.lock` or `/tmp/felan-verify-locks/port-41082.lock` exists (the verification holds those ports then; it is a matter of a minute).
- Expected values come from running the original under Node 22.23.4. The original is the built checkout `original/` at the commit in `migration/ORIGINAL`. Never write an expected value by hand, never edit a recording to make the port pass, never edit `original/`, and do not run pnpm.
- No access to real services, no real credentials, never read ~/.felan or a .env file. Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory, and never touch the production daemon (two `daemon-host.js` processes of the sibling checkout `felan` are the user's: leave them).
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names.
- Do not commit, stash, reset or check out anything. Do not edit migration/MAP.md, migration/BUGS.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, Cargo.toml or anything under `original/`. If you need a change outside your scope, do not make it. Report it.

## Budget and report
You have 50 minutes and at most 65 assistant turns. Run `date` in your first command and note the time. Batch commands. At 41 minutes or at turn 55, whichever comes first, stop starting new work: make what you changed compile and pass format and lint, remove the scratch directories you created under /tmp (keep the build directory), confirm with `ps` that no process you started is still running, and write the final report. A cause that is found and proven with no fix is a good result: say exactly where it is. A unit that runs over its time is stopped and its work is set aside.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.
7. Defects you found and fixed, in the Rust port, in the original or in a comparison tool, each with the symptom, how you found it, the cause, and the test or scenario that holds it now. The coordinating session copies them into migration/BUGS.md.

## Task: with four session threads two connections of one root session get their frames in another order, once in a few runs

Read ADR-045 and ADR-053 (docs/rust/DECISIONS.md), I-039 (migration/INCOMPATIBILITIES.md) and the entries R-181, R-182 and C-091 of migration/BUGS.md, which are the three defects of this kind that were settled today.

The recorded session case `execution-cancel-tree` of the host `k4` differed once on the Rust daemon in the whole verification, and matched in the run before, both with four threads (the default). The log is `/tmp/ra-out/r7/round-end/session-rust-k4.log`:

`server-frames.jsonl:29:16`: the reference has a frame of the connection `a` there, for the parent session, an `executions.changed` at revision 24, and the daemon sent a frame of the connection `child` first, an `execution` change of the child session at its revision 17.

The case has two connections, one attached to a root session and one to its child, and the recording keeps the frames of both in the order in which the recorder received them. A root and its children run on the same session thread (ADR-045), so their updates are made in one order; the frames then go to two sockets.

1. Reproduce: run the case 20 times with the daemon above (`FELAN_COMPARE_HOST=k4 FELAN_COMPARE_ONLY=execution-cancel-tree`) and count. Then 10 times with one thread (the rules say how). Report both counts.
2. Find where the order is lost: are the two updates committed in the original's order and then written to the two sockets in another, or committed in another order? Name the code on both sides (`original/apps/daemon/src/daemon` for the original).
3. Decide by what a client can observe. If the daemon commits the parent's and the child's updates in an order that differs from the original's, fix the order, with a test that names four threads. If the updates are committed in the same order and only the writes to two different sockets race, the protocol promises nothing between two connections: then settle the case, as C-091 did (a wait in the scenario for the frame that must come first, or whatever the session comparison offers for frames of different connections; read its README), record the reference again from the original, and say why no client depends on it.
4. Show it: 20 of 20 with four threads, 5 with one, 3 on the original's daemon, and the other cases of `k4` whose names contain `execution` once each with four threads.
