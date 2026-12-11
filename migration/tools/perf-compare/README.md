# Compare daemon performance

This measures the built TypeScript daemon and the release Rust daemon through the same Unix socket client. It runs on macOS with Node 22.23.4, the repository's built TypeScript packages, and Apple's `sandbox-exec`, `ps`, `time`, `sample`, and `c++filt`. It does not rebuild TypeScript or fetch dependencies.

## Record and compare

Run this once to build the release binary. The target directory can be reused.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/b1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
CARGO_NET_OFFLINE=true /opt/homebrew/bin/cargo build --release -p felan-daemon-bin
cd ..
```

Run the comparison from the repository root. Leave the machine quiet for a comparable rerun.

```sh
node migration/tools/perf-compare/run.mjs --rust /tmp/felan-rust-target/b1/release/felan-daemon
```

The command writes `report.json`, `report.md`, and four gzip-compressed Apple sample captures under `migration/tools/perf-compare/results/<run>/`. It prints the directory and exits nonzero if a case fails, an outcome differs, or a profile fails. `--out label` chooses a new directory under `results/`. `--smoke` uses smaller streams and histories, a short idle window, one measured trial, and no profiles. Those results are not comparable with a full run.

The [initial numbers](first-run/report.md) were collected while other builds ran. [The JSON](first-run/report.json) records the TypeScript outcomes, raw trials, and profiling summaries used in that table.

The [numbers after the two performance units](after-pf2/report.md) are from 2026-12-04, commit `94fe35db`, at a load average of about 6. Of 74 time, CPU and memory metrics on the two hosts the Rust daemon is better on 69, within 3 percent on 2 and worse on 3: `sessions.list` takes 0.34 ms against 0.26 ms on the packaged host and 0.32 against 0.30 ms on the three-extension host, and the wall time of the long stream on the three-extension host is 4.8 percent longer, which is the fixture's pauses (see below).

The [numbers of the final verification](m7/report.md) are from 2026-12-04, commit `a2be8234`, on a quiet machine, at a load average of 2.5 to 3.8. Of 76 time, CPU and memory metrics on the two hosts the Rust daemon is better on 67, within 3 percent on 3 and worse on 6. Five of the six are the wall time of a single paced stream: the long reply and the fan-out on both hosts, 10 to 37 percent longer, and one stream of 1,600 deltas on the three-extension host, 11 percent. The sixth is `sessions.list` on the packaged host, 0.264 against 0.247 ms.

The [numbers of 2026-12-11](g9/report.md) are from commit `5e930555`, a week of parity fixes later, on a quiet machine at a load average of 2.4 to 3.1. Of 76 time, CPU and memory metrics on the two hosts the Rust daemon is better on 68, within 3 percent on 2 and worse on 6, the same six kinds as before: the wall time of the long reply and of the fan-out on both hosts (11 to 28 percent longer), one stream of 1,600 deltas on the three-extension host (5 percent) and `sessions.list` on the packaged host (0.27 against 0.25 ms). On the packaged host the daemon answers its first request 64 ms after its start against 704 ms, at 56 against 193 MiB; creates a session in 39 against 96 ms; attaches to an empty session in 1.2 against 5.2 ms; takes 20,000 deltas without pauses in 192 against 442 ms, with 0.185 against 0.50 s of CPU; and runs 16 streams at once in 1.49 against 2.88 s. The samples of that run were not kept.

The same run was repeated with a build that queues one call to each subscribed extension for every published update, as the original does, against the build that made one call for a burst of updates. The two do not differ: 193.2 against 192.2 ms and 0.18 against 0.185 s for the 20,000 deltas on the packaged host, and no stream metric apart by more than its spread. So the daemon calls the extension for every update, and no difference is declared.

The daemon is not what makes the paced stream longer. Without the pauses (`stream.burst`) it takes the same 20,000 deltas in 192 ms against 437 ms on the packaged host and in 175 against 349 ms on the three-extension host. With one paced stream the Rust daemon is idle most of the time, and on a quiet machine the same work then costs more: 0.225 s of daemon CPU for the long reply. The [same run with two busy loops beside it](m7-busy/report.md) (`yes > /dev/null`, twice) gives 0.18 s and a wall time of 392 against 420 ms on the packaged host and 415 against 380 ms on the three-extension host, which are the numbers of the earlier runs, taken while builds ran. The machine has 6 performance and 12 efficiency cores. That busy loops remove the difference suggests that the system runs a mostly idle process on slower cores or at a lower clock. The TypeScript daemon uses more than one core for the whole stream and measures the same in both runs. Read the single paced stream for CPU and frames, as said below, and the burst for throughput.

```sh
node --test migration/tools/perf-compare/perf-compare.test.mjs
node migration/tools/perf-compare/compare.mjs path/to/before/report.json path/to/after/report.json
```

The comparison reports median percentage change, in addition to the distributions. A positive change means the metric grew. For example, more text frames may cost more client work even when wall time falls.

## What the workloads measure

Every fixture gets a new `git` stub script. On macOS the first run of a new script under the sandbox takes about 130 ms, and the memory extension runs `git` when a daemon creates its first session. The runner therefore runs the stub once before it starts a daemon. Reports from before 2026-12-06 include that cost in `sessions.create.wall` on the packaged host, for both builds. `startup.mjs` measures session creation alone, with the stub cold or with `--warm-git`, and `startup/README.md` has the numbers and the timing spans.

Each daemon and host runs one discarded warm-up and ten fresh measured trials. The TypeScript and Rust daemons run one at a time for active work. The runner alternates which daemon and host goes first. A full trial uses the three-extension host or the unmodified packaged host. Both use a fixture `PATH` that excludes user and Homebrew installs. A packaged-host session uses the maintained comparison settings for synthetic models and disables the powerline footer.

- Launch starts just before spawning the daemon and ends after the first accepted protocol `hello` with the fixture identity. It includes process startup and the sandbox, not clearing the operating system file cache.
- Status, list, create, attach, prompt, and thinking changes follow the workloads in `perf/probe-e2e.mjs`. Status and list drop three request warm-ups and take each trial's median of 20 round trips. The three short prompt turns record acknowledgement, first text frame, and the time between provider emission and wire receipt. The provider emits synthetic markers every 5 ms, as in the maintained provider. This runner measures arrival on the wire, not reduction into client state or terminal paint.
- History attach loads seeded Pi v3 JSONL histories of three and 300 turns. The generator reuses the mixed-text transcript in `perf/fixtures.mjs`. The tool checks the attachment's history and its pagination cursor. Fork copies the large transcript up to its last user turn. Resume explicitly reloads that transcript and attaches from a fresh connection. Manual compaction reuses the two turns and summary input in the maintained native-compaction scenario. Prelude turns do not enter compaction timing.
- The long reply has 20,000 one-character provider deltas. The fanout case sends the same reply to four clients. The concurrent workload sends 1,600 deltas per session with 1, 4, or 16 sessions. The provider yields for 1 ms every 64 deltas so simultaneous HTTP responses can interleave. Those pauses set a floor under the wall time of a single stream: 312 one-millisecond timers for the long reply. They take about 311 ms when the fixture's Node process stays busy and about 355 ms when it idles between bursts, so a daemon that sends fewer frames can show a longer wall time for the long reply while it uses less CPU. Read daemon CPU and frames for a single stream, and wall time for the concurrent ones. The burst case sends the same 20,000 deltas with no pause, so no timer bounds it: its wall time is how fast the daemon takes a reply in, projects it and delivers it to one client. A real provider never sends that fast, so read it as throughput, not as what a user waits for. For concurrent sessions a gate releases the first delta once every provider request has arrived. The tool records elapsed time, daemon CPU seconds, and actual text frames received across all clients. It validates offsets and the final text independently for every attachment. The tool-call workload verifies 32 reads of the local synthetic fixture and a final reply.
- `/bin/ps` reads cumulative daemon CPU time and current RSS, not the JavaScript driver or the `time` wrapper. The long-stream CPU delta brackets prompt submission through the last client completion. `time -l` records the daemon's lifetime peak RSS. The table also gives RSS at hello, after one created session, and after the long stream. CPU values have the granularity of `ps` on macOS.
- Idle trials create and detach one session per daemon. The four isolated daemon and host combinations run concurrently only during these idle observations. No benchmark drives them during a 30-second window that starts after a three-second settle. CPU percentage uses one core as 100%. Values near zero can round to zero at `ps` resolution.
- Install sizes use logical, uncompressed bytes. The Rust size is the binary passed to the runner. The TypeScript total includes the Node executable and reachable production package directories for the Felan CLI and daemon, including installed platform optionals. It counts the package `files` payloads for workspace packages and excludes dev-only packages, package-manager metadata, symlinks, and filesystem allocation overhead. The sizes are static and are measured once.

`report.json` retains all trials, including warm-ups and failures. The table uses an even-sample median, nearest-rank p95, and max-minus-min spread. With ten observations, p95 is the maximum. Each case's first successful measured TypeScript outcome is the reference. Rust must reproduce the checked outcome. Frame boundaries are a separate measurement, since the original can merge adjacent text deltas. The runner reports missing, failed, and differing outcomes. It does not infer a numeric result for a failed case.

The existing `perf/` internal protocol, SQLite, history backend, synthetic transport, and `SessionFanout` benchmarks import TypeScript implementations directly. They cannot compare Rust daemon processes as written. The maintained TUI benchmark measures the additional client and PTY path. This runner imports the maintained fixture data and the comparison tools' loopback provider, host validation, and tool stubs, but starts both daemons itself so no client can reach a launcher. It does not use the fixed session-comparison or tmux roots.

## Profiles and isolation

Profiles are separate Rust runs for the long reply and 16 concurrent streams on both hosts. `sample` attaches to the verified daemon PID at a 1 ms interval for one second, and the driver sends the prompts after sampling starts. The report demangles symbols and assigns each stack sample once, to the nearest recognized subsystem. Direct wait syscalls such as `kevent` are excluded from working samples. Subsystem attribution is approximate. An allocator frame can come from several callers, and this tool does not infer time spent in a subsystem whose symbols are missing or inlined. The one-second capture can end before a long workload finishes. The raw `.sample.txt.gz` files retain the sampled stacks.

Each trial uses a private, fresh `/tmp/fpc-*` directory. The environment is built from a whitelist with a new `HOME`, agent directory, temporary directory, and XDG directories. The TypeScript loader rejects other runtime targets and redirects the TypeScript coordinator into the fixture. The daemon receives the serialized isolated target explicitly. The filesystem sandbox denies account agent paths and dotenv data. The network sandbox permits only the fixture's loopback provider port and its Unix socket. The fake credential never leaves the fixture. Shutdown checks the exact daemon PID, waits for owned process groups, and removes only the directory it created. Signals trigger cleanup. As with other runners, `SIGKILL` or loss of power can prevent it.
