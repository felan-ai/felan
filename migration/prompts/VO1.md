You are implementing unit VO1 of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-050 in docs/rust/DECISIONS.md, the section "The original leaves the branch, and the third sync" of migration/MAP.md, and the rows of migration/research/main-sync3-felan.md that your task names. That note is a source review of main's commits `92bcfcc8..4706dedd`: its TypeScript paths and line numbers are those of `original/`, which is at `4706dedd`, and its Rust line numbers are from before this round, so find the code again.

Do not use the session task tools: the task graph is full. Your final message is the report. Do not ask questions: pick the most reasonable option, continue, and list each assumption in the report.

## Rules that matter most here
- You own only: the new crate `crates/felan-voice-protocol`. Do not edit Cargo.toml, migration/MAP.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any other crate, any existing tool or recording, or anything under `original/`. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other units of the third sync work in this worktree at the same time, each in its own crates: the session protocol, the browser extension, the Codex extension, the daemon, the terminal client and the new voice crates. If a build fails in a crate that is not yours, that unit is in the middle of an edit: wait two minutes and build again, up to five times, and do not edit the crate. Build with `--locked`.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <your crate>` cargo commands, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from the repository root, as crates/AGENTS.md shows.
- Export `FELAN_COMPARE_SLOT=6` in every shell that runs a comparison or `run.mjs`, so your runs do not collide with others. Then check each change with `node migration/tools/verify/run.mjs fast` and the comparisons it affects with `node migration/tools/verify/run.mjs affected`. Both use slot 6 and the output directory `/tmp/felan-verify-slot6`. Never use another slot, and never run the `full` or `perf` tier. See `migration/AGENTS.md` for fixed-port limits.
- Expected values come from running the original under Node 22. Keep the recording script and the recorded cases inside your scope so anyone can record again. Never write an expected value by hand and never edit a recording to make the port pass. The original is the built checkout `original/` at the commit in `migration/ORIGINAL`. Reach it by a relative path through `original/`, never edit it, and do not run pnpm.
- No access to real services, no real credentials, never read ~/.felan or a .env file. Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory, and never touch the production daemon.
- Runtime speed matters: no sleeps or polling to imitate JavaScript timing, no copies of large values per frame or per key.
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names. A README.md in your scope says how to record and how to check, in plain sentences.

## Budget and report
You have at most 80 assistant turns. Batch commands. By turn 66 stop starting new work: make your scope compile, pass format and lint, remove scratch directories you created under /tmp (keep your CARGO_TARGET_DIR), confirm no process you started is still running, and write the final report. A partial result with an exact report is better than running out of turns.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.
7. Defects you found and fixed, in the Rust port, in the original or in a comparison tool, each with the symptom, how you found it, the cause, and the test or scenario that holds it now. The coordinating session copies them into migration/BUGS.md.

## Task: the types, limits, control codec and traits of Felan Voice

Read `migration/research/voice.md` first: the sections "Process model", "External interfaces", "Proposed Rust design" and the rows of the inventory for `original/apps/felan/src/voice/contracts.ts` and `original/apps/felan/src/voice/control/protocol.ts`, and ADR-051 in docs/rust/DECISIONS.md. This crate is what four other units build on, so its public API is the product.

1. Port `contracts.ts` and `control/protocol.ts`: settings and their updates, commands, status, audio peer events, session summaries, transcript types, the limits, and the version-1 control frames with `decode_frame`, `encode_frame` and `validate_command`, with the original's error texts.
2. Define the traits that the engine uses and the other crates implement or script: the sessions, the broker (connect and route, with no token in its API), the audio peer, the media factory, the key monitor and the clock. Take the shapes from how `original/apps/felan/src/voice/engine/index.ts` and `main.ts` use them, and from the fakes of the original's tests (`original/apps/felan/test/voice/engine.test.ts:18-107`, `test/voice/fixtures/`), so that a Rust test can script each one the same way.
3. Keep the helper's private stdio protocol (`original/packages/voice/src/protocol.ts`) out of this crate. It belongs to the media crate.
4. Record every parser, limit, status and writer case from the original with a recorder in the crate (`tests/record.mjs` and its cases), and test the codec against them. No network, no audio, no daemon.
5. Depend only on what the workspace has (`felan-json`, `felan-protocol`, serde, tokio, async-trait, futures, thiserror). No new third-party crate.
6. End the report with the whole public API. Finish early: three units wait for it. If time runs short, the traits and the types come before the last recorded case.
