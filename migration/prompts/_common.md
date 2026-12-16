Preamble that every unit prompt starts with. Replace <worktree> (the absolute path of the port's worktree), @KEY@ (unit key), @TASK@ (session task id), @SCOPE@ (what the unit owns), @LOWER@ (the key in lower case, used for the cargo target directory), @TURNS@ (turn budget) and @STOP@ (turn budget minus 14). @SLOT@ is the comparison slot, 7 to 9, assigned by the coordinating session.

---

You are implementing unit @KEY@ of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in docs/rust/DECISIONS.md, and the table "Units of the last stage" in migration/MAP.md.

Claim session task @TASK@ first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: @SCOPE@. Do not edit Cargo.toml, migration/MAP.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any other crate, any existing tool or recording, or anything under `original/`. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <your crate>` cargo commands, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/@LOWER@ CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from the repository root, as crates/AGENTS.md shows.
- Export `FELAN_COMPARE_SLOT=@SLOT@` in every shell that runs a comparison or `run.mjs`, so your runs do not collide with others. Then check each change with `node migration/tools/verify/run.mjs fast` and the comparisons it affects with `node migration/tools/verify/run.mjs affected`. Both use slot @SLOT@ and the output directory `/tmp/felan-verify-slot@SLOT@`. Never use another slot, and never run the `full` or `perf` tier. See `migration/AGENTS.md` for fixed-port limits.
- Expected values come from running the original under Node 22. Keep the recording script and the recorded cases inside your scope so anyone can record again. Never write an expected value by hand and never edit a recording to make the port pass. The original is the built checkout `original/` at the commit in `migration/ORIGINAL`. Reach it by a relative path through `original/`, never edit it, and do not run pnpm.
- No access to real services, no real credentials, never read ~/.felan or a .env file. Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory, and never touch the production daemon.
- Runtime speed matters: no sleeps or polling to imitate JavaScript timing, no copies of large values per frame or per key.
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names. A README.md in your scope says how to record and how to check, in plain sentences.

## Budget and report
You have at most @TURNS@ assistant turns. Batch commands. By turn @STOP@ stop starting new work: make your scope compile, pass format and lint, remove scratch directories you created under /tmp (keep your CARGO_TARGET_DIR), confirm no process you started is still running, and write the final report. A partial result with an exact report is better than running out of turns.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.
7. Defects you found and fixed, in the Rust port, in the original or in a comparison tool, each with the symptom, how you found it, the cause, and the test or scenario that holds it now. The coordinating session copies them into migration/BUGS.md.

