You are implementing unit L1a of the Rust port of Felan. Work only in the git worktree /Users/milkoslavov/workspace/felan-ai/felan-rust (not in the sibling directory `felan`). Read rust/AGENTS.md, rust/RULES.md and rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in rust/DECISIONS.md, and the table "Units of the last stage" in rust/MAP.md.

Claim session task T-604EC5 first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: the crate rust/crates/felan-runtime, and only test code and test fixture scripts in rust/crates/felan-models-google and rust/crates/felan-ext-memory. Do not edit rust/Cargo.toml, rust/MAP.md, rust/DECISIONS.md, rust/INCOMPATIBILITIES.md, rust/AGENTS.md, any other crate, any tool, any recording (a recorded value is never changed to make a platform pass), or any TypeScript source under apps or packages. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <crate>` cargo commands for the three crates, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/l1a CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from rust/, as rust/AGENTS.md shows.
- Expected values come from running the original under Node 22. Keep the recording script and the recorded cases inside your scope so anyone can record again. Never write an expected value by hand and never edit a recording to make the port pass. The TypeScript workspace is built. Do not run pnpm install or pnpm build.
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

## Task: the Linux test failures
The Linux check (read rust/tools/linux-check/README.md and RESULTS.md first, section "Rust tests and arm64 release" and "Follow-up verification") built the workspace in a linux/arm64 container and ran every crate's tests. 757 passed and four crates failed. One is fixed in the image. Fix the other three, each at its cause:

1. `felan-runtime`, test `real_pty_io_unicode_ctrl_c_and_cwd_containment`. This is a difference of the port on Linux. For a shell started in a working directory that does not exist, the live TypeScript oracle on Linux returned the output `chdir(2) failed.: No such file or directory\r\n` and exit code 1. Rust returned exit code 1 and no output: `rust/crates/felan-runtime/src/terminal.rs` near line 115 completes an empty handle when the directory or the program is missing. Find what the original does on both platforms (packages/agent-core and node-pty: on macOS and on Linux the helper that starts the child differs) and make the Rust runtime produce what the original produces on each, without changing what macOS does today. The test compares with a live TypeScript oracle, so it tells you on both platforms.
2. `felan-models-google`, test `matrix::replay`. The recording holds the user agent of the recording machine (`darwin`), and both the original and the port send `linux` on Linux (`rust/crates/felan-models-google/src/http.rs` near line 198, pi-ai `dist/utils/identity.js` line 45). The port is right. Make the replay compare the platform part of the user agent against the running platform instead of the recorded one, and nothing else of the header. Do not change the recording.
3. `felan-ext-memory`, tests `recorded_processing_cases_match_live_typescript` and `recorded_coordinator_cases_match_live_typescript`. Both compare with a live TypeScript oracle whose fixture races: `processing-oracle.mjs` near line 395 starts a second run before it releases the first worker, and `coordinator-oracle.mjs` near line 439 waits only for the pending checkpoints to become empty while the original commits them (packages/ext-memory/src/local/coordinator.ts line 999) before it writes the run outcome (line 1007). Make each oracle wait for the fact it then reads. The oracle scripts are test fixtures in the crate's tests directory. A recorded expectation is not changed: if a recording turns out to hold a value that only the race produced, report it with the evidence and leave it.

Proof, on both platforms:
- macOS: `/opt/homebrew/bin/cargo test` for the three crates, and the two memory tests ten times in a row.
- Linux: the container image `felan-linux-check:rust1.100.0-node22.23.4` and the cargo volume `felan-linux-check-cargo` exist. Do not change rust/tools/linux-check. Read its run.sh to see how it copies the worktree from a read-only mount, installs and builds the TypeScript copy and runs `cargo test -p`, and run the same steps yourself for felan-runtime, felan-models-google, felan-ext-memory and felan-tools only, with two cargo build jobs, from a fresh copy of the worktree (other tasks are writing felan-tui and felan-models-classifiers in it: they are not your concern, do not build them). The memory tests five times in a row there. Remove your containers afterwards and keep the image and the volume.

Long container steps count against wall time, not turns: start them in the background and wait for them.

Acceptance: format and lint with warnings denied pass for the three crates, their tests pass on macOS and in the container as said above, no recording changed, and the report says for each of the three what the cause was and what you changed, with files and lines.
