You are implementing unit L1e of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in docs/rust/DECISIONS.md, and the table "Units of the last stage" in migration/MAP.md.

Claim session task T-DF610A first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: the core crates felan-daemon, felan-daemon-bin and felan-engine, the scenario files and recordings under migration/session-cases of the cases named below (a recording is replaced only by recording it again from the TypeScript daemon), migration/tools/session-compare (a gate that a scenario needs, or a comparison rule for a value that depends on the platform), and migration/tools/linux-check/RESULTS.md. Do not edit Cargo.toml, migration/MAP.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any other crate, any other tool, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. You are the only task in this worktree right now. Still use `-p <crate>` cargo commands for your crates, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/l1e CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from rust/, as migration/AGENTS.md shows.
- Expected values come from running the original under Node 22. Keep the recording script and the recorded cases inside your scope so anyone can record again. Never write an expected value by hand and never edit a recording to make the port pass. A recording changes only when its scenario changed and the recorder wrote it from the TypeScript daemon (`record --daemon ts --refresh`, see migration/tools/session-compare/README.md). The TypeScript workspace is built. Do not run pnpm install or pnpm build.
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

## Task: the last session cases that differ on Linux
The session comparison (read migration/session-cases/README.md and migration/tools/session-compare/README.md first, all of both) is the gate of every daemon change. On this Mac both daemons match all 168 recordings on nine hosts. The unit before you (commit `7bdd90eb`, read its message) removed a projection flush that only the Rust daemon had and gated sixteen scenarios on events. After it, in the linux/arm64 container (`migration/tools/linux-check`, read its README.md and RESULTS.md), the Rust daemon matched 152 of 165 macOS recordings, the TypeScript daemon 153, and the two Linux daemons agreed with each other on 161. Three scenarios were added since (`k7b/catalog-refresh-*`) and have never run on Linux. That unit reported what is left, and did not look into it:

1. `m1/shell`: the Linux pair differs because two start timestamps coincide in the Rust daemon where they differ in the TypeScript daemon.
2. `k4/acp-strict-child`: the Linux pair differs. Cause unknown.
3. `k7/provider-switch`: the Linux pair differs. Cause unknown.
4. A browser memory-status race in `k8/browser-authorize-always`. The scenario was gated on macOS afterwards and that gate has not run on Linux.
5. Both Linux daemons emit a Chrome warning that differs from the macOS recording. That is a platform value in a recording, not a difference between the daemons.
6. The other cases where both Linux daemons differ from the macOS recording in the same way (about ten). Each is a platform value or a race that both share.

Start with one Linux run to get today's list, because the numbers above are from before the last commits: `migration/tools/linux-check/run.sh compare` (the worktree is clean, so no dirty-reference flag is needed). It runs all nine hosts for both daemons in the container from a copy of the worktree, prints counts and the first difference of each failing case, and the `Linux pair` counts. It takes long and uses all CPUs of the Docker VM: start it in the background, wait for it in one sleeping command, and run nothing else beside it.

Then, for each case that differs:
- If the two Linux daemons differ from each other, find the cause in both daemons with files and lines, and say which it is: (a) the Rust daemon does something the original cannot do, or decides something at another point (fix it in Rust, and all 168 macOS recordings must still match), (b) both daemons race and the scenario does not put the event on a known side (gate the scenario and record it again from the TypeScript daemon on macOS, as the unit before you did), or (c) something else, explained. For `m1/shell`, the question is where each daemon takes the two timestamps and whether the Rust daemon reads the clock once where the original reads it twice, or the other way round. A fix must not add a clock read or a wait to a hot path without a reason you can state.
- If both Linux daemons differ from the macOS recording in the same way, it is a platform value. Decide between a comparison rule in migration/tools/session-compare that replaces the value with a token on both sides (as the host name rule does, see how the README describes it), and leaving it and listing it. A rule must be narrow: it names the field and the reason, has a test in the tool's test file, and must not hide a difference between the daemons. Do not record Linux recordings and do not add a second set of references.

Proof:
- macOS: every host on both daemons, one command at a time (`--daemon-cmd <your release daemon>` and `--daemon ts`, `k12` with `FELAN_COMPARE_ONLY`, see migration/session-cases/k12/README.md). Both match all 168.
- Linux: a final `migration/tools/linux-check/run.sh compare` (with `FELAN_LINUX_CHECK_DIRTY_REFERENCES=1` if you changed a recording). The two Linux daemons agree on every scenario and both match every recording, or the report lists each remaining case with the first difference and its cause. Write the counts and the remaining cases into migration/tools/linux-check/RESULTS.md as a new section at the end, with the commit the run started from. Do not rewrite the older sections.
- Each scenario you changed: five times in a row on both daemons on macOS while a release build loads the machine (`cargo build --release -p felan-cli` into a scratch target directory, removed afterwards).
The comparison uses a fixed /tmp directory per host: check `ps` for `session-compare/run.mjs` before each run and never run two at once on this machine. Do not run the tmux, command-line, ACP or performance comparisons. Do not attach a debugger or any tool that asks for privileges to any process (developer mode is disabled on this machine and it raises a password dialog on the user's screen). A daemon that could not open its store stays alive in the blocked state and refuses a drain, as the original does: end such a daemon of your own with SIGKILL, by its exact pid, and never a process you did not start.

Performance: a fix must not add a wait to the streaming path. If the only way to match the original is to hold a change back or to do more work per frame, report the trade and stop instead of slowing the daemon down on your own: the user prefers speed where the difference is harmless.

Acceptance: the proof points above, format, lint with warnings denied and tests pass for every crate you changed, `node --test` passes for every test file under migration/tools/session-compare, and the report has, for each case, which of (a), (b), (c) or platform value it was, with the evidence, and what was changed.
