You are implementing unit PF7b of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: `crates/felan-store/src` and `crates/felan-store/tests`, and `migration/research/pf7` for the numbers. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any manifest, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- One other unit works in this worktree at the same time, in `crates/felan-daemon` and `crates/felan-daemon-bin`. It does not touch `crates/felan-store`, and you do not touch its crates. Because its files can be in the middle of an edit, build the release daemon you measure from an export and not from the worktree: `git archive HEAD | tar -x -C <scratch>/source`, copy your `crates/felan-store` over the export, and build there with `cargo build --locked --release -p felan-daemon-bin` (the README of `migration/tools/perf-compare/memory` shows the form). Unit tests of your crate run in the worktree with `-p felan-store`. Build with `--locked`. Every HTTP client is built through the crate `felan-tls`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf7b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
- Expected values come from running the original under Node 22. Never write an expected value by hand. The TypeScript workspace is built. Do not run pnpm install or pnpm build.
- The user's real data is off limits to you. Never read, list, copy or open `~/.felan`, `~/.felan-rust-trial`, a `.env` file, or any directory whose name starts with `felan-store-copy` under /tmp or /private/tmp (the coordinating session keeps a copy of the user's real store there). No real services and no real credentials.
- Never signal, stop or restart a process you did not start. These run on this machine and are not yours: the production daemons (`node <...>/felan/apps/felan/dist/daemon-host.js {"kind":"production"...`), the user's trial daemon (`~/.local/libexec/felan-rs/felan --internal-daemon {"kind":"trial","directory":"<home>/.felan-rust-trial"}`) with its clients, and the tmux servers and daemons of other runs.
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names. A README.md in a new directory says how to run and how to check, in plain sentences.
- A tracked file must not name the home directory or this machine. `git grep -l -e "$HOME" -e "$(scutil --get LocalHostName)" -e "Mac\.localdomain" -- .` must still list exactly ten files, and new untracked files must not name them either.
- Do not ask questions. Where something is open, pick the most reasonable option yourself, keep going, and name each assumption in the task result.
- You may add and change tests in your scope when the change requires it, also tests that encode the old behavior. Name each changed test and the reason in the task result.
- The comparison tools use fixed directories and their timing suffers under load. Before a run of one of them check `ps` for `session-compare/run.mjs`, `cli-compare/run.mjs`, `acp-compare/run.mjs`, `tui-compare/run.mjs`, `verify/run.sh` and `linux-check/run.sh`, and wait while one is running.

## Budget and report
You have at most 70 assistant turns. Batch commands. By turn 56 stop starting new work: make your scope compile, pass format and lint, remove scratch directories you created under /tmp (keep your CARGO_TARGET_DIR), confirm no process you started is still running, and write the final report. A partial result with an exact report is better than running out of turns.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.
7. Defects you found and fixed, in the Rust port, in the original or in a comparison tool, each with the symptom, how you found it, the cause, and the test or scenario that holds it now. The coordinating session copies them into migration/BUGS.md.



## What you may not touch, and how to leave
A run of the store check (`migration/tools/store-copy`) on a copy of the user's real store is going on in Docker and takes hours. Do not use Docker at all in this unit: no `docker run`, no store check, no Linux check. Never read, list or mount a Docker volume whose name starts with `felan-store-copy-`, never read a directory under /tmp or /private/tmp whose name starts with `felan-store-copy`, and do not start the store check while a container named `felan-store-copy-*` exists.
Put a time limit around every test and comparison command. Start nothing in the background that outlives your last turn: an earlier unit left containers and a benchmark running after its report. Never start a queue or a script that runs on after the command that started it returns: four earlier units left one running. The comparison tools share one slot: when it is taken, wait for it, up to 20 minutes, and do not report a check as not run because the slot was taken once. By turn 54 stop starting work, and before your final message check `ps` and `docker ps` for what you started, stop it, and remove your scratch directories under /tmp (keep your Cargo target directory).

## Task: the control store holds more for every session that was opened since its indexes came

Unit PF7b of `migration/MAP.md`. Read first: ADR-046 in `docs/rust/DECISIONS.md`, the row PF7 of `migration/MAP.md`, `migration/research/pf7/README.md`, `crates/felan-store/src/indexed.rs`, `src/ordered.rs`, `src/store.rs`, `src/rows.rs`, `src/mutations.rs`, and the section "Run the fast root sweep" in `migration/tools/perf-compare/memory/README.md`.

What was found. The unit PF7 (`c10e0f9a`) gave the control store ordered indexes, reverse references, expiry indexes and an undo log, and a commit now costs what it changed. Its gate ran the fast sweep of the memory tool (400 root sessions of real sizes, each attached, paged through history and tree, detached, with the daemon's resident memory sampled after each) on the release build before and after. Resident memory in MiB after session n, one daemon thread:

| n | before PF7 | after PF7 |
| --- | --- | --- |
| 1 | 148 | 146 |
| 101 | 196 | 217 |
| 201 | 213 | 232 |
| 301 | 226 | 283 |
| 400 | 247 | 323 |

The sample before any session is opened (`listed`) did not rise: 70 MiB before, 64 after. Between session 100 and session 400 the daemon grows by 0.17 MiB for each opened session before PF7 and by 0.35 MiB after. With four threads the numbers are the same within 6 MiB. The sample 90 seconds after the sweep is 231 before and 268 after, the replay of the first fifty 246 and 281. The sweep itself is a tenth faster after PF7 (62 ms for a session against 72), so more sessions can be loaded at one moment, but the bound of eight sessions without a client (ADR-043) holds in both. The suspicion is that the store keeps more bytes for every row a session writes when it is opened (its projection rows, perhaps its session row with a ceiling), or keeps something twice: look at what `Ordered` holds for each row (the id as key and again in the order), at the reverse-reference and expiry indexes, at what `rows.rs` remembers of what is stored, at whether a row is shared by reference count between the state and that memory as it was before PF7 or copied deeply now, and at capacity that an undo log or an index keeps after a large commit. It is a suspicion, not a finding: measure first. The release builds of the gate are still on this machine and are not yours to change: `/tmp/felan-verify-k48/felan-daemon` (before) and `/tmp/felan-verify-pf7/felan-daemon` (after).

1. Measure in the crate, without a daemon. A test of `felan-store` that is ignored by default, like `control_commit_benchmark`, with a counting global allocator in the test binary: the live bytes of a store after it is opened with the benchmark's large shape (3,000 sessions, 35,000 projection rows, 1,300 resources, 500 requests, 20 interactions), by table where you can separate it, and the live bytes added by one more opened session, which is the commits a daemon makes when a client attaches to a stored session, pages it and detaches. Take those commits from the daemon, do not guess them: run the release daemon on the sweep's fixture with a handful of sessions and read which rows of which sizes the control database has for an opened session and for one that was never opened (the memory tool keeps its scratch directory when you ask it to; its README and `run.mjs` say how). Run the same test on the representation before PF7 in a scratch checkout of `97d1dbef` outside the worktree (copy the test there), so the report has bytes for a row before and after, and bytes for a row against the length of its JSON text.
2. Name what holds the extra bytes, with the file and the line, and remove it without giving the commit cost back. After your change the medians of `control_commit_benchmark` for the store of 3,000 sessions stay within a tenth of the rows `indexed` in `migration/research/pf7/commit-benchmark.csv` (run the benchmark three times and take the middle run; the machine is busy), and the differential test `indexed_commits_match_full_persist` passes unchanged. If the extra bytes are not the store's (the sweep being faster, the allocator keeping pages of a higher peak), show it with a number: the live bytes of the store from your test, and the sweep run on the build after PF7 with the driver slowed to the pace of the build before, or whatever separates the two.
3. Write down what the whole store costs at rest in the large shape: live bytes in total and for each table, before PF7, after PF7 and after your change, and the JSON text length of the same rows. If the tree of JSON values costs several times the text, say what a compact form of a row that is rarely read (a projection row of a session that is not loaded) would save, from a measurement in the test and not from an estimate. Do not build that form in this unit: it is a decision for the coordinating session.
4. The numbers go into `migration/research/pf7/README.md` under a heading of their own, in plain sentences, with the commands.

## Proof
- Format, lint with `-D warnings`, the tests of `felan-store` with and without the feature `migration`, with counts, and the differential test's line with its counts.
- The benchmark's medians for the large store, before your change and after, next to the CSV's.
- The fast sweep, one daemon thread, on the release build from your export, twice: `node migration/tools/perf-compare/memory/run.mjs --engine rust --fast-sweep --rust <daemon> --output <file>`, each under a time limit of 15 minutes. Report the four samples and the resident memory after sessions 101, 201, 301 and 400 from the log lines of pass 1. The aim: the growth between session 100 and session 400 is back at 0.17 MiB for a session or under it, or the report says with numbers why it cannot be. Run the sweep only when no other `perf-compare/memory/run.mjs` and no comparison runner is running, and never two at once.
- The session recordings of the host `m1` on that release build: `node migration/tools/session-compare/run.mjs compare --daemon-cmd <daemon>` as `migration/tools/verify/run.sh` runs it, all 42 matching.
- `git status --short` shows `crates/felan-store` and `migration/research/pf7` only, apart from the other unit's files, and `git diff --stat -- crates/felan-store` at the end of the report.
