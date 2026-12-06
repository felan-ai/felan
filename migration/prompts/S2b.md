You are implementing unit S2b of the Rust port of Felan. Work only in the git worktree /Users/milkoslavov/workspace/felan-ai/felan-rust (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in docs/rust/DECISIONS.md, and the table "Units of the last stage" in migration/MAP.md.

Claim session task T-32A0BC first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: the recorded references under migration/cli-cases, migration/acp-cases and migration/app-cases; the recordings inside crates that carry the versions of the original (crates/felan-cli/recordings, crates/felan-client/recordings, crates/felan-acp/wire-cases.json) with their recorder scripts; a refresh option in migration/tools/cli-compare/run.mjs and migration/tools/acp-compare/run.mjs if they lack one; and the expectations about reference data in the test files of those two tools and at migration/tools/session-compare/compare.test.mjs:263 and :565. Do not edit Cargo.toml, migration/MAP.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any other crate, any existing tool or recording, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <your crate>` cargo commands, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/s2b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from the repository root, as crates/AGENTS.md shows.
- Expected values come from running the original under Node 22. Keep the recording script and the recorded cases inside your scope so anyone can record again. Never write an expected value by hand and never edit a recording to make the port pass. The TypeScript workspace is built. Do not run pnpm install or pnpm build.
- No access to real services, no real credentials, never read ~/.felan or a .env file. Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory, and never touch the production daemon.
- Runtime speed matters: no sleeps or polling to imitate JavaScript timing, no copies of large values per frame or per key.
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names. A README.md in your scope says how to record and how to check, in plain sentences.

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

## The sync with main
Main was merged into this worktree on 2026-12-06 (ADR-040 in docs/rust/DECISIONS.md). The TypeScript workspace is built from the merged tree: `@felan-ai/felan` 0.42.2, daemon 0.8.15, Pi 1.8.0. Pi 1.7.0, which the Rust crates copied, and 1.8.0 are both unpacked under /tmp/ra-out/sync/pi-1.7.0 and /tmp/ra-out/sync/pi-1.8.0. The session references were recorded again from the merged build (commit 13bb6fb9), and the Rust build reports the new versions. The Rust daemon does not match all of them yet: /tmp/ra-out/sync/baseline/<host>.log has its result per host before any port unit, once that run has finished.

Two checklists say what main changed and which Rust code copies it: migration/research/main-sync-felan.md (the ten commits) and migration/research/main-sync-pi.md (Pi 1.7.0 to 1.8.0). Your unit closes the rows named below. The checklists are a source review and nothing in them was run, so check each row against the TypeScript code before you port it, and follow the code where the two disagree.

Rules that differ from the common rules above:
- You may record an existing reference or case in your scope again when your change is the reason it differs, with its own recorder, from the merged TypeScript build, both runs agreeing. Name every such case in the report with the reason. Never record again to make a difference of the Rust build go away.
- New scenarios and cases are recorded from the merged TypeScript build into your scope. A recorder that keeps an existing reference needs the old one moved away first; keep a copy until the new one is written.
- The comparison tools use fixed directories. Before each run check `ps` for `session-compare/run.mjs`, `session-cases/k`, `cli-compare/run.mjs`, `acp-compare/run.mjs` and `tui-compare/run.mjs`, and wait while one is running. Select your own cases (`FELAN_COMPARE_ONLY`, `--only`, `--case`, `--scenario`) and never run a full catalog.
- Other units edit other files of the same crates at the same time. If a file you do not own fails to compile, do not touch it: wait a minute and try again, at most five times, then build from a copy of HEAD made with `git archive HEAD | tar -x -C <fresh /tmp dir>` with your changed files copied over it.
- The final report gets two more points. 7: defects you found and fixed in the Rust port, in the original or in a tool, each with symptom, how you found it, cause, and the test or scenario that holds it now. 8: every checklist row you closed, with the test or case that proves it, and every row you did not close, with the reason.

## Task: the command-line, ACP and application references from the merged build
The session references are done. Three other sets of recordings still come from the TypeScript build of the branch point (`@felan-ai/felan` 0.41.1, daemon 0.8.11, Pi 1.7.0):
- migration/cli-cases (101 cases) and migration/app-cases (56 cases), both checked by migration/tools/cli-compare. Read its README, all of it.
- migration/acp-cases (52 exchanges), checked by migration/tools/acp-compare. Read its README, all of it.
- Recordings inside crates: `grep -rln "0\.41\.1\|0\.8\.11" crates` names crates/felan-cli/recordings/arguments.json and diagnostics.json, crates/felan-client/recordings/frames.json and crates/felan-acp/wire-cases.json. Each crate's README says which script recorded them.

Record all of them again from the merged TypeScript build.

How:
1. Both `record` commands keep an existing reference and only compare against it. Find for each tool the smallest correct way to refresh every case: an option that records over an existing reference only after two TypeScript runs agree is the model (the session tool has `--refresh`, see migration/tools/session-compare/run.mjs). Keep each case's input definition. migration/app-cases came from an older recorder; find it (the README of cli-compare and `git log -- migration/app-cases` say where) and use it, or extend the current tool so these cases can be recorded again.
2. Before recording, save a copy of the old references under a fresh /tmp directory. After recording, classify every changed case by comparing old and new under the tool's own normalization, with the two version strings substituted in the old text. Report: cases unchanged apart from versions, and for every other case the first difference and the commit of main or the Pi change that explains it (migration/research/main-sync-felan.md and main-sync-pi.md list them). A case that changed for a reason you cannot tie to main is a finding: keep both recordings and report it.
3. A case that the TypeScript build itself does not reproduce twice is not recorded over. Report it with the difference between the two runs.
4. Then run `compare --client ts` (TypeScript client and daemon) on the full sets once: everything must match. Then run each tool once with the Rust client and the TypeScript daemon, and once with the Rust client and the Rust daemon, and save the lists of failing cases under /tmp/ra-out/sync/baseline as cli-ts.log, cli-rust.log, acp-ts.log and acp-rust.log. Build the Rust binaries for that yourself: `/opt/homebrew/bin/cargo build --release -p felan-cli -p felan-daemon-bin`. These failures are expected and are the work list of other units: do not fix them and do not change Rust code.
5. Three tests of the session tool fail on the merged tree, at migration/tools/session-compare/compare.test.mjs:263, :386 and :565. Find out what each asserts. Update the expectations at :263 and :565 if they describe reference data that was correctly recorded again. Leave :386 (the count of extensions in the host files) and report what the unit that adds Antigravity to the Rust host has to change.

Rules for this unit:
- These full runs are the one exception to "never run a full catalog": you own these three sets. Still check `ps` before each run and run one tool at a time. Another unit uses the session comparison meanwhile; do not run it.
- Do not change a scenario's input, a normalization rule, or what a comparison ignores. If a refresh needs more than an option that overwrites after two agreeing runs, report it before building it.
- Do not edit Rust source. The crates' recordings change, so tests of felan-cli, felan-client and felan-acp may fail where they assert the old versions through the recordings: run `/opt/homebrew/bin/cargo test -p felan-cli -p felan-client -p felan-acp` once at the end and report every failure with its cause. Do not fix them.

Acceptance: every reference of the three sets recorded from the merged build or reported with the reason; the TypeScript pair matches all of them; the classification of changed cases; the four baseline logs; `node --test` of the cli and acp tool tests passes; `git status` shows changes only in your scope.
