# Verification tiers

Run this tool from the port checkout with Node 22.23.4. It uses only Node's standard library. Every tier needs `original/`, the built checkout of the original at the commit in `migration/ORIGINAL`, and refuses to start without it (`node migration/tools/original/setup.mjs`). The comparisons also need macOS, tmux and Docker. Every comparison uses an isolated runtime under `/tmp`. None may reach the production or trial daemon.

```sh
node migration/tools/verify/run.mjs fast
node migration/tools/verify/run.mjs affected --since HEAD~5 --dry-run
node migration/tools/verify/run.mjs full > /tmp/felan-verify.log 2>&1
node migration/tools/verify/run.mjs perf
```

| Tier | Checks |
| --- | --- |
| `fast` | Workspace format, clippy and nextest for the changed crates and their dependents, tests of changed tool directories, and the home-directory count |
| `affected` | Fast checks, a release build when needed, and the comparisons selected by the changed paths |
| `full` | Every correctness check in the former serial script. It does not run performance measurements |
| `perf` | Daemon performance followed by client performance. It reuses verified binaries and runs no correctness jobs |

Changes include `git diff --name-only <since>` and untracked files. The default base is `HEAD`. Cargo metadata supplies the workspace dependency graph, including dev-dependencies. A change to `Cargo.toml`, `Cargo.lock`, `clippy.toml`, `.config/nextest.toml` or `contract/` selects every crate for the fast checks. Fast-tier nextest jobs split selected packages into those that declare `migration` and those that do not. Only the first group gets `--features migration`. Nextest uses the checked-in worker count without an override. Documentation-only changes do not select comparisons. Recorded HTML and Markdown remain comparison inputs, not documentation. An unmatched path makes `affected` select `full`.

## Options

| Option | Default | Meaning |
| --- | --- | --- |
| `--out DIR` | `/tmp/felan-verify`, or `/tmp/felan-verify-slot<n>` when `FELAN_COMPARE_SLOT=n` is set | Binaries, provenance, job logs, durations and the summary. `FELAN_VERIFY_OUT` also sets the default |
| `--since REF` | `HEAD` | Git base for changed paths |
| `--stages LIST` | The tier's selection | Filter the tier's jobs by comma-separated stages. Omit `build` only when the output directory already has verified binaries |
| `--slots LIST` | `1-6`, or `n` when `FELAN_COMPARE_SLOT=n` is set | Comparison slots, such as `7-9` or `1,3-6` |
| `--jobs N` | `6` | Maximum number of comparisons at once. A Rust test job reserves three of these units while it runs. A comparison is a slotted job or a CLI or ACP job. Other jobs obey only their resource locks |
| `--start-gap SECONDS` | `5` | A comparison starts only when no running comparison started less than this long ago. A comparison's first client and daemon launches cost the most, and simultaneous launches made startup checks time out. A comparison that already ended does not hold back the next one |
| `--shard-size N` | `30` | Maximum scenarios per tmux shard |
| `--timeout SECONDS` | `5400` | Per-job deadline. The tool sends SIGTERM to the process group, then SIGKILL after 30 seconds, which leaves a tmux job time to stop its two daemons and remove its fixture roots |
| `--dry-run` | Off | Print selected commands, environments, log paths, locks, slots and dependencies without running checks |

For example, after a build, run just the tools and command-line checks with the same output directory.

```sh
node migration/tools/verify/run.mjs full --stages build --out /tmp/felan-verify
node migration/tools/verify/run.mjs full --stages tools,cli --out /tmp/felan-verify
```

`perf` accepts only the `perf` stage. Before it deletes old results, it refuses to start while a standalone performance tool or any comparison runner is active, including a unit's comparison on slots 7 to 9. Every other tier refuses to start while a performance tool runs. The run lock and these checks do not see unrelated commands, so do not start Cargo jobs or other heavy work alongside a performance run. Client performance still runs if daemon performance fails, as in the serial script.

## Jobs and commands

`--dry-run` prints every argument of the selected commands. The following table maps the serial checks to jobs.

| Serial check | Jobs |
| --- | --- |
| Release build of `felan-cli` and `felan-daemon-bin`, copy binaries, inspect links and print the version | `build`, with `build.log` and `build-binaries.log` |
| `cargo-fmt fmt --all --check` | `format`, with `fmt.log` |
| Workspace clippy without and with `migration` | `clippy` and `clippy-migration`, with the original log names |
| Both workspace `cargo test` runs | One `test-migration` job with `/opt/homebrew/bin/cargo nextest run --locked --workspace --features migration --no-fail-fast` |
| Fast-tier selected packages | `test-migration` for packages with the feature and `test` for packages without it, with `test-migration.log` and `test.log` |
| Each `migration/tools/*/*.test.mjs` and `packaging/*.test.mjs` | One `tools-...` job per file, in one sequential lane. Each takes a slot, because the session comparison's tests create the slot's fixture root |
| Live-process tests on each daemon | `tools-live-process-rust` and `tools-live-process-ts`, each with a slot |
| Tracked home-directory or machine names | `home-directory-count` |
| Fourteen session hosts on each daemon | `session-<side>-<host>`, with the original log names |
| Crate recordings against the original | `recorders`, with `nice -n 15 node migration/tools/recorders/run.mjs --jobs 2 --slot "$FELAN_COMPARE_SLOT"` and `recorders.log` |
| Every standalone extra runner | `extra-<name>`, with the original log names. `tls-probe-build` precedes `extra-tls-probe` |
| CLI and ACP on each daemon | `cli-ts`, `cli-rust`, `acp-ts`, `acp-rust`, with the original log names, and `cli-ts-client-rust-daemon`, the original's client on the Rust daemon |
| Three tmux catalogs on each daemon mode | `tmux-<catalog>-<mode>-<shard>`. Each catalog's `--list` output supplies disjoint `--scenario` lists |
| Package build, links, pack, install and local check | `package`, with `package.log` and all five original package log names |
| `migration/tools/linux-check/run.sh all` | `linux`, with `linux.log` |
| `perf-compare` and `client-perf` | The two jobs of `perf`, with `perf-daemon.log` and `perf-client.log`. Results remain under each tool's `results/verify` |

The session hosts are `m1 k4 k4-title k7 k7b k8 packaged k9 k12 k16 k18 k15 k19 k20`. Host `k18` keeps `PI_OFFLINE=1`. Hosts `k15`, `k19` and `k20` keep their own recorders.

The extra stage has 52 runners and one TLS example build. It preserves the serial script's asymmetric cases. Execution pages runs only on the TypeScript daemon. ACP live history also runs the TypeScript client on the Rust daemon. `pf3i` runs the Rust daemon with one and four threads. All other commands and arguments remain as in the serial script.

The deliberate changes are parallel scheduling, tmux sharding, Cargo's `--locked` flag, `nice -n 10` for Cargo-heavy jobs, and nextest replacing the two Cargo test runs. Performance measurements run only in `perf`, rather than at the start of correctness verification. Linux starts first instead of last. The migration test run contains the plain run's tests. The workspace has no doctests. A failed command now remains failed even when a pipeline's last command succeeds. Release builds, the TLS example build and package packing now report failures that the serial script could miss. A missing TAP failure count also fails the job.

Global process polling is replaced by slot ownership and resource locks. Existing performance measurements cause an immediate refusal rather than a wait. The slot and output locks, root checks, process-group deadlines, signal forwarding, saved durations and source-and-binary digests are new. Static-only and ordinary tool-test runs do not need release binaries. The serial script required a HEAD-only build record for every stage.

### Extra command mapping

In this table, `C` is `<out>/felan`, `D` is `<out>/felan-daemon`, and `side` is `ts` or `rust`. `A` means `--daemon ts` for TypeScript or `--daemon-cmd D` for Rust. `d` means `ts` or `D`. Each command starts with `node` unless the table says otherwise. Each paired row represents the two commands of the serial script.

| Job after the `extra-` prefix | Command and arguments |
| --- | --- |
| `session-directory-<side>` | `crates/felan-daemon/cases/record-session-directory.mjs compare A` |
| `execution-pages-ts` | `crates/felan-daemon/cases/record-execution-pages.mjs compare --daemon ts` |
| `bash-cap-<side>` | `migration/session-cases/k15/record-bash-foreground-cap.mjs compare A` |
| `antigravity-<side>`, `claude-code-worker-<side>` | `migration/session-cases/scenarios-packaged/<runner>/record.mjs`, with `--daemon-cmd=D` only for Rust |
| `restart-cli-<side>-daemon` | `migration/cli-cases/restart/run.mjs compare --only control-only --only active --only lost --only refused --only force --only no-hold --client-cmd C`, with `--daemon-cmd D` only for Rust |
| `restart-tui-<side>-daemon` | `migration/tools/tui-compare/scenarios/restart/run.mjs compare --scenario relaunch --scenario refused --scenario no-hold --client-cmd C`, with `--daemon-cmd D` only for Rust |
| `acp-live-history-<side>-daemon` | `migration/acp-cases/live-history/run.mjs compare C d` |
| `acp-live-history-ts-client` | `migration/acp-cases/live-history/run.mjs compare ts D` |
| `tui-history-root-<side>-daemon` | `migration/tools/tui-compare/scenarios/history/run.mjs compare C d` |
| `tui-logs-ts-daemon`, `tui-logs-own-daemon` | `migration/tools/tui-compare/scenarios/logs/run.mjs --clients ts,rust --pair ts,ts` or `--pair ts,rust`, with `FELAN_TUI_RUST_CLIENT=C` |
| `k33-<side>`, `k37-<side>` | `migration/session-cases/<runner>/record.mjs compare A` |
| `store-reopen-<side>` | `migration/session-cases/store-reopen/run.mjs compare A` |
| `restored-reads-<side>`, `restored-powerline-<side>`, `k40-<side>`, `k42-<side>`, `k44-<side>`, `k45-<side>`, `k46-<side>`, `k46e-<side>`, `k48-<side>`, `k49-<side>` | `migration/session-cases/<runner>/record.mjs compare d` |
| `k42-lifecycle-<side>` | `migration/session-cases/k42/lifecycle.mjs compare d` |
| `pf3i-ts`, `pf3i-rust`, `pf3i-rust-4-threads` | `migration/session-cases/pf3i/record.mjs compare ts`, `compare D 1`, or `compare D 4` |
| `tls-probe` | `packaging/tls.sh <cargo-target>/debug/examples/tls-probe native`, without `node` |

The separate `tls-probe-build` job runs `/opt/homebrew/bin/cargo build --locked -p felan-tls --features websocket --example tls-probe` at niceness 10. The full job list has 28 session jobs and 54 extra-stage jobs, including this build. At shard size 30, catalogs of 54, 81 and 108 scenarios produce 18 tmux jobs across both daemon modes. The tools glob still determines its own job count.

## Affected comparisons

| Changed path | Additional checks |
| --- | --- |
| A dependency of `felan-daemon-bin` | Rust-daemon session, extra, CLI, ACP, and own-daemon tmux jobs |
| A client crate or a crate a client crate reaches | CLI and ACP on both daemons, tmux on both daemon modes, restart-cli, restart-tui, ACP live history, TUI history and TUI logs |
| `migration/ORIGINAL` or `migration/tools/original/` | Full correctness verification, with every crate in the fast checks |
| Root Cargo configuration, `.config/nextest.toml` or `contract/` | Full correctness verification, with every crate in the fast checks |
| Any file under `migration/session-cases/`, a recorder or support script or output named in the recorder manifest, or `migration/tools/recorders/` | The `recorders` job, in addition to the checks below. Recorded directories include their descendants |
| A session host config, reference directory or scenario directory | That host on both daemons. A TUI host config selects every session host and tmux |
| A standalone session case directory | Its runners on both daemons |
| `migration/tools/session-compare/` | All session and extra jobs, plus its tests |
| `migration/tools/tui-compare/` | Tmux, TUI runners and its tests |
| CLI comparison code or CLI cases | CLI and restart-cli on both daemons |
| ACP comparison code or ACP cases | ACP and ACP live history |
| `migration/tools/linux-check/` | Linux |
| `packaging/` | Package and packaging tests |
| `crates/felan-daemon/cases/` | The named recorder |
| Another tool directory | That directory's tests |

A crate can select both rows. The client closure starts at `felan-tui*`, `felan-client`, `felan-acp` and `felan-cli` and does not pass through `felan-daemon-bin`, which `felan-cli` embeds. It includes `felan-daemon` but not that crate's dependencies, because `felan-client` calls only `felan_daemon::target`. So `felan-protocol`, `felan-json` and `felan-daemon` select both sides, while the engine, the model crates and most extensions select only the Rust-daemon side. If `felan-client` starts to use more of `felan-daemon`, change `selectAffected` in `run.mjs`.

## Isolation, locks and binaries

A slotted job owns every root returned by `migration/tools/compare-slot.mjs` for its slot and receives `FELAN_COMPARE_SLOT`. The default slots are 1 to 6. Slots 7 to 9 are for units, one slot each. Jobs never share a slot. The tool refuses an existing root and prints its path. It never deletes that root.

Each run holds one lock file per slot under `/tmp/felan-verify-locks` and `run.lock` in its output directory, so runs with different slots and output directories can overlap. A unit that exports `FELAN_COMPARE_SLOT=7` runs `fast` and `affected` on slot 7 with the output directory `/tmp/felan-verify-slot7` beside the coordinating session's `full` run on slots 1 to 6. `perf` holds the locks of all nine slots, so it never overlaps another run. The locks of shared resources (the fixed ports, the fixed roots of the command-line and ACP comparisons, and Docker) are files in the same directory, so a job of one run waits while a job of another run holds them. A lock file whose PID no longer runs stops the run with the path, because the tool never takes over or removes a lock it did not create. Inspect the processes before removing such a file.

The `cargo` lock covers the release build, format, clippy, nextest, the TLS example build and the package build. The package build is a second full release build in `/tmp/felan-rust-target/e1`, so it holds the lock to avoid overlapping the other Cargo jobs. The `cli` lock covers CLI comparisons, both restart runners and CLI tool tests. ACP comparisons and ACP tool tests hold `acp`. Session hosts `k9` and `k18` share `port-39179`; `k16` holds `port-39180`. Host `k8` holds `port-41081` and `port-41082`, which its web and MCP fixtures share with tmux. Tmux shards hold the relevant port lock when they contain `k8-web-fetch`, `m3-web-search` or `k8-mcp`. Linux holds `docker`. Ordinary Node test files share `tools`. In `fast` and a narrowly selected `affected` run, changed tool tests wait for the static checks, even if a static check fails.

Linux starts first and has no dependency on the release build. Do not edit or commit until it prints its snapshot digest. Comparison jobs depend on the release build when that stage is selected. Otherwise they require existing binaries with matching provenance. Build provenance records HEAD, a digest of every tracked or untracked Rust source and contract file, and hashes of both binaries. Deleted source files and file modes affect the digest. A legacy HEAD-only `built-from` file is not sufficient. Every binary-dependent job checks the record against the current tree before it starts.

The Cargo environment defaults to `CARGO_TARGET_DIR=/tmp/felan-rust-target/parent` and always sets `CARGO=/opt/homebrew/bin/cargo`, `CARGO_INCREMENTAL=0`, `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_NET_OFFLINE=true`. The explicit `CARGO` value also selects the executable that nextest uses for its subprocesses. Cargo-heavy commands run at niceness 10. Jobs do not inherit comparison variables from the caller's shell. The tool removes `FELAN_COMPARE_*`, `FELAN_TUI_RUST_*`, `FELAN_TEST_DAEMON`, `FELAN_POWERLINE_FIXTURE_ROOT`, `K38_FIXTURE_ROOT` and `PI_OFFLINE` before it applies each job's own settings, so a stray `FELAN_COMPARE_ONLY` cannot narrow a run.

The scheduler starts the runnable job with the longest critical path first: its own duration from the previous run plus the longest chain of jobs that wait for it. So the release build, which every comparison needs, starts before the package build, which nothing waits for. It stores successful job durations in `durations.json` in the output directory. Locks, dependencies and the comparison budget take priority over that ordering. SIGINT and SIGTERM stop new jobs, forward the signal to active process groups, and wait for them before releasing the run lock.

The `recorders` stage runs in `full` and for its affected inputs, never in the default `fast` selection. It needs no Rust build. Its two workers reserve two comparison-budget units, capped at `--jobs`, for a run that takes about three minutes. The job owns one comparison slot. Its `--slot` option overrides manifest slot pins and serializes recorders that use the shared comparison roots. It holds every session-host port lock and every fixed port declared in the recorder manifest for the whole run. This conservatively prevents overlap with `k8`, `k9`, `k16` and `k18`, including when a changed session fixture adds a fixed-port service.

Each comparison uses one budget unit. A Rust test job reserves three units, capped at `--jobs`, so a smaller budget still lets it run alone. With `--jobs 6`, at most three comparisons run beside `test-migration` or `test`; when the test job ends, up to six can run. A test job also waits if active comparisons leave too few units for it. Linux keeps its existing scheduling and can overlap both. This reduces processor contention during deadline-sensitive client and daemon startup without delaying every comparison until the tests finish or limiting comparisons for the whole Linux run.

## Reading the result

Each completed job prints its time, label, exit code, parsed counts, duration and load average. The recorder job prints all five class counts, such as `reproduces 171 run-values 5 needs-input 0 differs 0 failed 0`. Its nonzero exit or a missing or invalid summary fails the job. Session jobs print `matched N`. Tmux jobs print `PASS N FAIL N`. TAP jobs print their pass, fail and skipped counts. Nextest jobs parse passed, failed and skipped counts from their last `Summary` line, not nested `test result` lines. A missing nextest summary fails the job. The static summary adds the counts of both fast-tier groups. Format prints `FMT_OK` or the diff count. Linux prints its final comparison and smoke lines.

The end of the run prints matched totals per daemon, tmux totals per catalog and daemon mode, failed extra runners, the names of all failed jobs and wall time. Exit code 1 means at least one check failed or could not run because its dependency failed. `summary.json` records each job's result and the changed paths. Read both counts and exit codes. A count alone is not a correctness assertion.

While I-041 in `migration/INCOMPATIBILITIES.md` holds, every full run fails one tmux check: `m3-login-nav` with the Rust client starting its own daemon, where the original lists the Google AI Ultra provider and the Rust build does not. The session comparison declares that difference. The tmux comparison has no declaration mechanism, so the check stays red and must be read by name. Any other failure is new.

Ten tracked files may name the home directory or this machine. They are `migration/session-cases/normalization.json`, six llama.cpp recordings under `reference-k16`, two transcripts under `reference-k7`, and `docs/shared-session-daemon/remote-connector.md`. The tools stage reports this count as the serial script did. It does not turn it into a new failure gate. If it rises above ten, inspect the new paths before pushing.

```sh
git grep -l -e "$HOME" -e "$(scutil --get LocalHostName)" -e 'Mac\.localdomain' -- .
```

Do not substitute `hostname -s`. On this machine it can become `Mac`, which matches unrelated text. Existing Linux packaged-host recordings can differ on path-length-dependent token counts. Read the `Linux pair` lines as well as the recording comparison results.
