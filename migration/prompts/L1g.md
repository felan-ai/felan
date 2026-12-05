You are implementing unit L1g of the Rust port of Felan. Work only in the git worktree /Users/milkoslavov/workspace/felan-ai/felan-rust (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in docs/rust/DECISIONS.md, and the table "Units of the last stage" in migration/MAP.md.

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

## Task: the session comparison in the Linux container after the reorganization
The coordinating session ran `migration/tools/linux-check/run.sh all` from a clean clone of commit caa94de9 on 2026-12-05. The whole log is `/tmp/ra-out/l1g/linux-check-d83df174-parent.log` (3,779 lines, read it with grep, not whole). The Rust tests pass in the container: 715 passed, 0 failed. The command still exits 1 because of the session comparison. Per host, recorded / Rust matched / TypeScript matched / Linux pair matched: m1 37/36/37/36, k4 54/54/54/54, k4-title 2/2/2/2, k7 16/15/15/16, k7b 8/8/7/7 (one capture missing), k8 36/34/36/34, k9 7/7/7/7, packaged 11/9/9/11, k12 5/5/5/5, k16 6/6/0/3. On macOS both daemons match 182 of 182 on these hosts.

Read `migration/tools/linux-check/README.md` and `RESULTS.md`, `migration/session-cases/README.md`, migration/AGENTS.md ("Comparison scenarios") and the rows L1b, L1c, L1e and L1f of migration/MAP.md first. They say how earlier findings of this kind were closed: a value of the recording machine gets a verified normalization or a derived value, a race that both daemons share gets a gate on an event and a new recording, and a difference of the Rust daemon is reported.

The findings, each with its first difference:

1. `k16`, TypeScript daemon, 0 of 6: `server-frames.jsonl:3:17686 expected "...\"source\":\"/Users/milkoslavov/workspace/felan-ai/felan-rust/apps/felan/dist/providers/llama/", got "...\"source\":\"/work/apps/felan/dist/providers/llama/extension.js\""`. The recordings hold the absolute path of the checkout they were recorded in, and `normalize.mjs` treats the path only inside the declared difference `llama-command-source`, which applies to the Rust daemon. Note the 128-character cut in `llamaSources`. Make the comparison of the TypeScript daemon independent of where the checkout is.
2. `k16`, Linux pair, 3 of 6 differ: `llama-management-refused` and `llama-management-success` at `server-frames.jsonl:19:1`, `llama-refresh-failure` at `server-frames.jsonl:12:1`, each `expected "{...\"rev\":16 (or 11) ...", got ""`. One daemon publishes fewer frames in the container. The Rust daemon matched the macOS recordings 6 of 6 there. Find out which daemon, which frames and why.
3. `k7b`, TypeScript daemon, `catalog-refresh-agent-offline`: the step `host.setup.read` expects `result.state` `waiting` and got `running`. The capture was not saved, so the pair shows it as missing.
4. `k8`, Rust daemon, `codex-startup-memory` and `codex-startup-memory-tool`: `server-frames.jsonl:7:83 expected "rev":13 ... "type":"branch.updated", got "rev":13 ... "type":"message.completed"`. The TypeScript daemon matched both. Find out whether both orders can occur in the original (then gate the scenario and record again) or the Rust daemon orders these frames differently (then report the place in the Rust source with the evidence; do not edit crates).
5. `m1`, Rust daemon, `process-control`: `server-frames.jsonl:20:283 expected "<startedAt:2>", got "<startedAt:1>"`. Two processes start in the same millisecond in Rust and the token counts distinct values. L1c saw the same on `m1/shell`.
6. `k7`, both daemons, `codex-websocket-connect-timeout`: `transcripts/1.jsonl:6:939 expected "requestBytes":19632, got 19624`. The value follows the length of a path. `derived-fixture-values.mjs` already derives values of this kind (`fallbackRequestSizes`).
7. `packaged`, both daemons, `packaged-catalog` and `user-host-disabled-extension`: `server-frames.jsonl` holds `tokens 1883, percent 1.47109375` where the container gives `1871, 1.46171875`. L1e left this as known: the count depends on the length of the temporary path. Close it with a derived value if that can be verified, as for the request sizes. If not, say why.
8. On macOS, `k18`, TypeScript daemon, `subagent-max-depth` failed once in four runs under load: `transcripts/2.jsonl:10:427 expected "...\"timestamp\":\"<epoch-ms>\",\"durationMs\":\"<elapsed-ms>\",\"thinkingLevel\":\"off\"}}", got "...\"timestamp\":\"<epoch-ms>\",\"thinkingLevel\":\"off\"}}"`. Line 10 is the assistant message that ends with `stopReason: aborted`. The recording has `durationMs` there and the failing run did not. Find the race in the original and gate the scenario so the outcome is one or the other every time.

For each finding: reproduce it or explain it from the source, fix it in your scope, and prove the fix. A normalization or derived value is allowed only if it is verified against the fixture as the existing ones are, documented in `migration/session-cases/README.md`, printed by the tool and covered by a case in the tool's tests. It may not make any comparison on macOS weaker than it is now.

The hosts `k18`, `k19` and `k20` are not in the container's list. Add them if their `record.mjs compare` runs there without a change to the product. Host `k15` belongs to another unit, leave it out.

Checks at the end:
- `node --test` for the test files of `migration/tools/session-compare`.
- macOS, both daemons, every host: `STAGES="build tools session" CARGO_TARGET_DIR=/tmp/felan-rust-target/l1g FELAN_VERIFY_OUT=/tmp/felan-verify-l1g migration/tools/verify/run.sh`, then hosts `k18`, `k19` and `k20` (`FELAN_COMPARE_HOST=k18 node migration/tools/session-compare/run.mjs compare ...`, `node migration/session-cases/k19/record.mjs compare ...`, the same for `k20`). Another unit is editing the engine and the daemon in this worktree. If the build fails for that reason, use the prebuilt daemon `/tmp/ra-out/x13-bin/felan-daemon` (commit d83df174) with `--daemon-cmd` and say so.
- The container: `FELAN_LINUX_CHECK_DIRTY_REFERENCES=1 migration/tools/linux-check/run.sh compare`. It takes a snapshot of the worktree, which includes the other unit's uncommitted edits of the crates. If the Rust build fails there for that reason, report it and give the TypeScript counts. One invocation at a time, and it takes about half an hour, so plan for at most three.
- Add a dated section to `migration/tools/linux-check/RESULTS.md` with the counts before and after and the cause of every difference that remains.

Run one session comparison at a time on this machine. Before each one, check `ps` for a running `session-compare/run.mjs` or `session-cases/k*/record.mjs` and wait until it is gone: another unit runs them too.
