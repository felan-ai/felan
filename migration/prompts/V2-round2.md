You are implementing unit V2 of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in docs/rust/DECISIONS.md, and the table "Units of the last stage" in migration/MAP.md.

Claim session task T-415CE9 first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: the crates crates/felan-tui, felan-tui-view, felan-tui-forms, felan-tui-panels, felan-tui-dialogs and felan-tui-agents, and in crates/felan-cli the TUI start (src/tui.rs, `run_tui` in src/lib.rs). Do not edit Cargo.toml, migration/MAP.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any other crate (the six pi-tui library crates felan-tui-core, -input, -widgets, -editor, -markdown and -screen, felan-client and the daemon crates are read-only for you), any tool, any recording, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <crate>` cargo commands for your crates, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/v2 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from rust/, as migration/AGENTS.md shows.
- Expected values come from running the original under Node 22. Keep the recording script and the recorded cases inside your scope so anyone can record again. Never write an expected value by hand and never edit a recording to make the port pass. The TypeScript workspace is built. Do not run pnpm install or pnpm build.
- No access to real services, no real credentials, never read ~/.felan or a .env file. Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory, and never touch the production daemon.
- Runtime speed matters: no sleeps or polling to imitate JavaScript timing, no copies of large values per frame or per key.
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names. A README.md in your scope says how to record and how to check, in plain sentences.

## Budget and report
You have at most 100 assistant turns. Batch commands. By turn 86 stop starting new work: make your scope compile, pass format and lint, remove scratch directories you created under /tmp (keep your CARGO_TARGET_DIR), confirm no process you started is still running, and write the final report. A partial result with an exact report is better than running out of turns.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.

## Task: the terminal application, second round: make the screens equal
The first round is committed. `felan` starts the Rust TUI (`felan-tui`, 5,936 lines, with `run_tui` in felan-cli). Read crates/felan-tui/README.md and the commit message of `f335dd3b` first. The first round ran no tmux scenario, because another run held the comparison. The coordinating session ran one afterwards, the Rust client on the TypeScript daemon:

```
FAIL startup: first-launch match, startup text line 37: "────…────" vs ""
```

The first-launch screen is equal. On the ready screen the Rust client draws the editor one row lower than the original: the original has one more row under the editor (look at what `screen.ts` and the powerline footer put there when the footer is empty).

This round has one job: the tmux comparison is the proof (ADR-024), and you make its scenarios pass with the Rust client. Read migration/tools/tui-compare/README.md in full. Build `felan` and the daemon in release mode into your target directory and run from the worktree root:

```sh
export FELAN_TUI_RUST_CLIENT=/tmp/felan-rust-target/v2/release/felan
export FELAN_TUI_RUST_DAEMON=/tmp/felan-rust-target/v2/release/felan-daemon
node migration/tools/tui-compare/run.mjs --clients ts,rust --pair ts,ts --scenario startup
```

Order: `startup` first, until it passes. Then the default catalog (31 scenarios) with `--pair ts,ts`, the Rust client on the TypeScript daemon, so that every difference is the client's. Run the whole catalog once to get the list, then work through the failures one scenario at a time with `--scenario <name>`, the cheapest cause first: one fix often clears several scenarios. Then the same catalog with `--pair ts,rust`. If turns remain, the k4 catalog (`--host-config migration/session-cases/tui/host.k4.json`, 51 scenarios), same order. Read `timeline.a.txt` and `timeline.b.txt` and the checkpoint JSON of a failing scenario before changing code: they say which line differs and which side was still changing.

You own all six application crates this round, so fix a difference where its cause is. The recorded tests of each crate you touch must still pass, and no recording is edited: if a tmux scenario and a crate's recording disagree, the recording was taken from the original component and the fault is in how the application uses it. A cause in a crate you do not own (the pi-tui library crates, felan-client, the daemon) is reported with scenario, checkpoint, line, and file and line of the cause, not fixed. One known item to confirm on the way: the transcript must not leave a blank line for a custom message it does not render, and must render the background process completion message through felan-tui-panels' `completion_presentation()`.

Finish what the first round left partial where a scenario needs it: remote pairing, monitoring of a setup job after an unchanged read, the panels and settings that are not connected, and restart, which the original does by re-executing the process (see apps/felan/src/cli.ts and what the tmux scenarios `restart-*` expect).

The comparison uses the fixed directories /tmp/felan-tui-compare-a and -b. The coordinating session will not run it while you work, but check `ps` for `tui-compare/run.mjs` before every run anyway, wait if one is active, never remove directories you did not create, and never run two runs at once. A full catalog run takes several minutes: start it in the background and wait for it, do not poll in many turns. Do not run the session, command-line or ACP comparisons.

Speed matters here more than anywhere else, because this code runs on every key and every streamed delta: no rebuild of the transcript or the footer for a delta that changes neither, no blocking call on the terminal thread, no polling.

Acceptance: format, lint with warnings denied and tests pass for every crate you changed, and the report has a table of the default catalog for both pairs, per scenario: match, or the first differing checkpoint with its cause and where the fix belongs. Stop early enough to leave the tree compiling and to write that table: it is what the next round starts from.
