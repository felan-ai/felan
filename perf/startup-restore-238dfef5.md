# Daemon startup, idle memory and restore: 238dfef5 against the follow-up changes

Measured on 2026-12-18 with the maintained suite (`node perf/run.mjs startup` and `node perf/run.mjs restore`, full mode) on an Apple M5 Pro, macOS 26, Node 22.23.4. "Before" is an untouched build of commit `238dfef5` in a separate directory with the same `perf/` files copied in. "After" is the working tree that follows it. Runs alternated between the two builds. Every number is from an isolated synthetic daemon. Numbers marked "real store" come from read-only measurements of one developer store and report counts, sizes and timings only.

## Startup with an empty store

Ten launches per run, two runs per build. Values are the p50 of each run. "One TypeBox" is the working tree after every package moved to the TypeBox version Pi uses.

| Metric | Before | After | One TypeBox |
| --- | --- | --- | --- |
| Daemon process start to client connected | 547, 536 ms | 487, 472 ms | 413, 416 ms |
| Connect helper entry to connected | 864, 850 ms | 837, 791 ms | 680, 689 ms |
| RSS at hello | 194.2, 194.3 MiB | 174.6, 174.3 MiB | 165.7, 165.8 MiB |
| heapUsed at hello | 81.4, 81.5 MiB | 71.2, 71.3 MiB | 51.9, 51.2 MiB |
| heapUsed after forced GC | 66.5, 66.6 MiB | 50.0, 50.0 MiB | 45.0, 45.0 MiB |
| Modules loaded before hello | 3,131 | 2,732 | 2,068 |
| Module source loaded before hello | 17,466 KiB | 12,845 KiB | 12,043 KiB |
| TypeBox versions loaded | 2 | 2 | 1 |

## Restore after a restart

25 registered sessions with 66.8 MiB of transcripts (16 of 300 KiB, 6 of 2 MiB, 2 of 10 MiB, 1 of 30 MiB). After the relaunch every session attaches at the same time over its own connection and reads its history to the start. Three runs per build. These runs predate the move to one TypeBox version.

| Metric | Before | After |
| --- | --- | --- |
| Daemon start to connected with the registered store | 624, 609, 616 ms | 509, 502, 519 ms |
| Attach and read every history, wall time | 3,129, 3,343, 3,170 ms | 2,820, 2,790, 2,810 ms |
| Daemon CPU in that window | 2.81, 3.03, 2.89 s | 2.43, 2.39, 2.52 s |
| Peak RSS in that window | 550, 546, 535 MiB | 495, 503, 506 MiB |
| RSS five seconds later, sessions attached | 502, 511, 503 MiB | 468, 490, 485 MiB |
| heapUsed after forced GC, sessions attached | 226.6, 226.5, 226.5 MiB | 210.1, 210.1, 210.2 MiB |
| RSS after eviction and forced GC | 196, 191, 195 MiB | 132, 172, 166 MiB |
| heapUsed after eviction and forced GC | 74.1, 73.4, 73.4 MiB | 58.3, 58.3, 57.1 MiB |

## Component benchmarks

From the opt-in tests run by `pnpm test:perf`. The control-store rows use a synthetic store of 3,000 sessions, 35,000 projections, 649 resources and 459 requests.

| Operation | Before | After | Test |
| --- | --- | --- | --- |
| Open the control store | 788 ms | 455 ms | `control-store-load.perf.test.ts` |
| Recover it | 95 ms | 5 ms | same |
| List every session row, per call | 8.03 ms | 0.065 ms | same |
| One `updateSession` commit | 1.44 ms | 0.43 ms | same |
| List 300 finished children after a restart | 281 ms | 24 ms | `execution-summaries.perf.test.ts` |
| Project a history of large tool results | 110 ms | 64 ms | `daemon-projection.perf.test.ts` |

## What the profiles showed

Startup CPU profile of the "before" build, from process start to hello, 653 ms busy with the profiler on:

| Category | Time |
| --- | --- |
| Module resolve, read and link | 292 ms |
| Module compile | 156 ms |
| Module top-level evaluation | 88 ms |
| Daemon startup work | 76 ms |
| Garbage collection | 26 ms |

Idle heap of the "before" build by sampling heap profile after forced GC, 66.6 MiB sampled live: 48.9 MiB was allocated by the module loader (source text, compiled code, module records) and 17.5 MiB by package code.

Restore heap profile of the "before" build, taken while the suite still attached over one connection, 167 MiB sampled live with 25 sessions attached: 139 MiB was allocated by `parseSessionEntryLine` in `@earendil-works/pi-coding-agent`, the parsed transcript the session manager keeps. `apps/daemon` accounted for 6.4 MiB.

Restore CPU profile of the "before" build from the same earlier suite version, 3.08 s busy including the relaunch: `SessionProjection.history` 717 ms inclusive, `sanitizeMessage` 509 ms, `parseSchema` 464 ms, `encodeFrame` 205 ms. The two `bytes()` helpers that serialized values to measure them took 483 ms of self time.

Real store: 2,928 session rows, 34,396 projections and 17 MiB of row text. Replaying the "before" load path on it took 1.1 to 1.2 s and raised peak RSS by 165 MiB, with the schema validation run twice (369 and 336 ms). A whole-state copy took 42 ms per call and a copy of every session row 20 ms per call. The most recent root session had a 59.8 MiB transcript and 571 finished children with 533.5 MiB of transcripts; listing its executions with a cold summary cache took 2.0 s in one synchronous pass and raised RSS by about 300 MiB.

## What changed

- The control store validates its state once per load, repairs it in linear time, and recovers without copying the whole state.
- Store reads return frozen shared views. No production path clones the whole state.
- A commit visits and validates only rows that changed when no row moved, was added or was removed.
- Finished child summaries are kept in a bounded cache file, `execution-summaries.json`, so a restart does not re-read child transcripts.
- A history message is serialized once to measure it, and a snapshot reuses the sizes of its history entries.
- Four dependency graphs load on first use: the HTML extraction libraries of `ext-web-access`, the MCP client and zod, `@supabase/supabase-js`, and the generated report application of `ext-insights`.
- Every workspace package uses TypeBox 1.3.27, the version `@earendil-works/pi-coding-agent` pins, so one copy loads. The session protocol enforces its own string and array rules, because the two TypeBox versions decide differently for strings with variation selectors and for arrays with holes.
- `apps/felan/test/daemon-startup-modules.test.ts` fails when one of those libraries loads at startup again, when the loaded TypeBox versions differ from the pinned one, or when the module count grows by 5%.

## Measured and not adopted

Node's module compile cache for the daemon. With a warm cache the daemon connected in 505 ms against 570 ms, and RSS at hello rose by 19 MiB.

## Remaining contributors

1. TypeBox itself, 668 of the 2,068 modules.
2. The root index of `@earendil-works/pi-coding-agent` loads interactive and TUI code, undici, yaml, semver, lovely-mermaid and highlight.js. The package exports only its root and `./rpc-entry`.
3. The parsed transcript Pi keeps for each loaded session. Peak RSS during restore grows about 5.5 MiB per MiB of transcript.
4. `parseControlState` still takes one interpreted schema pass over the whole state, about 370 ms on the real store.
5. Session rows keep each subagent's prompt. On the real store that is 6.8 of 10.6 MiB of session row text.
6. Sessions loaded without a client are evicted by idle time only. There is no cap on how many stay loaded.
7. Each history page is validated per message and again as a whole response before it is encoded.
8. `control.sqlite` on the real store is 193 MiB on disk with 164 MiB of free pages. This costs disk space, not memory.

## A limit the restore suite must respect

An earlier version of this suite attached every session over one client connection. Three of about twenty full runs then ended with "Worker exited 13" in the attach window. The daemon caps unsent data at 32 MiB per connection (`LIMITS.unsentBytes`) and closes a connection that exceeds it so the client resyncs. Twenty-five concurrent snapshot and history responses on one connection can exceed that cap, and the perf client's reconnect timers do not keep the worker alive, so its pending requests never settled. The suite now opens one connection per session, as reconnecting clients do, and the six runs in the table above completed. A worker that exits with code 13 prints the step it was in, and a failed suite keeps the end of its daemon's `stderr.log`.
