# First upload after enabling sharing

## Conclusion

The first upload needs paced backfill work before release, not an extra HTTP request rate limit. At 5,000 roots, initial backfill blocks the event loop for 25.75 seconds at the median and 26.17 seconds at the maximum. At 1,000 roots it still blocks for 4.63 seconds at the median. A daemon cannot handle client requests or timers during that work.

Publication requests are already serial. Every run had at most one publication request in flight. The 5,000-root case reached two total requests in flight only because heartbeats or command claims overlapped a publication. All sessions and source messages reached the fake platform with no observed failure or retry. These runs give no evidence that another network request limit would help.

`applySharing` schedules resident sessions' backfills through microtasks. Each `performBackfill` reads the snapshot, prepares history and commits the outbox synchronously. The microtask batch delays the next event-loop turn. The separate initial-turn timer measured the same stall as the event-loop histogram. `publish` then awaits each session's publication. The ADR's description that every upload starts at once applies to backfill preparation, not concurrent HTTP publication.

A separate change should bound backfill work per event-loop turn and yield between batches. Then repeat this benchmark before setting any platform request-rate policy. This task changes no production code. The fake platform cannot establish whether a real deployment needs an account-wide or multi-host rate limit.

## Results

Measured on 2026-12-21 on a MacBook Pro, model `Mac17,8`, Apple M5 Pro, arm64, 18 logical CPUs and 48 GiB RAM. The machine ran macOS 26.6.2, build `25G83`, Darwin 25.6.0, Node.js v22.23.4 and pnpm 9.15.5. The base commit was `fb3021964b46873f8ee6e8a484e4df315e0f462d`. The benchmark and concurrent step 2 work were uncommitted. The already-paired sharing transition does not depend on the pairing-default change.

Each size ran three times in a fresh single-worker process. All six final runs passed. The jobs ran sequentially, and the launcher waited for another client test job between the first and second 5,000-root runs. The tables exclude exploratory runs. MiB means 1,048,576 bytes.

| Metric | 1,000 roots median | 1,000 roots max | 5,000 roots median | 5,000 roots max |
| --- | ---: | ---: | ---: | ---: |
| Time to full acknowledgement, seconds | 15.779 | 16.230 | 86.631 | 87.175 |
| Final platform acknowledgement, seconds | 15.711 | 16.161 | 86.235 | 86.724 |
| Time to first publication request, seconds | 4.673 | 4.804 | 26.049 | 26.507 |
| Initial-turn timer delay, seconds | 4.621 | 4.751 | 25.734 | 26.167 |
| CPU user plus system, seconds | 10.105 | 10.476 | 57.227 | 57.653 |
| Baseline RSS, MiB | 237.531 | 237.594 | 692.219 | 706.516 |
| Upload peak RSS, MiB | 238.953 | 239.484 | 698.719 | 714.656 |
| Upload RSS increase over baseline, MiB | 1.422 | 2.109 | 6.500 | 8.141 |
| Baseline used heap, MiB | 120.090 | 120.105 | 520.106 | 588.522 |
| Upload peak used heap, MiB | 141.476 | 141.609 | 561.913 | 615.050 |
| Upload used heap increase over baseline, MiB | 21.504 | 21.547 | 32.238 | 41.807 |
| Process-lifetime peak RSS, MiB | 239.047 | 239.578 | 714.781 | 733.531 |
| Event-loop delay p50, milliseconds | 10.748 | 10.945 | 11.764 | 11.846 |
| Event-loop delay p99, milliseconds | 23.314 | 24.543 | 23.986 | 24.052 |
| Event-loop delay maximum, milliseconds | 4,626.317 | 4,810.867 | 25,753.027 | 26,172.457 |
| RPC requests | 1,008 | 1,008 | 5,012 | 5,012 |
| Request-body bytes | 32,510,662 | 32,510,662 | 163,305,029 | 163,305,029 |
| Maximum requests in flight | 1 | 1 | 2 | 2 |
| Maximum publications in flight | 1 | 1 | 1 | 1 |
| Failed requests | 0 | 0 | 0 | 0 |
| Retried requests | 0 | 0 | 0 | 0 |

The p99 does not describe the initial stall: a single long stall is fewer than one percent of histogram samples. The maximum and the initial-turn timer show it. Memory varies across fresh workers, so the table records the baseline as well as the peak instead of attributing all resident memory to uploading.

| Store | Sessions acknowledged | Source messages acknowledged | Events acknowledged | Transcript bytes | RPC breakdown in every run |
| --- | ---: | ---: | ---: | ---: | --- |
| 1,000 roots and eight children | 1,008 | 11,996 | 16,036 | 29,673,021 | 1,008 publications |
| 5,000 roots and eight children | 5,008 | 60,420 | 80,460 | 149,078,558 | 5,008 publications, two heartbeats, two command claims |

Per-run measurements preserve the spread behind the aggregates.

| Roots | Run | Full acknowledgement, seconds | Initial-turn delay, seconds | Maximum event-loop delay, seconds | Peak RSS, MiB | Peak used heap, MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 1 | 16.230 | 4.751 | 4.811 | 238.953 | 141.194 |
| 1,000 | 2 | 15.779 | 4.621 | 4.626 | 239.484 | 141.476 |
| 1,000 | 3 | 15.760 | 4.580 | 4.584 | 238.953 | 141.609 |
| 5,000 | 1 | 87.175 | 25.734 | 25.753 | 698.719 | 561.913 |
| 5,000 | 2 | 85.628 | 26.167 | 26.172 | 668.922 | 493.967 |
| 5,000 | 3 | 86.631 | 25.028 | 25.032 | 714.656 | 615.050 |

## Method

This benchmark measures the upload path behind `/remote share all`, as required by [ADR 0056](../decisions/0056-share-every-session-when-a-machine-pairs.md). It starts an already-paired `RemoteConnector` with `share: on-request`, waits for registration and command subscription, then calls `configure({ action: 'share', share: 'all' })`. Pairing and token exchange are outside the measured interval.

The test uses the real `DaemonControlStore`, SQLite database, `SessionRegistry`, `SessionProjection`, JSONL `SessionManager`, outbox and `PlatformClient`. The lifecycle fixture supplies idle synthetic sessions instead of model providers or extensions. Store and outbox writes retain production durability. The performance configuration does not set `FELAN_TEST_SKIP_FSYNC`.

Each store has 1,000 or 5,000 root sessions and eight children. All sessions remain resident for the upload measurement. A xorshift generator starts at seed `5691408`. Each session has two to four turns. Each turn has a user message, an assistant tool call, a tool result and an assistant answer. User text varies between 80 and 768 characters, assistant text between 128 and 2,048, and tool output between 512 and 12,288. Fixed descriptive prefixes add a few characters. The real publication code applies its 4,096-character tool-output limit. Session IDs and private temporary paths vary, but the history-size sequence repeats.

An in-process fake Supabase client posts JSON RPC bodies through an injected fake `fetch`. The real `PlatformClient` validates publications before the fake endpoint checks contiguous event sequences and acknowledges the last sequence. The fake retains only counters, sequence acknowledgements and request identities, not uploaded histories. Realtime subscription succeeds without a socket. Each RPC waits at least 5 ms before it responds. No real platform, database server or network is involved.

The measured interval starts immediately before the sharing configuration and ends after the platform has acknowledged every session, all requests have settled, and the real outbox has no pending events. The test verifies each session's source-message count, final outbox cursor and indexed host. It also reports the final fake-platform acknowledgement time separately. The completion poll runs every 25 ms. Setup, final assertions and cleanup are outside the reported interval.

Memory means the Vitest worker's memory, including the fixture and fake platform. The test samples RSS and used heap every 10 ms and at request and backfill boundaries, at most once per 10 ms. Boundary samples also run during synchronous backfill work. Shorter allocation peaks may escape sampling. Baseline memory follows fixture setup and connector registration. The output also includes the process-lifetime RSS high-water mark, which includes setup and is not an upload-only measurement.

`monitorEventLoopDelay` uses 10 ms resolution. A 25 ms wait arms it before sharing changes. Its histogram includes that short idle interval. The test reports p50, p99 and maximum delay in milliseconds. A zero-delay timer scheduled just before configuration separately records the initial event-loop stall. CPU time comes from `process.cpuUsage` for the worker over the measured interval. Both include benchmark instrumentation.

Request counts include every RPC during the interval, including heartbeats and command claims if their timers fire. Bytes count UTF-8 JSON request bodies only, without headers, response bodies, TLS or websocket traffic. Maximum in-flight requests include all RPCs; publication concurrency is also reported separately. A repeated session and sequence-range request counts as a retry. The fake injects no failures or throttling, so zero failures does not establish production reliability.

## Reproduce

Use Node.js 22.23.4 and pnpm 9.15.5. Run on an otherwise idle machine, with no other test or build job at the same time. Run every measurement in a fresh Vitest process to avoid heap and allocator carryover between sizes or repetitions.

```sh
pnpm --filter @felan-ai/session-protocol build
pnpm --filter @felan-ai/daemon build
pnpm --filter @felan-ai/daemon type-check
for roots in 1000 5000; do
  for run in 1 2 3; do
    scripts/test-isolated.sh pnpm test:perf \
      apps/daemon/test/remote-first-upload.perf.test.ts \
      --maxWorkers=1 --testNamePattern="$roots root sessions"
  done
done
scripts/test-isolated.sh pnpm test:perf \
  apps/daemon/test/remote-first-upload.perf.test.ts \
  --maxWorkers=1 --testNamePattern='evicted histories'
```

The test prints one JSON record per measurement. Its body timeout is 16 minutes including setup, and cleanup has a separate three-minute timeout. It has no performance pass/fail budget. The main assertions check complete acknowledgement, contiguous sequences, per-session message counts, no pending events, and no observed failure or retry. `vitest.perf.config.ts` selects `*.perf.test.ts`; the daemon's default configuration excludes that suffix. The helper is not a test file.

## Nonresident sessions

The separate probe creates four roots and eight children, evicts them, enables sharing, and observes no publication during a one-second settling interval. Status still counts all 12 as shared. Restoring one root causes exactly that root to upload; the other 11 remain unpublished.

This agrees with `backfill` and `performBackfill` in `apps/daemon/src/remote/connector.ts`, which return when `registry.binding(session)` is absent. A restarted daemon's historical sessions therefore do not all upload just because sharing changes to `all`. The large-store measurements deliberately keep every session resident so that all histories can traverse today's path. They do not establish that pairing uploads an arbitrary persisted store. This gap in the ADR's wording needs a separate production decision or fix.

## Verification

- All six measured runs and the nonresident-session probe passed through the exact isolated commands above, with one worker and no concurrent benchmark jobs.
- `pnpm --filter @felan-ai/session-protocol build`, `pnpm --filter @felan-ai/daemon build` and `pnpm --filter @felan-ai/daemon type-check` passed.
- An explicit TypeScript check of both new test files passed. The daemon's normal type-check includes only `src/**/*.ts`.
- `scripts/test-isolated.sh pnpm test -- --project @felan-ai/daemon --maxWorkers=2` passed with 103 test files passed and one skipped, 1,914 tests passed and 63 skipped. The new performance test did not run in that suite.
- The first development probe failed because one eviction pass leaves parents resident until their children evict. The corrected probe uses two passes and passes.
- Exploratory measurements exposed a histogram setup error. Resetting the event-loop histogram after arming it hid the initial stall. The final test preserves the anchor and records an independent initial-turn timer. Exploratory measurements are not part of the final three-run aggregates.

## Assumptions and limits

- All-resident sessions are an upload stress case, not a normal restarted daemon. The lifecycle fixture avoids model and extension startup overhead. It still uses actual histories and the daemon's upload code.
- The fake's 5 ms delay represents a fast endpoint. It does not model WAN round trips, bandwidth, Postgres work, contention, HTTP connection pooling, platform quotas or multiple machines pairing together.
- Histories contain text and tool calls only. They do not model images, long sessions, task-detail batches, active text streams or concurrent user changes.
- The measurement includes synchronous initial backfill and upload work. A network request limit and a backfill work limit address different costs.
- The benchmark must not alter upload behavior. Any production defect belongs in a separate change.

## After pacing

Each slice attempts at most eight resident sessions. It starts another session only if fewer than 20 ms have elapsed. A synchronous backfill can cross the time budget, since the daemon still writes each session's initial outbox in one commit. The time budget gives sockets and timers regular turns. The count cap also limits cheap attempts, including ones that skip a session. The first slice still waits for the current projection refresh to return. Later slices use a timer to yield to the event loop.

When sharing changes to `all`, sessions without remote records have no share marker to update. The connector queues resident candidates and checks their sharing rules when their slice runs. It skips evicted sessions until they become resident and cancels outstanding slices on stop or logout. This does not change what the daemon publishes or its per-session event order.

The rerun keeps the full-interval histogram and the first-turn timer for comparison with the baseline. A second histogram starts when the first-turn timer fires. It measures the rest of the upload separately from the configuration turn, which also includes computing the reply status. The benchmark times each scheduled connector callback that commits at least one backfill. This measures continuation slices directly, without counting publication callbacks or the first slice.

The paced runs used the same machine, base commit, Node version and durable fixture as the baseline. Each size ran three times. The numbers below are the median and maximum across the three runs.

| Roots | Measurement | Before, median / max | After, median / max |
| ---: | --- | ---: | ---: |
| 1,000 | Full acknowledgement, seconds | 15.779 / 16.230 | 15.075 / 15.276 |
| 1,000 | First publication, milliseconds | 4,673 / 4,804 | 53.267 / 55.973 |
| 1,000 | Initial-turn delay, milliseconds | 4,621 / 4,751 | 46.737 / 49.148 |
| 1,000 | Event-loop p99, milliseconds | 23.314 / 24.543 | 37.618 / 39.223 |
| 1,000 | Maximum event-loop delay, milliseconds | 4,626.317 / 4,810.867 | 59.507 / 60.850 |
| 1,000 | Maximum continuation cost, milliseconds | Not measured | 36.552 / 39.019 |
| 5,000 | Full acknowledgement, seconds | 86.631 / 87.175 | 79.843 / 79.951 |
| 5,000 | First publication, milliseconds | 26,049 / 26,507 | 159.737 / 204.181 |
| 5,000 | Initial-turn delay, milliseconds | 25,734 / 26,167 | 151.370 / 197.738 |
| 5,000 | Event-loop p99, milliseconds | 23.986 / 24.052 | 35.095 / 35.226 |
| 5,000 | Maximum event-loop delay, milliseconds | 25,753.027 / 26,172.457 | 249.168 / 266.207 |
| 5,000 | Maximum continuation cost, milliseconds | Not measured | 39.946 / 68.171 |

The worst full-interval pause fell from 26.17 s to 266 ms at 5,000 roots. Median acknowledgement time fell by 4.5% at 1,000 roots and 7.8% at 5,000. The post-initial histogram saw the same maximum as the full-interval histogram in all six runs. At 5,000 roots, the 266 ms full-interval maximum is still longer than the 68 ms longest continuation. The benchmark does not identify the source of the remaining peak. The slice budget bounds when the connector starts another backfill, not the cost of other work in the upload interval.

Median sampled peak RSS rose from 238.953 MiB to 264.844 MiB at 1,000 roots and from 698.719 MiB to 966.969 MiB at 5,000. At 5,000 roots, the median increase over each run's own baseline rose from 6.500 MiB to 241.469 MiB. The benchmark does not identify which allocations account for the difference.

Every run acknowledged the same sessions, source messages and events as its baseline. Request counts and bytes were unchanged. Publication concurrency stayed at one, with no failed or retried requests. The residency probe again found zero uploads for 12 evicted sessions, then one upload after restoring one session.

To reproduce the paced measurements, use the commands in [Reproduce](#reproduce) with `--maxWorkers=2` instead of `--maxWorkers=1`. Each command selects one case in one test file, so Vitest still runs it in one worker. Run the six measurements in sequence and run the evicted-histories probe afterward.
