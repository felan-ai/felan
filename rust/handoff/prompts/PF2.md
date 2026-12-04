You are implementing unit PF2 of the Rust port of Felan. Work only in the second git worktree /Users/milkoslavov/workspace/felan-ai/felan-rust-perf, on the branch `perf/rust-daemon` (ADR-034). Edit nothing in /Users/milkoslavov/workspace/felan-ai/felan-rust and nothing in the sibling directory `felan`. The second worktree has no node_modules and no built TypeScript: run the comparison tools from the main worktree (`cd /Users/milkoslavov/workspace/felan-ai/felan-rust && node rust/tools/...`) against the binary you built in the second worktree. Read rust/AGENTS.md, rust/RULES.md and rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032, ADR-033 and ADR-034 in rust/DECISIONS.md, and the table "Units of the last stage" in rust/MAP.md.

Claim session task T-E90DB0 first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: in the second worktree the core crates felan-daemon, felan-daemon-bin, felan-engine, felan-agent, felan-extension, felan-session, felan-store, felan-json, felan-ext-prewalk and felan-client, as far as the items below need them. Do not edit rust/Cargo.toml, rust/MAP.md, rust/DECISIONS.md, rust/INCOMPATIBILITIES.md, rust/AGENTS.md, any other crate, any tool, any recording, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- You are the only task in the second worktree, so `--workspace` cargo commands are fine there. Other tasks work in the main worktree: change nothing there, and never run two runs of the same comparison tool at once (check `ps` for `session-compare/run.mjs` and `perf-compare/run.mjs` first, wait if one is active).
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf2 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from /Users/milkoslavov/workspace/felan-ai/felan-rust-perf/rust, as rust/AGENTS.md shows.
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

## Task: the request and session path, faster with identical output
The user wants maximum performance. This unit changes nothing a client, a provider or a file can observe: every session recording must still match byte for byte. `rust/research/compat-vs-performance.md` is the audit this unit works from. Read its decision table and the sections "Stop copying an unchanged transcript or request history", "Write, count and fan out the same bytes", "Keep durable states, but do less work between them" and "Avoid copying a client snapshot or terminal text just to compare it". The streaming path is done (the first performance unit merged queued deltas, encoded a frame once and stopped copying the partial reply): read `git log -3 --stat` and its diff first so you build on it and do not redo it.

Measure first, on your own build, and keep the numbers: `node rust/tools/perf-compare/run.mjs --rust <release daemon> --out pf2-before` from the main worktree, and `rust/tools/perf-audit` (read its README). Then take the items in this order and measure after each one. Drop an item whose measured gain is within the noise and say so:
1. Shared history. The session view copies every transcript entry (`crates/felan-daemon/src/projection.rs`, `projection/live.rs`, `session_lifecycle.rs`), and the request path clones the conversation through the agent, the context hooks and the bridge (`crates/felan-agent/src/run.rs`, `crates/felan-engine/src/run.rs`, `bridge.rs`). Share immutable entries and take only the range a reader needs.
2. Prewalk and hook copies. `crates/felan-ext-prewalk/src/context.rs` makes a new handle for every kept message on every request, and `crates/felan-extension/src/runner.rs` and `hooks.rs` copy to reproduce Pi's object identity. Keep the distinction between editing a retained message and replacing it, without copying message bytes. A session without a context handler skips the wrapping.
3. Large sessions: reload, fork and attach of a 300-turn history are 12 to 24 percent slower than in TypeScript in the first comparison (`attach.long`, `fork.large`, `resume.large` in `rust/tools/perf-compare/first-run/report.md`). Find where the time goes with `sample` or the audit tool and remove it.
4. The JSON writer (`crates/felan-json`): write safe byte runs at once, count without allocating. The bytes stay exactly what JavaScript writes.
5. The attach budget and the client reducer's size check (`crates/felan-client/src/reducer.rs`, `client/driver.rs`): same limit and same resync decisions, without cloning and serializing the candidate.
6. Session create on the packaged host takes about 176 ms against 17 ms on the three-extension host. Find what the 26 extensions do at creation and whether any of it can be deferred or done once per daemon without changing what a client sees.

Not in this unit: threads per session, the 25 ms flush window, the wire format, the file formats, SQLite durability settings.

Proof, with your release daemon, from the main worktree, one command at a time: the session comparison on all eight hosts (`node rust/tools/session-compare/run.mjs compare --daemon-cmd <daemon>`, then with `FELAN_COMPARE_HOST=k4`, `k4-title`, `k7`, `k7b`, `k8`, `packaged`, `k9`), every one matching as before. Then `node rust/tools/perf-compare/run.mjs --rust <daemon> --out pf2-after` and `node rust/tools/perf-compare/compare.mjs` on the two reports. Read rust/tools/perf-compare/README.md on what the wall time of a single stream means. Three daemon tests need node_modules and cannot run in the second worktree (`recorded_sequences` in two test files, `typescript_history_cases`): name them as not run. Do not run the tmux comparison. The coordinating session runs them, the three tests and the tmux catalogs, before it merges your branch.

Commit nothing: the coordinating session commits on the branch after its own checks.

Acceptance: format, workspace lint with warnings denied and the workspace tests that can run pass in the second worktree, all session recordings match, and the report has a table per item: what changed, files, before and after for the workloads it affects, and the items you dropped with the measurement that says why.
