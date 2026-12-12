# How long the control store's lock is held

Measured by the unit PF3c on 2026-12-12 with a build that timed every acquisition of the one `ControlStore` mutex, at one thread, on the two hosts of `migration/tools/perf-compare`. Four measured trials for each host and build are pooled. The machine was busy, at a load of 4.1 to 6.5, so read the shares and the orders of magnitude, not the last digit. The instrumentation is not in the tree.

"Before" is the commit `9b176ffa`. "After" has the lock off the path of a streamed delta, which is what PF3c committed. A hold time is the time from taking the lock to releasing it, not the time spent waiting for it.

## Share of the daemon's CPU that is spent under the lock

| Workload | Three-extension host, before | after | Packaged host, before | after |
| --- | ---: | ---: | ---: | ---: |
| `stream.concurrent-16` | 40.0% | 24.4% | 19.4% | 13.4% |
| `stream.long` | 40.5% | 5.0% | 36.5% | 5.8% |
| `tools.many` | 51.3% | 45.2% | 25.9% | 25.1% |

The window of each workload includes creating and attaching its sessions, which is most of what is left under the lock for the streams. Moving the validation and the digest of the catalog out of the timer's hold took the concurrent workload to 22.6% and 11.4% in a later pair of trials.

## What holds the lock, after the change

Each cell is acquisitions / total ms / median µs / 99th percentile µs / longest µs. Rows with less than 5 ms in total on both hosts are left out.

### `stream.concurrent-16` (16 sessions, 1,600 deltas each, four trials)

| Operation | Three-extension host | Packaged host |
| --- | ---: | ---: |
| A delta, before the change | 102,400 / 341.6 / 3.3 / 4.1 / 47 | 102,400 / 349.2 / 3.3 / 4.5 / 67 |
| A delta, after | 0 | 0 |
| Commands | 256 / 131.6 / 98 / 11,690 / 22,261 | 256 / 61.2 / 123 / 826 / 849 |
| Session lifecycle | 320 / 106.5 / 277 / 1,225 / 2,114 | 320 / 216.2 / 379 / 13,959 / 14,178 |
| Admission | 1,024 / 102.3 / 29 / 349 / 404 | 1,024 / 102.2 / 29 / 361 / 489 |
| Timer refresh | 599 / 95.4 / 147 / 245 / 342 | 750 / 204.0 / 204 / 776 / 914 |
| Other uses of the projection's state | 128 / 13.3 / 88 / 218 / 264 | 2,580 / 110.6 / 38 / 181 / 310 |
| Attach | 192 / 24.6 / 27 / 508 / 530 | 192 / 33.5 / 27 / 621 / 985 |
| `agent_start` | 64 / 15.1 / 227 / 346 / 346 | 64 / 17.4 / 271 / 433 / 433 |
| Executions | 256 / 15.3 / 55 / 125 / 148 | 256 / 15.5 / 56 / 119 / 123 |
| History service | 0 | 428 / 11.9 / 25 / 61 / 138 |
| Projection start | 64 / 6.3 / 96 / 170 / 170 | 64 / 10.7 / 161 / 229 / 229 |
| Remote | 64 / 5.7 / 83 / 154 / 154 | 64 / 6.2 / 91 / 199 / 199 |
| Server | 192 / 5.1 / 26 / 45 / 59 | 192 / 5.2 / 27 / 36 / 40 |

### `stream.long` (one session, 20,000 deltas, four trials)

| Operation | Three-extension host | Packaged host |
| --- | ---: | ---: |
| A delta, before the change | 80,000 / 284.9 / 3.5 / 5.5 / 142 | 80,000 / 284.0 / 3.5 / 4.9 / 71 |
| A delta, after | 0 | 0 |
| Timer refresh | 55 / 12.2 / 218 / 332 / 332 | 55 / 17.3 / 296 / 597 / 597 |
| Session lifecycle | 20 / 6.7 / 283 / 1,162 / 1,162 | 20 / 11.3 / 370 / 1,831 / 1,831 |
| Admission | 64 / 6.5 / 29 / 360 / 360 | 64 / 6.7 / 36 / 434 / 434 |

### `tools.many` (one session, 64 tool calls, four trials)

| Operation | Three-extension host | Packaged host |
| --- | ---: | ---: |
| Eviction checks | 622 / 41.7 / 68 / 113 / 157 | 614 / 41.5 / 69 / 99 / 125 |
| Commands | 16 / 33.4 / 107 / 8,615 / 8,615 | 16 / 34.8 / 104 / 8,751 / 8,751 |
| Other uses of the projection's state | 299 / 25.9 / 31 / 292 / 419 | 473 / 40.2 / 36 / 352 / 441 |
| Admission | 64 / 7.4 / 31 / 491 / 491 | 64 / 7.2 / 28 / 441 / 441 |
| Session lifecycle | 20 / 7.1 / 246 / 1,472 / 1,472 | 20 / 9.8 / 296 / 1,316 / 1,316 |

## What this says for more than one thread

A stream no longer queues for the lock. What is left are short holds at the edges of a message and of a run, the timer every 25 ms of a streaming session at 0.15 to 0.3 ms, and a few long ones: a command holds the lock for up to 22 ms and opening a session for up to 14 ms. While one of those runs, a worker that needs the store for another root waits. Tool calls do real work in the store, so a workload of tool calls keeps a quarter to a half of its CPU under the lock and gains less from threads than a stream does. If the worker threads show waiting on this lock, the long holds of commands and of the session lifecycle are where to look first, and the 622 eviction checks of one tool run next.
