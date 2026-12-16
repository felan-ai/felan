You are implementing unit VO2 of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-050 in docs/rust/DECISIONS.md, the section "The original leaves the branch, and the third sync" of migration/MAP.md, and the rows of migration/research/main-sync3-felan.md that your task names. That note is a source review of main's commits `92bcfcc8..4706dedd`: its TypeScript paths and line numbers are those of `original/`, which is at `4706dedd`, and its Rust line numbers are from before this round, so find the code again.

Do not use the session task tools: the task graph is full. Your final message is the report. Do not ask questions: pick the most reasonable option, continue, and list each assumption in the report.

## Rules that matter most here
- You own only: the new crate `crates/felan-voice-sessions`. Do not edit Cargo.toml, migration/MAP.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any other crate, any existing tool or recording, or anything under `original/`. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other units of the third sync work in this worktree at the same time, each in its own crates: the session protocol, the browser extension, the Codex extension, the daemon, the terminal client and the new voice crates. The other voice crates are written at the same time by other units against the traits of `felan-voice-protocol`.  If a build fails in a crate that is not yours, that unit is in the middle of an edit: wait two minutes and build again, up to five times, and do not edit the crate. Build with `--locked`.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <your crate>` cargo commands, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo2 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from the repository root, as crates/AGENTS.md shows.
- Export `FELAN_COMPARE_SLOT=7` in every shell that runs a comparison or `run.mjs`, so your runs do not collide with others. Then check each change with `node migration/tools/verify/run.mjs fast` and the comparisons it affects with `node migration/tools/verify/run.mjs affected`. Both use slot 7 and the output directory `/tmp/felan-verify-slot7`. Never use another slot, and never run the `full` or `perf` tier. See `migration/AGENTS.md` for fixed-port limits.
- Expected values come from running the original under Node 22. Keep the recording script and the recorded cases inside your scope so anyone can record again. Never write an expected value by hand and never edit a recording to make the port pass. The original is the built checkout `original/` at the commit in `migration/ORIGINAL`. Reach it by a relative path through `original/`, never edit it, and do not run pnpm.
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
7. Defects you found and fixed, in the Rust port, in the original or in a comparison tool, each with the symptom, how you found it, the cause, and the test or scenario that holds it now. The coordinating session copies them into migration/BUGS.md.

## Task: what Voice does with sessions: tools, questions, text and the watcher

Read `migration/research/voice.md` first (the sections "What it says about sessions", "Answering a question", the design row of `felan-voice-sessions`, and the inventory rows of `original/apps/felan/src/voice/sessions/`), then the crate `crates/felan-voice-protocol`, whose traits you implement, and `crates/felan-client`, whose session client the production adapter wraps.

1. Port the seven files of `original/apps/felan/src/voice/sessions/` (799 lines): the session tools a voice call can use, the framing of text for speech, the answers to `ask_user` questions, focus, and the watcher that polls sessions and reports updates, with child sessions left out of updates, the overview and `list_sessions` as `6f23318b` made them.
2. `SessionIo` is the seam: request, attach, detach and snapshot. The production adapter wraps `felan_client`'s session client. Tests script it as the original's fixture does (`original/apps/felan/test/voice/fixtures/sessions-client.ts`).
3. Record the cases of the original's tests (`original/apps/felan/test/voice/sessions-*.test.ts`) by running the original's functions against the scripted client with a recorder in the crate, and replay them in Rust: tools, the watcher with its 2,500 ms poll under a controlled clock, questions that went stale, the 30-minute framing, cleanup of attachments.
4. Text limits: keep UTF-16 slicing where the original slices a string and UTF-8 bytes where it measures a buffer.
5. No new third-party crate. Check with `fast`.
