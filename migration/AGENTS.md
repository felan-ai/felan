# Migration from TypeScript to Rust

This directory holds everything that exists only because Felan is being ported from TypeScript to Rust: the tools that compare the two builds, their recordings, the port's plan and its working rules. It is deleted when the TypeScript build is retired. The Rust product is the Cargo workspace at the repository root (`Cargo.toml`, `crates/`, `contract/`). The TypeScript original is the reference. It is not part of this branch: `original/` is a checkout of it at the commit in `migration/ORIGINAL`, and it is never edited (ADR-050).

Read `docs/rust/DECISIONS.md`, `docs/rust/GLOSSARY.md`, `crates/AGENTS.md` and `migration/RULES.md` before writing code. They are binding. In this file, a path that starts with `session-cases/`, `tools/` or `scenarios-` is relative to `migration/`. Other paths are relative to the repository root.

## Where to work

- The only checkout to write to is the worktree of the port branch, the one this file is in. A session may start in another directory, so pass absolute paths under this worktree to every tool and `cd` there in every shell command.
- Never write to the checkout of `main`, `~/.felan`, or any path outside this worktree, except scratch files under `/tmp` and your own `CARGO_TARGET_DIR`.
- A task owns the files named in its scope. Do not edit `Cargo.toml`, `docs/rust/DECISIONS.md`, `docs/rust/GLOSSARY.md`, `migration/MAP.md`, or another task's crate. You may edit your own crate's `Cargo.toml`. If you need a new third-party crate, add it there and name it in your result. If you need a change in another crate, do not make it. Describe the need in your result.
- Depend only on workspace crates whose owning tasks are complete. A crate that another task is still editing may not compile.
- ADR-025 sets who owns what. A core task owns `felan-daemon`, `felan-daemon-bin`, `felan-engine` and the other crates its description names. A leaf task owns one new crate or one tool directory and only reads the crates below it. If a crate you do not own fails to compile, do not fix it. Wait two minutes and try again once, then report it.
- Cargo rewrites `Cargo.lock` when a manifest changes. That is expected. Do not edit the lock file by hand and do not revert it.
- Do not commit. The coordinating session commits after it has checked a task.

## The daemon on this machine

- A production Felan daemon runs on this machine and must not be touched. Its socket path comes from the real account, so `HOME` or `TMPDIR` overrides do not protect it.
- Never run `felan`, a daemon, or a client without an explicit isolated runtime directory under a fresh `/tmp` directory, with `HOME` and `FELAN_AGENT_DIR` pointed into that directory. For the TypeScript client this is `--daemon-runtime <dir>`. For a daemon this is a serialized `isolated` target.
- Never run `felan daemon stop`, `restart` or `start`, `felan update`, or any command that can reach the production namespace.
- Stop every process you start and remove your `/tmp` directories when done.

## Porting rules

- The TypeScript code decides. If your task description says something the TypeScript code does not do, follow the code and report the disagreement in your result. Do not build the description's version.
- Match the original by default. ADR-021 allows a difference only when it fixes a bug in the original, makes the Rust build faster, or removes dependence on JavaScript runtime behavior. Report every difference under an "Incompatibilities" heading in your result. Do not edit `migration/INCOMPATIBILITIES.md` and do not widen a comparison rule to hide a difference.
- Runtime speed matters. Do not copy large values per event or per frame when a reference or an `Arc` works, and do not add waits, polling or sleeps to reproduce JavaScript timing.
- Expected results come from running the original. Do not write an expected value by hand, and do not edit a recorded case to make a port pass.
- `migration/BUGS.md` lists every defect found and fixed during the port, in three groups: defects of the Rust port, bugs of the TypeScript original, and defects of the comparison tools and recordings. A task that finds and fixes a defect reports it in its result with the symptom, how it was found, the cause, and the test or scenario that holds it now. The coordinating session adds the entry in the commit that carries the fix.
- Pi sources are readable JavaScript with type declarations under `original/node_modules/.pnpm/@earendil-works+pi-*@1.10.0*/node_modules/@earendil-works/*/dist`. Main moved from Pi 1.8.0 to 1.10.0 and was merged into this branch on 2026-12-12 (the second sync; the first, on 2026-12-06, brought 1.8.0). `migration/research/main-sync2-pi.md` lists what changed and which crates follow it, `migration/research/main-sync2-felan.md` does the same for Felan's own changes, and the section "Second sync with main" of `migration/MAP.md` has the units. Until those units are done the Rust crates copy Pi 1.8.0 and the recordings of a crate may be older than the installed Pi.
- The merged original installs add-ons under a host policy and looks for `claude` and `agy` on `PATH`. A recorder or a test that starts a daemon or a client of either build sets `FELAN_DEPENDENCY_INSTALLS=deny` and puts stand-ins for both programs first on `PATH`, unless its fixture brings its own. Nothing a comparison starts may reach the network, a real installer, or a program of this machine's user.
- The original is the built checkout `original/`, at the commit in `migration/ORIGINAL` (ADR-050). Reach it by a relative path through `original/`, never through an environment variable or another directory, and never edit it. Do not run `pnpm build` or `pnpm install` there, and do not run `tools/original/setup.mjs` while tasks work: several tasks share the checkout and a rebuild deletes `dist` under them. Only the coordinating session moves the commit.
- Write output that is compared with the original through the JSON writer in `felan-protocol`. See `migration/RULES.md`.
- The rules for Rust code, the cargo commands and the dependency rules are in `crates/AGENTS.md`.

## Verification

Run these from the repository root. `migration/tools/verify/README.md` has the options, selected checks and result format.

- Run `node migration/tools/verify/run.mjs fast` after every change.
- Run `node migration/tools/verify/run.mjs affected` before a unit's work is committed. It selects comparisons from changed paths; `--since REF` sets the base.
- Run `node migration/tools/verify/run.mjs full` on a bundle of units, before a push and after a sync with main.
- Run `node migration/tools/verify/run.mjs perf` alone on a quiet machine when a change can affect speed and before a release. Performance measurements and load tests, including `perf-compare`, `client-perf`, stress and sweeps, need the machine to themselves.

`FELAN_COMPARE_SLOT=1..9` gives a comparison its own fixture roots through `migration/tools/compare-slot.mjs`. `run.mjs` uses slots 1 to 6 by default. The coordinating session assigns each unit that runs comparisons at the same time its own slot from 7 to 9, so units no longer wait for each other. Comparisons without a slot keep the old fixed roots and waits. A unit exports its slot, `FELAN_COMPARE_SLOT=<n>`, in every shell that runs a comparison or `run.mjs`, and `run.mjs` then uses that slot and the output directory `/tmp/felan-verify-slot<n>`. Runs with different slots and output directories can overlap. Each slot, each output directory and each shared resource has a lock file, and `perf` holds every slot.

Some jobs still share fixed ports: 39179 for k9 and k18, 39180 for k16, and 41081 and 41082 for k8 and some tmux scenarios. `run.mjs` locks those ports. Separate slots do not isolate fixed ports.

## Comparisons

Run the session comparison and the tmux comparison against a release build: `/opt/homebrew/bin/cargo build --release -p felan-daemon-bin`, then pass `$CARGO_TARGET_DIR/release/felan-daemon`. The release build is what ships, and a debug build is slow enough to cross the daemon's 25 ms projection interval and change frame order in one scenario. Run comparisons in the foreground. Never leave a comparison running after you stop.

## Comparison scenarios

- A change to a host file changes the config digest and the tool list of every scenario of that host. After you edit `session-cases/host.<name>.json`, delete every directory under `session-cases/reference-<name>/` and record all of them again.
- `crates/felan-daemon/src/provider/host.json` must stay identical to `session-cases/tui/host.k4.json`. `node --test migration/tools/session-compare/compare.test.mjs` checks this, the extension count, and how the session hosts derive from the tui host. Run it and `node --test migration/tools/tui-compare/compare.test.mjs` after you touch a host file, a scenario catalog or a tool.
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
- The session host `packaged` (`FELAN_COMPARE_HOST=packaged`) runs the unmodified `original/apps/felan/src/host.json`. A session scenario with a prompt on a host that loads powerline switches the footer off with `"model": {"settings": {"builtinExtensions": {"powerline": false}}}`. Its intermediate redraws depend on I/O timing and differ between the daemons (I-015). The tmux catalogs compare the footer.
- A tmux checkpoint taken while a tool call is pending shows the footer as the last background refresh left it. Give the reply that makes the call `startDelay: 500`, so that refresh finishes before the reply on both daemons.
- On a host with the memory extension a run's idle frame and its last flush come in either order, and the comparison accepts both (ADR-029). Do not design a scenario around that order.
- A Rust test that pauses or advances the Tokio clock must not assume that code under test reads the same clock: file times and `OffsetDateTime::now_utc` stay on the wall clock, and timers that normally fire seconds apart fire at once.
- Never record a scenario that lets the TypeScript daemon inspect the real Chrome. `FELAN_DAEMON_FIXTURE_HOST_IO=1` makes both daemons report that this host cannot verify Chrome (ADR-027), so a consent answered with "once" or "always" ends as unavailable. Do not unset the variable.

## Budget and result

- Work in this order: the behavior the acceptance criteria name, then its tests, then the full checks, then anything optional. Run format, lint and tests for your crates before you spend turns on extras.
- When four fifths of your turn budget is used, stop adding features. Make what exists compile, pass its checks and leave no half-written module.
- End with a result that has these headings: Done, Checks run with their output, Not done, Needs in crates I do not own, Third-party crates added, Incompatibilities. Write "none" under a heading that is empty. Name numbers you measured, not estimates.
- Do not ask questions. Pick the most reasonable option, continue, and record the assumption in the result.
