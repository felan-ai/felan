# Compare daemon performance

This measures the built TypeScript daemon and the release Rust daemon through the same Unix socket client. It runs on macOS with Node 22.23.4, the repository's built TypeScript packages, and Apple's `sandbox-exec`, `ps`, `time`, `sample`, and `c++filt`. It does not rebuild TypeScript or fetch dependencies.

Both daemons deny managed dependency installs even with the packaged host. The fixture Git stub precedes the `claude` and `agy` stand-ins and the system path. No caller `PATH` or credentials pass to the measured daemon.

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

The runner checks `sysctl -n vm.loadavg` before each trial, profile, or idle round. It waits while the one-minute load is above 4 or another comparison tool holds the slot. The report lists each measured trial's starting load. To split a long run across bounded foreground commands, set `--out label --budget-seconds 105`. When the runner pauses, repeat the same command with `--resume`. The budget stops the runner from starting another step. It does not interrupt an active fixture.

For the root-thread experiment, pass `--rust-baseline /absolute/path/to/unchanged/felan-daemon` and point `--rust` at the prototype. The runner rotates TypeScript, the unchanged Rust build and the prototype at 1, 2, 4 and 8 threads within each host and trial. It keeps the active workloads and skips idle, install size and profiles. `--trials N` changes the number of measured trials without shrinking any workload.

Add `--baseline-matrix` to rotate the unchanged binary at 2, 4 and 8 threads too. The table then compares each candidate with the unchanged binary at the same thread count. Existing matrix runs keep their original schedule. Do not compare separate before and after runs to estimate a change on a shared machine.

To capture only the burst and sixteen-stream profiles on both hosts, use `--profiles-only --profile-threads 4`. The report keeps the daemon's CPU seconds and its resident memory after hello, before any session exists. These profiles are diagnostic runs, not rotated timing comparisons.

```sh
node migration/tools/perf-compare/run.mjs --rust /absolute/path/to/release/felan-daemon \
  --profiles-only --profile-threads 4 --out profile-4
```

Run `node migration/tools/perf-compare/stress.mjs --typescript --out /absolute/path/to/results/typescript.json` to record 20 rounds of 32 concurrent roots and their children. Then run it with `--rust /absolute/path/to/felan-daemon --threads 1`, a new `--out`, and `--reference` pointing to the TypeScript report. Use `--threads 8` and the one-thread report for the last comparison. Check `ps` for other comparisons before each run. Each attachment starts at its snapshot revision and each revisioned frame must advance by one. A new snapshot starts a new sequence, as in `apps/daemon/src/daemon/fanout.ts:70-98`. The checker compares final histories with only generated IDs, the isolated fixture path and wall-clock timestamps normalized. It compares attachment frame kinds without counting adjacent text chunks of the same stream. The JSON gives each first difference using zero-based round, root and position. The default limits are 25 seconds per round and 150 seconds per run. Set `--round-timeout-ms` or `--run-timeout-ms` to change them. A round timeout saves root progress, the daemon log when available and a `sample` capture or the sampling error. A caller signal or a run budget expiration records an interruption rather than a daemon failure. Resume with `--start-round N` and a new output file. Use `--rounds N` to limit a segment and repeat `--reference` to compare against several segments. `--roots N` runs fewer than 32 roots at once: with one root nothing is concurrent, so what then differs from the original does not come from load. `node migration/tools/perf-compare/stress-orders.mjs <directory> ts='^ts-1\.json$' rust='^rust-1\.json$'` lists the orders of frame kinds that the first attachment to a root and to a child received in each group of reports, with their counts, and how many of a build's orders the original also produced. Run `node --test migration/tools/perf-compare/*.test.mjs` to check the tool.

Run `node migration/tools/perf-compare/session-create.mjs --rust /absolute/path/to/felan-daemon` to time the first and the second `sessions.create` of a new daemon on the hosts `packaged` and `m1`, on both builds. `--rust-baseline` adds an unchanged Rust daemon. `--trace` logs every start of `git`, `claude` and `agy` by a daemon, and `--expect-no-repeat` fails when one of them starts twice for an unchanged file. The trace changes what is timed, so read the times of a run without it.

If a busy machine prevents a run at the default load limit of 4, set `--max-load N` to a higher one-minute load limit. Keep the same value when resuming. Each trial still records its actual starting load. A higher limit does not bypass the comparison slot.

The [initial numbers](first-run/report.md) were collected while other builds ran. [The JSON](first-run/report.json) records the TypeScript outcomes, raw trials, and profiling summaries used in that table.

The [numbers after the two performance units](after-pf2/report.md) are from 2026-12-04, commit `94fe35db`, at a load average of about 6. Of 74 time, CPU and memory metrics on the two hosts the Rust daemon is better on 69, within 3 percent on 2 and worse on 3. `sessions.list` takes 0.34 ms against 0.26 ms on the packaged host and 0.32 against 0.30 ms on the three-extension host. The wall time of the long stream on the three-extension host is 4.8 percent longer.

The [numbers of the final verification](m7/report.md) are from 2026-12-04, commit `a2be8234`, on a quiet machine, at a load average of 2.5 to 3.8. Of 76 time, CPU and memory metrics on the two hosts the Rust daemon is better on 67, within 3 percent on 3 and worse on 6. Five of the six are the wall time of a single paced stream: the long reply and the fan-out on both hosts, 10 to 37 percent longer, and one stream of 1,600 deltas on the three-extension host, 11 percent. The sixth is `sessions.list` on the packaged host, 0.264 against 0.247 ms.

The [numbers of 2026-12-11](g9/report.md) are from commit `5e930555`, a week of parity fixes later, on a quiet machine at a load average of 2.4 to 3.1. Of 76 time, CPU and memory metrics on the two hosts the Rust daemon is better on 68, within 3 percent on 2 and worse on 6, the same six kinds as before: the wall time of the long reply and of the fan-out on both hosts (11 to 28 percent longer), one stream of 1,600 deltas on the three-extension host (5 percent) and `sessions.list` on the packaged host (0.27 against 0.25 ms). On the packaged host the daemon answers its first request 64 ms after its start against 704 ms, at 56 against 193 MiB; creates a session in 39 against 96 ms; attaches to an empty session in 1.2 against 5.2 ms; takes 20,000 deltas without pauses in 192 against 442 ms, with 0.185 against 0.50 s of CPU; and runs 16 streams at once in 1.49 against 2.88 s. The samples of that run were not kept.

The same run was repeated with a build that queues one call to each subscribed extension for every published update, as the original does, against the build that made one call for a burst of updates. The two do not differ: 193.2 against 192.2 ms and 0.18 against 0.185 s for the 20,000 deltas on the packaged host, and no stream metric apart by more than its spread. So the daemon calls the extension for every update, and no difference is declared.

A scratch patch that calls `pthread_set_qos_class_self_np` did not show a clear improvement. Three full runs on 2026-12-11 gave medians of 468 ms with `user initiated`, 524 ms with no override and 508 ms with `user interactive` on the packaged host. The medians on the three-extension host were 435, 530 and 509 ms. The spread was about 150 ms in each run, and the first run started under a load of 10. The patch was dropped.

## Where a paced reply spends its time

Each row below is the median of ten full trials on 2026-12-11. The report `results/pf6-full/report.md` has the spreads and per-trial loads. All durations are in milliseconds. The wall time includes prompt submission, message completion and run idle. The last column before wall time runs from the provider's final text write to the later of the client's message-completed and run-idle frames.

| Host | Daemon | Starting load range | First to last write | 312 pauses | Last write to last frame | Wall |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Packaged | TypeScript | 3.05 to 3.85 | 394.33 | 385.87 | 16.92 | 418.23 |
| Packaged | Rust | 3.19 to 3.94 | 418.05 | 407.32 | 5.69 | 430.13 |
| Three extensions | TypeScript | 2.63 to 3.68 | 363.77 | 355.65 | 4.86 | 374.63 |
| Three extensions | Rust | 2.77 to 3.75 | 511.83 | 500.63 | 2.32 | 519.27 |

On the three-extension host, Rust's extra 144.64 ms of wall time coincided with 144.98 ms more time in the provider's pauses. Its median individual pause was 1.95 ms against 1.26 ms for TypeScript. On the packaged host the pause-total gap was 21.45 ms, but Rust still had a shorter tail after the last write. For the long reply, the median trial's p95 time from a provider write to receipt of the text that covered it was 1.16 ms for Rust against 225.24 ms for TypeScript on the packaged host, and 1.06 against 62.35 ms on the three-extension host. The original can coalesce text before the client sees it. These times do not time the daemon's HTTP reads in isolation. No HTTP write returned false and no response still needed to drain when a pause ended in either full-run paced workload.

To repeat the timer experiments with ten trials per mode, run:

```sh
node migration/tools/perf-compare/run.mjs --rust /tmp/felan-rust-target/b1/release/felan-daemon \
  --paced-only --pace shared --pace process --pace bytes --pace busy
```

`shared` runs the fixture provider and validating client in one Node process. `process` moves only the provider into a separate Node process. It passes results back after the workload. `bytes` keeps them in the same process, counts and saves incoming chunks, and replays them for validation after the provider finishes and socket traffic settles. The saved receipt timestamps give wall time without counting that replay delay. `busy` lets the preceding HTTP burst flush, then spins for 1 ms instead of using a timer. The report counts spin time and time spent yielding for I/O separately.

In `results/pf6-paced-matrix/report.md`, the shared provider's pause totals for TypeScript and Rust were 372.00 and 409.63 ms on the packaged host, and 353.55 and 440.76 ms on the three-extension host. A separate provider process narrowed the gaps to 384.05 and 388.74 ms, and 381.75 and 387.37 ms. Rust then finished the single reply in 420.26 versus 471.99 ms and 413.99 versus 457.40 ms. Busy waits brought both pause totals to about 312.02 ms and gave Rust wall times of 352.55 and 348.29 ms, compared with TypeScript's 443.14 and 412.71 ms.

In `results/pf6-byte-final/report.md`, deferring decoding left pause totals of 370.84 and 401.33 ms on the packaged host, and 360.09 and 400.65 ms on the three-extension host. The matching shared-loop totals were 373.28 and 420.97 ms, and 357.57 and 410.75 ms. No HTTP write returned false for a Rust trial in either experiment. Some TypeScript fanout trials did hit back pressure in the byte-counting or busy-wait mode. The results put the extra time in the timers when the fixture shares the client's event loop. They do not identify which part of Node or macOS scheduling causes the shared-loop effect. Read the paced workload for daemon CPU and frame counts, and the unpaced burst for throughput.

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
- The long reply has 20,000 one-character provider deltas. The fanout case sends the same reply to four clients. The concurrent workload sends 1,600 deltas per session with 1, 4, or 16 sessions. The provider yields for 1 ms every 64 deltas so simultaneous HTTP responses can interleave. The long and fanout reports retain the duration of each of the 312 pauses, timestamps for the first, last and burst-ending deltas, and receipt times of the frames that cover those writes. Receipt time is when Node sees the final socket chunk for a frame. The burst case sends the same 20,000 deltas with no pause. It measures throughput, not what a user waits for. For concurrent sessions a gate releases the first delta once every provider request has arrived. The tool records elapsed time, daemon CPU seconds, and actual text frames received across all clients. It validates offsets and the final text independently for every attachment. The tool-call workload verifies 32 reads of the local synthetic fixture and a final reply.
- `/bin/ps` reads cumulative daemon CPU time and current RSS, not the JavaScript driver or the `time` wrapper. The long-stream CPU delta brackets prompt submission through the last client completion. `time -l` records the daemon's lifetime peak RSS. The table also gives RSS at hello, after one created session, and after the long stream. CPU values have the granularity of `ps` on macOS.
- Idle trials create and detach one session per daemon. The four isolated daemon and host combinations run concurrently only during these idle observations. No benchmark drives them during a 30-second window that starts after a three-second settle. CPU percentage uses one core as 100%. Values near zero can round to zero at `ps` resolution.
- Install sizes use logical, uncompressed bytes. The Rust size is the binary passed to the runner. The TypeScript total includes the Node executable and reachable production package directories for the Felan CLI and daemon, including installed platform optionals. It counts the package `files` payloads for workspace packages and excludes dev-only packages, package-manager metadata, symlinks, and filesystem allocation overhead. The sizes are static and are measured once.

`report.json` retains all trials, including warm-ups and failures. The table uses an even-sample median, nearest-rank p95, and max-minus-min spread. With ten observations, p95 is the maximum. Each case's first successful measured TypeScript outcome is the reference. Rust must reproduce the checked outcome. Frame boundaries are a separate measurement, since the original can merge adjacent text deltas. The runner reports missing, failed, and differing outcomes. It does not infer a numeric result for a failed case.

The existing `perf/` internal protocol, SQLite, history backend, synthetic transport, and `SessionFanout` benchmarks import TypeScript implementations directly. They cannot compare Rust daemon processes as written. The maintained TUI benchmark measures the additional client and PTY path. This runner imports the maintained fixture data, host validation and tool stubs. It starts its own loopback OpenAI fixture for active work so it can time HTTP writes without changing the session comparison provider. It starts both daemons itself so no client can reach a launcher. It does not use the fixed session-comparison or tmux roots.

## Profiles and isolation

Profiles are separate Rust runs for the long reply and 16 concurrent streams on both hosts. `sample` attaches to the verified daemon PID at a 1 ms interval for one second, and the driver sends the prompts after sampling starts. The report demangles symbols and assigns each stack sample once, to the nearest recognized subsystem. Direct wait syscalls such as `kevent` are excluded from working samples. Subsystem attribution is approximate. An allocator frame can come from several callers, and this tool does not infer time spent in a subsystem whose symbols are missing or inlined. The one-second capture can end before a long workload finishes. The raw `.sample.txt.gz` files retain the sampled stacks.

Each trial uses a private, fresh `/tmp/fpc-*` directory. The environment is built from a whitelist with a new `HOME`, agent directory, temporary directory, and XDG directories. The TypeScript loader rejects other runtime targets and redirects the TypeScript coordinator into the fixture. The daemon receives the serialized isolated target explicitly. The filesystem sandbox denies account agent paths and dotenv data. The network sandbox permits only the fixture's loopback provider port and its Unix socket. The fake credential never leaves the fixture. Shutdown checks the exact daemon PID, waits for owned process groups, and removes only the directory it created. Signals trigger cleanup. As with other runners, `SIGKILL` or loss of power can prevent it.
