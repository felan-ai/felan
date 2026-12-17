You are implementing unit PF3q of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-050 in docs/rust/DECISIONS.md, the section "The original leaves the branch, and the third sync" of migration/MAP.md, and the rows of migration/research/main-sync3-felan.md that your task names. That note is a source review of main's commits `92bcfcc8..4706dedd`: its TypeScript paths and line numbers are those of `original/`, which is at `4706dedd`, and its Rust line numbers are from before this round, so find the code again.

Do not use the session task tools: the task graph is full. Your final message is the report. Do not ask questions: pick the most reasonable option, continue, and list each assumption in the report.

## Rules that matter most here
- You own the Rust source that your diagnosis leads to, in `crates/felan-daemon`, `crates/felan-acp` or `crates/felan-ext-ask-user`, and tests for it. Nothing else is being changed in `crates/` now. If the cause is in the two ACP cases and not in the product, you own their scenario and reference under `migration/acp-cases` (or where the ACP comparison keeps them).
- The daemon runs sessions on four threads by default since today (ADR-053). The release binaries of the head are `/tmp/felan-verify-g10/felan` and `/tmp/felan-verify-g10/felan-daemon`: reproduce with them before you build anything. `FELAN_DAEMON_THREADS=1` in the daemon's environment gives one thread; if the comparison tool does not pass the variable on, give it a two-line shell script as the daemon command that exports the variable and then runs the binary with `exec`.
- Load: this failure needs a loaded machine. You may run up to eight busy processes (`yes > /dev/null`) for at most three minutes at a time, only while a comparison of yours runs, started and stopped in the same shell command (a `trap` that kills them on exit). Check with `ps` afterwards that none is left.
- Build only if you change Rust: into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/s21 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, with `--locked` and only `-p <crate>`.
- Runtime speed matters: no sleeps or polling to settle an order. An order is made certain by what waits for what.
- The coordinating session runs the verification tiers. Do not run `node migration/tools/verify/run.mjs` in any tier, and never run a whole catalog or a whole workspace: run the single scenarios, cases and crates your task names. `migration/AGENTS.md` and the READMEs of `migration/tools/tui-compare` and `migration/tools/session-compare` say how to run one scenario or one case.
- Other work goes on in this machine and worktree at the same time: one other unit. Start every cargo command with `nice -n 15`, run one build at a time, and create load only as your rules allow.
- Export `FELAN_COMPARE_SLOT=7` in every shell that runs a comparison. Never use another slot. See `migration/AGENTS.md` for fixed-port limits: the host `k8` uses fixed ports, so run one comparison of that host at a time, and do not start one while `/tmp/felan-verify-locks/port-41081.lock` or `/tmp/felan-verify-locks/port-41082.lock` exists (the verification holds those ports then; it is a matter of a minute).
- Expected values come from running the original under Node 22.23.4. The original is the built checkout `original/` at the commit in `migration/ORIGINAL`. Never write an expected value by hand, never edit a recording to make the port pass, never edit `original/`, and do not run pnpm.
- No access to real services, no real credentials, never read ~/.felan or a .env file. Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory, and never touch the production daemon (two `daemon-host.js` processes of the sibling checkout `felan` are the user's: leave them).
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names.
- Do not commit, stash, reset or check out anything. Do not edit migration/MAP.md, migration/BUGS.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, Cargo.toml or anything under `original/`. If you need a change outside your scope, do not make it. Report it.

## Budget and report
You have 55 minutes and at most 70 assistant turns. Run `date` in your first command and note the time. Batch commands. At 46 minutes or at turn 60, whichever comes first, stop starting new work: make what you changed compile and pass format and lint, remove the scratch directories you created under /tmp (keep the build directory), confirm with `ps` that no process you started is still running, and write the final report. A cause that is found and proven with no fix is a good result: say exactly where it is. A unit that runs over its time is stopped and its work is set aside.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.
7. Defects you found and fixed, in the Rust port, in the original or in a comparison tool, each with the symptom, how you found it, the cause, and the test or scenario that holds it now. The coordinating session copies them into migration/BUGS.md.

## Task: two ACP cases of the Ask User form differ now and then on the Rust daemon under load

Read ADR-045 and ADR-053 (docs/rust/DECISIONS.md), the entries R-181, R-182, C-091 and C-094 of migration/BUGS.md (four differences of order that were settled today, two in the product and two in a recording), and the README of `migration/tools/acp-compare`.

In one run of the whole verification, at a load of 10, two of the 52 ACP cases differed with the Rust client and the Rust daemon (four threads), and matched in four runs alone afterwards and in three runs of the verification before:

- `ask-user-decline`: `daemon-frames.jsonl:7:97`, the client asks for the history at revision 22 where the reference has 20; and `exchange.jsonl:10:175`, the client sends an update of the tool call `tool_fixture` with its title, kind and input where the reference has the completed tool call. So two more updates of the session reached the client before the answer than in the reference, among them one more of the tool call.
- `cancel-while-form-open`: `exchange.jsonl:11:54`, a `session/update` with a `tool_call` where the reference has `$/cancel_request`.

In both a form of Ask User is open, and an update of the tool call arrives where the reference has none, or later than it has it.

1. Reproduce it under the load the rules allow: run the two cases in a loop (the README says how to run single cases; the verification's job is `acp-rust`) with the Rust daemon, 20 times, and count. Then the same with one thread, and the same on the original's daemon with the original's client. Report the three counts. If nothing differs in 20 loaded runs, raise the load to the limit once more, then stop and report that.
2. From a failing run, name the update that is extra or early: its type, its revision, and which code publishes it on each side (`original/apps/daemon/src/daemon` and `original/packages/ext-ask-user` for the original; the ACP bridge in `crates/felan-acp`).
3. Decide by what waits for what. If the daemon publishes the tool call's update and the form in an order the original fixes by construction and the Rust daemon leaves to two tasks or two threads, fix the order, with a test that names four threads and fails without the fix (the tests `pf3m_insights.rs` and `shutdown_questions.rs` show the pattern). If the original leaves the order open too and merely wins the race on a quiet machine, settle the two cases as C-091 did, and record them again from the original.
4. Show it: the two cases 20 times under the same load with four threads, 5 with one thread, 3 on the original, and the whole ACP comparison once on each daemon without load.
