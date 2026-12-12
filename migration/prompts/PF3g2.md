You are implementing unit PF3g2 of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-039 in docs/rust/DECISIONS.md.

This unit has no session task, because the task list is full. Your final message is the record.

## Rules that matter most here
- You own only: every crate `crates/felan-ext-*` except `felan-ext-memory`, `felan-ext-codebase-memory` and `felan-ext-tasks`: their `src` and `tests`, no manifest except a dev-dependency a test needs that is already in the workspace. Also the new file `migration/research/pf3-extensions.md`. Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.
- Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory.
- Two other units work in this worktree at the same time: one in `crates/felan-daemon`, which builds the daemon binary and so compiles your crates many times, and one in `crates/felan-ext-memory`, `crates/felan-ext-codebase-memory` and `crates/felan-ext-tasks`. Keep every save of a file compiling: after each edit run `cargo check -p <the crate>` at once, and never leave a crate broken between two commands. Use only `-p <one crate>` cargo commands, never `--workspace`, and do not build the daemon binary. Build with `--locked`. Every HTTP client is built through the crate `felan-tls`. Build with `--locked`. Every HTTP client is built through the crate `felan-tls`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf3g2 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, as crates/AGENTS.md shows.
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
You have at most 100 assistant turns. Batch commands. By turn 86 stop starting new work: make your scope compile, pass format and lint, remove scratch directories you created under /tmp (keep your CARGO_TARGET_DIR), confirm no process you started is still running, and write the final report. A partial result with an exact report is better than running out of turns.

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
Put a time limit around every test and comparison command. Start nothing in the background that outlives your last turn: an earlier unit left containers and a benchmark running after its report. Never start a queue or a script that runs on after the command that started it returns: four earlier units left one running. The comparison tools share one slot: when it is taken, wait for it, up to 20 minutes, and do not report a check as not run because the slot was taken once. By turn 80 stop starting work, and before your final message check `ps` and `docker ps` for what you started, stop it, and remove your scratch directories under /tmp (keep your Cargo target directory).


## Task: what the other extensions keep for the process, with several session threads

Unit PF3g2 of `migration/MAP.md` (the row PF3g). Read first: ADR-045 in `docs/rust/DECISIONS.md`, and in `migration/research/pf3-inventory.md` the table "Extensions with shared effects or ongoing work" and the rows "Shared runtime captures" and "Timers" of section 3. `/fusion` is deferred by the user: read `felan-ext-fusion`, list what you find, and change nothing there.

Background for this unit. ADR-045 in `docs/rust/DECISIONS.md`: with `FELAN_DAEMON_THREADS=N` and N above 1 the daemon runs each root session with all of its descendants on one of N worker threads, each with a current-thread Tokio runtime of its own, and the main thread keeps a runtime for the sockets, admission and the process's own work. Without the variable there is one thread and one runtime, and that path must stay exactly what it is: the same order of steps, the same frames, because 210 recordings of the original fix it. Until this stage every extension ran on one runtime. Now state that an extension keeps for the process is reached from several OS threads and several runtimes at once, by sessions of different roots that run in parallel. What to know about Tokio here: its channels, locks and watches work across runtimes; `tokio::spawn` runs the task on the runtime of the caller, which is the worker of whichever session called; a task or a timer of a runtime runs only while that runtime's thread turns; a `Handle` kept in a cache points to one runtime; and a callback that touches a session from another thread than the session's own runs in parallel with that session's code.

The inventory read these and tested none of them:
- Background jobs (`felan-ext-background-bash`): launch slots with a watch for the process, the retention state, the token of the process instance and the locks of the store (`src/launches.rs` near 7 to 29, `src/retention.rs` near 29 to 66, `src/store.rs` near 22 and 200 to 213). Guards that are held across file I/O. Two roots with the same storage path are now on two threads.
- MCP (`felan-ext-mcp`): the activation of a server behind a synchronous control and a Tokio lock for the transition, fields of a transport in `OnceLock`, OAuth with the active authentications behind a synchronous lock and Tokio locks keyed for the process and held across awaits (`src/lib.rs` near 65 and 220, `src/transport.rs` near 159, `src/oauth.rs`). A callback or a presentation must stay with the session that started it.
- Codex (`felan-ext-codex`, `src/patch.rs` near 264 and 435 to 453): a map for the process from path to a weak Tokio lock, held across the writes of a patch.
- Browser (`felan-ext-browser`, `src/attachment.rs` near 118 to 141 and 369, `src/installer.rs` near 304 and 397 to 419): negotiation behind locks of one instance, and a miss state of the installer for the process. An authorization must not reach the interface of another root.
- Output style (`felan-ext-output-style`, `src/lib.rs` near 191 and 241, `src/savings.rs`) and subagents (`felan-ext-subagents`, `src/savings.rs` near 159): savings work that a hook spawns and that outlives the hook, and a captured runtime handle.
- Codemode (`felan-ext-codemode`, `src/execute.rs` near 31 and 278: the worker configuration of the process, and four uses of `Rc` or `RefCell`), Claude Code (`felan-ext-claude-code`, `src/models.rs` near 13 to 20: the cache of activated models), insights (`felan-ext-insights`, `src/date.rs` near 39: a `thread_local!` flag, and the command queue), session compaction and Antigravity (captured handles), Powerline (the refresh job and its watches), prewalk, the RTK optimizer, web access, the context view and the others: each has statics.

1. For every crate in your scope list each state that outlives one activation (a `static`, a `OnceLock`, a `LazyLock`, a cache behind an `Arc` that several activations share), each `tokio::spawn` outside tests, each captured `Handle`, each `thread_local!`, and each lock that is held across an await. `grep` finds them. For each say in one line what guards it and what happens with two runtimes on two threads: safe and why, or what goes wrong. The table is the new file `migration/research/pf3-extensions.md`, with file and line, in plain sentences.
2. For each place where something goes wrong, and for the places above that the inventory names: a test with two current-thread runtimes on two OS threads, deterministic, with gates and channels and no sleep. A test that fails today is the proof: say for each whether it failed before your fix. Where the code is safe as it is, one test for each of background jobs, MCP and Codex is still wanted, because those three are used in nearly every session: two sessions on two runtimes that launch a job with the same storage path at once; two sessions on two runtimes that activate the same MCP server at once; two patches of the same path from two runtimes.
3. Fix what the tests show, in the smallest way. Do not fork shared state for each thread. With one runtime the order of every await and of every callback stays exactly what it is today.
4. What needs the daemon to be shown (a session's worker, the eviction of a root while a task of its extension runs on another root's runtime) goes into the report as a list of cases for the coordinating session, each with the files and the scenario.

Order of work when the turns run short: background jobs, MCP, Codex, subagents, browser, then the others.

## Proof
- Format, lint with `-D warnings` (`--all-targets`) and the tests of every crate you changed, with counts, before and after.
- The table `migration/research/pf3-extensions.md`.
- The new tests, each with what it shows and whether it failed before the fix.
- `git status --short` for your scope, and `git diff --stat` for the crates you changed at the end of the report.
