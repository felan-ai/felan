You are implementing unit L1g (second pass) of the Rust port of Felan. Work only in the git worktree /Users/milkoslavov/workspace/felan-ai/felan-rust (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in docs/rust/DECISIONS.md, and the table "Units of the last stage" in migration/MAP.md.

Claim session task T-E45264 first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: `migration/tools/session-compare`, `migration/tools/linux-check`, and `migration/session-cases` except `k15/`, `scenarios-k15/`, `reference-k15/` and `host.k15.json`. Do not edit Cargo.toml, migration/MAP.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any crate (another unit is changing the engine and the daemon), any other tool, or any TypeScript source. A recording changes only by recording it again from the TypeScript daemon. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <your crate>` cargo commands, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/l1g CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from the repository root, as crates/AGENTS.md shows.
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

## Task: finish the Linux findings of the session comparison
An earlier subagent worked on this unit and ended with a partial result. Its edits are uncommitted in the worktree: 26 files under `migration/tools/session-compare`, `migration/tools/linux-check` and `migration/session-cases`, and the recordings of `k8/codex-startup-memory`, `k8/codex-startup-memory-tool` and `k18/subagent-max-depth`, recorded again. Read first: the notes of your session task, `git diff` of those three directories (in pieces, it is about 550 changed lines without the recordings), the new section "Session comparison after the reorganization, 2026-12-05" in `migration/tools/linux-check/RESULTS.md`, the first prompt `migration/prompts/L1g.md` (the eight findings and the rules for closing one), `migration/session-cases/README.md` and migration/AGENTS.md ("Comparison scenarios").

What the first pass did, by its own report, not yet checked by anyone else:
- `k16`: the llama.cpp command source is checked against the checkout and no longer depends on where the checkout is.
- `k7/codex-websocket-connect-timeout`: the request size is verified against the adjacent fallback request with fixture paths replaced.
- `packaged-catalog` and `user-host-disabled-extension`: the context estimate is recomputed from the transcript.
- `m1/process-control`: the two clock reads of one shell launch may share a millisecond.
- `k7b`: the setup scenarios sample `host.setup.read` until the worker reaches the expected state.
- `k8/codex-startup-memory` and `codex-startup-memory-tool`: the fixture holds the response headers until the preceding completion frame. Recorded again.
- `k18/subagent-max-depth`: the scenario answers the child's question and waits for its held request before cancelling. Recorded again.
- `k18`, `k19` and four cases of `k20` were added to the container's list.
- Its first container run after these changes: Rust 196 of 198, TypeScript 194 of 198, the Linux pair 193 of 198. It then changed `k8/mcp-oauth-denied`, a memory stop and the child cancellation, and did not run anything after that.

What is open, in this order. Write a note into your session task after each step.

1. Start a container run now, because it takes about half an hour and nothing has run on the tree as it is: `FELAN_LINUX_CHECK_DIRTY_REFERENCES=1 migration/tools/linux-check/run.sh compare > <your scratch dir>/linux-1.log 2>&1` in the background. One invocation at a time, at most three in total. It does not conflict with comparisons on macOS.
2. `k16`, the cases `llama-management-refused`, `llama-management-success` and `llama-refresh-failure`: in the container the TypeScript capture ends with a `catalog.updated` frame that the Rust capture does not have (the baseline log `/tmp/ra-out/l1g/linux-check-d83df174-parent.log` shows it as `server-frames.jsonl:19:1` and `:12:1`, `expected "{...rev 16 (or 11)...", got ""`). On macOS the Rust daemon matches the recordings 6 of 6. Find out which it is: (a) both daemons publish the frame and the capture ends before the Rust one arrives, or the TypeScript one arrives late on macOS, so the scenario lacks a gate; or (b) the Rust daemon does not publish it under some condition that holds in the container. Evidence to collect: whether the macOS recordings hold the frame, the frames of both daemons from the container run, and the code that publishes it in both (`apps/felan/src/providers/llama/`, the llama.cpp parts of `crates/felan-daemon/src`). For (a), gate the scenario on the frame and record it again from the TypeScript daemon. For (b), do not edit the crate. Report the place in the Rust source, the condition and the frames.
3. Every other difference of your container run: the cause, and the fix in your scope or the report, by the rules of the first prompt. The first pass left at least two cases on the Rust daemon and four on the TypeScript daemon open without naming them.
4. macOS. The coordinating session started a full run on the worktree as it was at 16:45 local time on 2026-12-05 (both daemons, every host, then `k18`, `k19`, `k20` and `k15`). You get its result as a message. Until that message arrives, or until 17:35, do not run a full macOS comparison yourself. Single hosts are fine, with the check below. After your own later changes, run the hosts you touched on both daemons, and at the end one full run: `STAGES="build tools session" CARGO_TARGET_DIR=/tmp/felan-rust-target/l1g FELAN_VERIFY_OUT=/tmp/felan-verify-l1g migration/tools/verify/run.sh`, then `FELAN_COMPARE_HOST=k18 node migration/tools/session-compare/run.mjs compare ...` and `node migration/session-cases/k19/record.mjs compare ...`, the same for `k20`, each with `--daemon ts` and `--daemon-cmd /tmp/felan-verify-l1g/felan-daemon`.
5. A scenario you record again must match in five rounds on each daemon on macOS, two of the five under a release build of an unrelated crate into a scratch target directory.
6. The last container run, with the counts per host for both daemons and the pair. Complete the section in `RESULTS.md` with the counts after the change and the cause of every difference that remains.

Not yours: `migration/session-cases/k15/`, `scenarios-k15/`, `reference-k15/` and `host.k15.json` (finished by another unit, waiting for the coordinating session's check), `migration/tools/cli-compare`, and every crate. `migration/session-cases/k15/record.mjs` imports `comparisonNormalizationRules` and `differences` from `normalize.mjs`, so keep both exports. If the tool's behaviour has to change in a way that the `k15` scenarios would notice (the step kinds `on`, `disconnect`, `release`, `releaseWorkspaceFile`, `waitForWorkspaceFile`, `waitForRequests`, `waitForMessages`, fixture tool scripts, `transcriptCount`), run `node migration/session-cases/k15/record.mjs compare --daemon ts` afterwards and report the result.

Run one session comparison at a time on macOS. Before each one, check `ps` for a running `session-compare/run.mjs` or `session-cases/k*/record.mjs` and wait until it is gone: the coordinating session runs them too.
