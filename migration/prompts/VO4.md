You are implementing unit VO4 of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-050 in docs/rust/DECISIONS.md, the section "The original leaves the branch, and the third sync" of migration/MAP.md, and the rows of migration/research/main-sync3-felan.md that your task names. That note is a source review of main's commits `92bcfcc8..4706dedd`: its TypeScript paths and line numbers are those of `original/`, which is at `4706dedd`, and its Rust line numbers are from before this round, so find the code again.

Do not use the session task tools: the task graph is full. Your final message is the report. Do not ask questions: pick the most reasonable option, continue, and list each assumption in the report.

## Rules that matter most here
- You own only: the new crate `crates/felan-voice-engine`. Do not edit Cargo.toml, migration/MAP.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any other crate, any existing tool or recording, or anything under `original/`. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other units of the third sync work in this worktree at the same time, each in its own crates: the session protocol, the browser extension, the Codex extension, the daemon, the terminal client and the new voice crates. The other voice crates are written at the same time by other units against the traits of `felan-voice-protocol`.  If a build fails in a crate that is not yours, that unit is in the middle of an edit: wait two minutes and build again, up to five times, and do not edit the crate. Build with `--locked`.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <your crate>` cargo commands, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo4 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from the repository root, as crates/AGENTS.md shows.
- Export `FELAN_COMPARE_SLOT=9` in every shell that runs a comparison or `run.mjs`, so your runs do not collide with others. Then check each change with `node migration/tools/verify/run.mjs fast` and the comparisons it affects with `node migration/tools/verify/run.mjs affected`. Both use slot 9 and the output directory `/tmp/felan-verify-slot9`. Never use another slot, and never run the `full` or `perf` tier. See `migration/AGENTS.md` for fixed-port limits.
- Expected values come from running the original under Node 22. Keep the recording script and the recorded cases inside your scope so anyone can record again. Never write an expected value by hand and never edit a recording to make the port pass. The original is the built checkout `original/` at the commit in `migration/ORIGINAL`. Reach it by a relative path through `original/`, never edit it, and do not run pnpm.
- No access to real services, no real credentials, never read ~/.felan or a .env file. Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory, and never touch the production daemon.
- Runtime speed matters: no sleeps or polling to imitate JavaScript timing, no copies of large values per frame or per key.
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names. A README.md in your scope says how to record and how to check, in plain sentences.

## Budget and report
You have at most 120 assistant turns. Batch commands. By turn 106 stop starting new work: make your scope compile, pass format and lint, remove scratch directories you created under /tmp (keep your CARGO_TARGET_DIR), confirm no process you started is still running, and write the final report. A partial result with an exact report is better than running out of turns.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.
7. Defects you found and fixed, in the Rust port, in the original or in a comparison tool, each with the symptom, how you found it, the cause, and the test or scenario that holds it now. The coordinating session copies them into migration/BUGS.md.

## Task: the call state machine of Voice

Read `migration/research/voice.md` first (the sections "Starting, talking and stopping", "What it says about sessions", "Speech signaling and routing", the design row of `felan-voice-engine`, "Existing original test seams", and the inventory rows of `original/apps/felan/src/voice/engine/`), then the crate `crates/felan-voice-protocol`, whose traits you use.

1. Port the nine files of `original/apps/felan/src/voice/engine/` (1,385 lines): the engine, gestures of the voice key, captions, the conversation and its history, delegation to the text router with its queue, steps and timeouts, the instructions, and speech updates with the two delivery times (`immediate` and `after-you-speak`) and the language setting.
2. The engine takes its sessions, broker, media factory, key monitor and clock as the traits of `felan-voice-protocol` and knows no production implementation. One task processes events, queues are bounded, and every attempt carries a generation so that a late answer of an earlier attempt is dropped, as the original does with its stale microphone generations and speaker epochs.
3. Record the cases of the original's tests by running the original's engine against scripted fakes with a recorder in the crate: `original/apps/felan/test/voice/engine.test.ts`, `engine-gesture.test.ts`, `conversation.test.ts` and the others that the inventory lists for the engine. A case is a script of key, window, call and settings commands, provider data events, playback events and broker replies with explicit barriers, and the ordered log of effects: mute, suppress, close, broker parameters, session calls, status, captions. Replay them in Rust under a controlled clock. The fake audio peer of `engine.test.ts:18-107` is the model for the scripted peer.
4. Timers: use the injected clock for deadlines. Do not sleep to imitate JavaScript timing.
5. No new third-party crate. Check with `fast`.
