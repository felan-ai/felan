# Rust port

This directory holds the Rust port of Felan. The TypeScript code in `apps/` and `packages/` is the reference and stays unchanged unless a task says otherwise. Read `DECISIONS.md`, `GLOSSARY.md` and `RULES.md` before writing code. They are binding.

## Where to work

- The only checkout to write to is `/Users/milkoslavov/workspace/felan-ai/felan-rust`. A session may start in another directory, so pass absolute paths under this worktree to every tool and `cd` there in every shell command.
- Never write to `/Users/milkoslavov/workspace/felan-ai/felan`, `~/.felan`, or any path outside this worktree, except scratch files under `/tmp` and your own `CARGO_TARGET_DIR`.
- A task owns the files named in its scope. Do not edit `rust/Cargo.toml`, `rust/DECISIONS.md`, `rust/GLOSSARY.md`, `rust/MAP.md`, or another task's crate. You may edit your own crate's `Cargo.toml`. If you need a new third-party crate, add it there and name it in your result. If you need a change in another crate, do not make it. Describe the need in your result.
- Depend only on workspace crates whose owning tasks are complete. A crate that another task is still editing may not compile.
- ADR-025 sets who owns what. A core task owns `felan-daemon`, `felan-daemon-bin`, `felan-engine` and the other crates its description names. A leaf task owns one new crate or one tool directory and only reads the crates below it. If a crate you do not own fails to compile, do not fix it. Wait two minutes and try again once, then report it.
- Cargo rewrites `rust/Cargo.lock` when a manifest changes. That is expected. Do not edit the lock file by hand and do not revert it.
- Do not commit. The coordinating session commits after it has checked a task.

## The daemon on this machine

- A production Felan daemon runs on this machine and must not be touched. Its socket path comes from the real account, so `HOME` or `TMPDIR` overrides do not protect it.
- Never run `felan`, a daemon, or a client without an explicit isolated runtime directory under a fresh `/tmp` directory, with `HOME` and `FELAN_AGENT_DIR` pointed into that directory. For the TypeScript client this is `--daemon-runtime <dir>`. For a daemon this is a serialized `isolated` target.
- Never run `felan daemon stop`, `restart` or `start`, `felan update`, or any command that can reach the production namespace.
- Stop every process you start and remove your `/tmp` directories when done.

## Porting rules

- The TypeScript code decides. If your task description says something the TypeScript code does not do, follow the code and report the disagreement in your result. Do not build the description's version.
- Match the original by default. ADR-021 allows a difference only when it fixes a bug in the original, makes the Rust build faster, or removes dependence on JavaScript runtime behavior. Report every difference under an "Incompatibilities" heading in your result. Do not edit `INCOMPATIBILITIES.md` and do not widen a comparison rule to hide a difference.
- Runtime speed matters. Do not copy large values per event or per frame when a reference or an `Arc` works, and do not add waits, polling or sleeps to reproduce JavaScript timing.
- Expected results come from running the original. Do not write an expected value by hand, and do not edit a recorded case to make a port pass.
- Pi sources are readable JavaScript with type declarations under `node_modules/.pnpm/@earendil-works+pi-*@1.7.0*/node_modules/@earendil-works/*/dist`.
- The TypeScript workspace is already built. Do not run `pnpm build` or `pnpm install`. Several tasks share this checkout and a rebuild deletes `dist` under them.
- Write output that is compared with the original through the JSON writer in `felan-protocol`. See `RULES.md`.
- `unsafe` is denied workspace-wide. Use a safe wrapper from `nix` or `rustix` for system calls. If no safe wrapper exists, do not add an obscure crate to hide the `unsafe`. Stop and describe the need in your result. ADR-018 and ADR-019 list the two approved exceptions.
- A new third-party crate must be widely used and actively maintained. Check its download count and repository on crates.io before adding it, and name it in your result.
- The shipped binaries link system libraries only. Do not add a normal dependency that links another dynamic library, such as the `openssl` crate, which links Homebrew's OpenSSL on macOS. Sign and verify with `ring`. A test may use `openssl` as a dev-dependency to check a result with a second implementation.
- Return errors where the original returns or throws. `unwrap`, `expect` and `panic!` are only for states the original also treats as impossible.
- Default to no comments. Add one only when the reason is not obvious from the code. Never mention a task or ticket in a comment. Write prose in plain sentences without em dashes.

## Commands

Run these from `rust/`. Use your own target directory so parallel builds do not block each other.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/<your-task-key>
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p <crate>
cargo-clippy clippy -p <crate> --all-targets -- -D warnings
cargo test -p <crate>
```

Set both variables of the second line in every cargo command. Without them one target directory grows to 60 GB (30 GB of incremental data, the rest debug information), and a command that omits them rebuilds everything a second time. Delete your target directory when your task is done.

Use `cargo-fmt fmt` and `cargo-clippy clippy`, not `cargo fmt` and `cargo clippy`. The cargo subcommand form resolves to an older rustup toolchain on this machine.

If cargo output looks summarized or cut off, call `/opt/homebrew/bin/cargo` by its absolute path. A command rewriter shortens the output of plain `cargo` commands.

Parse compared JSON with `felan_json::parse` and write it with `felan_json::to_string`. `felan-json` is complete and any crate may depend on it.

Run the session comparison and the tmux comparison against a release build: `/opt/homebrew/bin/cargo build --release -p felan-daemon-bin`, then pass `$CARGO_TARGET_DIR/release/felan-daemon`. The release build is what ships, and a debug build is slow enough to cross the daemon's 25 ms projection interval and change frame order in one scenario. Run comparisons in the foreground. Never leave a comparison running after you stop.

Tests that need Node helpers may call `node` on scripts inside your own scope. They must skip with a clear message when `node` or the built TypeScript `dist` is missing.

## Comparison scenarios

- A change to a host file changes the config digest and the tool list of every scenario of that host. After you edit `session-cases/host.<name>.json`, delete every directory under `session-cases/reference-<name>/` and record all of them again.
- `crates/felan-daemon/src/provider/host.json` must stay identical to `session-cases/tui/host.k4.json`. `node --test rust/tools/session-compare/compare.test.mjs` checks this, the extension count, and how the session hosts derive from the tui host. Run it and `node --test rust/tools/tui-compare/compare.test.mjs` after you touch a host file, a scenario catalog or a tool.
- Both daemons flush batched message frames 25 ms after the first event. A scenario whose steps finish inside that window records an order that depends on sub-millisecond margins. Make a stub reply take about 100 ms when frame order depends on it.
- An extension may start background work when the session is created. Add a `wait` step for its last frame before the next step, and make the stub slow enough that the work cannot finish before the attach.
- A recording that TypeScript does not reproduce twice is a defect of the scenario. Fix the scenario. Do not look for a rule to hide it.
- A scenario's `tools` map replaces `PATH` with stub executables. A scenario without it inherits the machine's `PATH` and can find real installed tools, so every scenario of a host with tool-probing extensions needs one.
- A session's stdio child started through `AgentRuntime::processes()` is listed as a foreground process, as in TypeScript. Set `StdioProcessOptions.unlisted` only for a helper that has no counterpart process in the TypeScript host.
- When you register an extension that has a config definition, add its package to the host of `scenarios-k8/config-definitions.json`. That scenario compares the schema the daemon serves with TypeScript's.
- A scenario must not put a value computed from the current time on the wire or on the screen, unless `session-cases/README.md` documents a rule for exactly that value. To show session data, seed a transcript with fixed dates: `legacyTranscripts` in a session scenario, `legacy: { transcript }` in a tmux scenario. Use a transcript that already has a `thinking_level_change` entry, such as `fixtures/insights-blue.jsonl`. Attaching to a transcript without one appends an entry dated now.
- The insights extension counted a seeded transcript only after a client had attached to it. Listing sessions was not enough.
- A stub executable a scenario answers through (an opener, a helper) should take about 100 ms (`sleep 0.1`), for the same reason as a stub reply.
- The daemon starts the assistant message at the first byte of a scripted reply. The first request of a daemon is slow enough that the pending messages are flushed before it. In a session created later the reply starts within a few milliseconds and the recorded order depends on that margin. Give the first reply of such a session `"startDelay": 100`.
- The session host `k9` runs the remote connector against a loopback platform on the fixed port 39179. It never contacts a real platform. A scenario that ends after a publication waits for it with `waitForPlatform` and `seq`, because the two daemons cut publish requests at different points (ADR-030).
- The session host `packaged` (`FELAN_COMPARE_HOST=packaged`) runs the unmodified `apps/felan/src/host.json`. A session scenario with a prompt on a host that loads powerline switches the footer off with `"model": {"settings": {"builtinExtensions": {"powerline": false}}}`. Its intermediate redraws depend on I/O timing and differ between the daemons (I-015). The tmux catalogs compare the footer.
- A tmux checkpoint taken while a tool call is pending shows the footer as the last background refresh left it. Give the reply that makes the call `startDelay: 500`, so that refresh finishes before the reply on both daemons.
- On a host with the memory extension a run's idle frame and its last flush come in either order, and the comparison accepts both (ADR-029). Do not design a scenario around that order.
- A Rust test that pauses or advances the Tokio clock must not assume that code under test reads the same clock: file times and `OffsetDateTime::now_utc` stay on the wall clock, and timers that normally fire seconds apart fire at once.
- Never record a scenario that lets the TypeScript daemon inspect the real Chrome. `FELAN_DAEMON_FIXTURE_HOST_IO=1` makes both daemons report that this host cannot verify Chrome (ADR-027), so a consent answered with "once" or "always" ends as unavailable. Do not unset the variable.

## Budget and result

- Work in this order: the behavior the acceptance criteria name, then its tests, then the full checks, then anything optional. Run format, lint and tests for your crates before you spend turns on extras.
- When four fifths of your turn budget is used, stop adding features. Make what exists compile, pass its checks and leave no half-written module.
- End with a result that has these headings: Done, Checks run with their output, Not done, Needs in crates I do not own, Third-party crates added, Incompatibilities. Write "none" under a heading that is empty. Name numbers you measured, not estimates.
- Do not ask questions. Pick the most reasonable option, continue, and record the assumption in the result.
