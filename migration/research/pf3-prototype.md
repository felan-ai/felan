# Root session threads prototype

The scratch clone starts at `757bb7ae8bd8800fb6776223a8fabe74bda0578b`. Both release binaries are built with the same Cargo target directory and toolchain. The comparison uses the unchanged release built from that clone, not the previously built verification binary.

## Design

The daemon keeps the Unix listener, socket reader and writer, request admission, host lifecycle, and a single registry, store and broker. When `FELAN_DAEMON_THREADS` exceeds 1, each worker has its own current-thread Tokio runtime. A hash of the root session ID chooses the worker. A child resolves the root ID from the resident entry or the store. A new copy or import gets its own worker when its transcript yields the new root ID. With the variable absent or set to 1, the daemon does not make a worker runtime or hand off work.

The prototype moves session activation, session command handlers, attachments, and held-run restoration to the root runtime. A command admitted on main reaches the worker only after its existing admission lane allows it. Prompt work still waits for the response gate. An attach queues the response and native header before the worker can poll the next session task. The socket writer drains the existing output queue on main. Connection affinity was not selected: one connection can attach to multiple roots, and routing its writes by root would confound the measurement and need a new output order.

The change in `pf3-prototype.patch` is a measurement patch, not a rollout proposal. The existing coordination locks remain shared. There is no explicit ordering across producers on different runtimes. See the findings below before using this design outside a fixture.

## Active workload measurements

See [the runner report](../tools/perf-compare/results/pf3b-matrix/report.md) and its `report.json`. The run used Node 22.23.4, three full measured trials per host and build, and one warm-up per host and build. It rotated the builds within each host and trial, one daemon at a time, and did not build during a measurement. The machine was busy, so the load limit was 16 instead of the default 4. Loads below are the one-minute averages before the three measured trials in trial order. The runner recorded 44 TypeScript outcomes. All 660 measured Rust observations matched those outcome checks. No warm-up or measured workload failed. These checks compare stream text and offsets, not frame boundaries.

Each stream cell is median wall time in ms / daemon CPU in seconds / text frames. TypeScript remains the outcome oracle and is included for context.

| Host | Build | Loads | 1 session | 4 sessions | 16 sessions |
| --- | --- | --- | ---: | ---: | ---: |
| m1 | typescript | 7.44, 6.68, 7.27 | 41.35 / 0.05 / 12 | 157.67 / 0.18 / 7 | 631.82 / 0.69 / 20 |
| m1 | baseline | 7.93, 6.79, 7.25 | 36.10 / 0.02 / 142 | 75.87 / 0.08 / 2169 | 358.17 / 0.34 / 17071 |
| m1 | rust-1 | 7.70, 7.25, 7.25 | 35.56 / 0.02 / 142 | 75.97 / 0.08 / 2169 | 349.25 / 0.34 / 17085 |
| m1 | rust-2 | 7.70, 7.07, 7.38 | 34.54 / 0.04 / 765 | 93.74 / 0.15 / 5406 | 431.06 / 0.67 / 24867 |
| m1 | rust-4 | 7.48, 6.74, 7.43 | 37.45 / 0.04 / 730 | 111.84 / 0.18 / 4666 | 426.13 / 0.84 / 23669 |
| m1 | rust-8 | 7.44, 6.68, 7.56 | 38.13 / 0.05 / 750 | 99.90 / 0.19 / 4536 | 446.89 / 0.94 / 22764 |
| packaged | typescript | 8.02, 7.24, 7.18 | 62.52 / 0.07 / 6 | 316.17 / 0.38 / 6 | 3098.88 / 3.28 / 18 |
| packaged | baseline | 7.95, 7.40, 7.36 | 42.98 / 0.03 / 144 | 173.64 / 0.18 / 2176 | 1636.56 / 1.09 / 16946 |
| packaged | rust-1 | 7.71, 6.64, 7.41 | 40.04 / 0.03 / 143 | 174.72 / 0.18 / 2181 | 1727.24 / 1.13 / 16949 |
| packaged | rust-2 | 7.98, 6.43, 7.45 | 40.75 / 0.06 / 779 | 125.69 / 0.22 / 4444 | 798.60 / 1.36 / 24800 |
| packaged | rust-4 | 7.66, 6.56, 7.49 | 43.30 / 0.06 / 751 | 168.69 / 0.32 / 4626 | 572.70 / 1.54 / 22767 |
| packaged | rust-8 | 7.84, 6.91, 7.45 | 43.24 / 0.07 / 823 | 143.67 / 0.30 / 4186 | 595.88 / 1.69 / 21052 |

Single-session wall times are in ms. The two stream entries also give daemon CPU in seconds and text frames.

| Host | Build | Loads | Start | Create | Attach | Long reply | Burst | `sessions.list` |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| m1 | typescript | 7.44, 6.68, 7.27 | 1001.87 | 55.80 | 4.63 | 387.97 / 0.51 / 6 | 379.93 / 0.41 / 3 | 0.376 |
| m1 | baseline | 7.93, 6.79, 7.25 | 64.67 | 30.70 | 1.27 | 384.13 / 0.18 / 1781 | 176.73 / 0.16 / 1696 | 0.315 |
| m1 | rust-1 | 7.70, 7.25, 7.25 | 62.26 | 23.31 | 0.94 | 375.34 / 0.18 / 1777 | 179.95 / 0.16 / 1696 | 0.301 |
| m1 | rust-2 | 7.70, 7.07, 7.38 | 62.98 | 23.07 | 0.92 | 397.72 / 0.29 / 8608 | 227.62 / 0.27 / 8673 | 0.278 |
| m1 | rust-4 | 7.48, 6.74, 7.43 | 62.23 | 28.46 | 1.01 | 388.74 / 0.44 / 9446 | 264.24 / 0.41 / 9580 | 0.406 |
| m1 | rust-8 | 7.44, 6.68, 7.56 | 68.85 | 28.39 | 0.99 | 397.79 / 0.45 / 9359 | 269.19 / 0.42 / 9644 | 0.302 |
| packaged | typescript | 8.02, 7.24, 7.18 | 1097.67 | 114.41 | 6.05 | 457.89 / 0.67 / 6 | 477.07 / 0.55 / 2 | 0.264 |
| packaged | baseline | 7.95, 7.40, 7.36 | 118.10 | 78.99 | 1.68 | 366.12 / 0.19 / 1780 | 197.23 / 0.20 / 1697 | 0.279 |
| packaged | rust-1 | 7.71, 6.64, 7.41 | 62.52 | 49.28 | 1.29 | 373.66 / 0.20 / 1783 | 191.22 / 0.18 / 1697 | 0.329 |
| packaged | rust-2 | 7.98, 6.43, 7.45 | 65.12 | 60.05 | 1.30 | 392.11 / 0.43 / 9602 | 285.16 / 0.44 / 9356 | 0.416 |
| packaged | rust-4 | 7.66, 6.56, 7.49 | 61.80 | 48.27 | 1.23 | 354.20 / 0.51 / 9415 | 313.87 / 0.49 / 9421 | 0.281 |
| packaged | rust-8 | 7.84, 6.91, 7.45 | 61.22 | 46.68 | 1.25 | 380.96 / 0.48 / 9545 | 278.29 / 0.43 / 9431 | 0.297 |

At 16 streams, four workers cut the packaged median from 1,637 to 573 ms, about 2.86 times as fast. Daemon CPU rose from 1.09 to 1.54 s. The three-extension host took 426 ms instead of 358 ms, with 0.84 instead of 0.34 s of CPU. Trial two had the biggest mismatch in the packaged starting loads, 7.40 for baseline and 6.43 to 6.91 for the prototype. Trial three repeated the comparison at 7.36 for baseline and 7.41 to 7.49 for the prototype. The 16-session four-worker times in that round were 1,637 vs 571 ms on packaged and 368 vs 416 ms on m1, at m1 loads 7.25 vs 7.43. These numbers do not estimate latency on a quiet machine.

The prototype did not meet the single-session budget. The four-worker median burst rose from 177 to 264 ms on m1 and from 197 to 314 ms on packaged. The packaged startup median is not a credible speedup: the unchanged build's spread was large and the one-thread prototype uses the same scheduler. The output scheduler (`crates/felan-daemon/src/server/output.rs:20-30,254-279` at the cloned commit) yields once and drains whatever is queued. With the writer on main and the producer on a worker, that yield no longer batches a producer's ready tasks. The larger frame counts match that mechanism. The run did not isolate the cost of smaller batches from lock contention or cross-runtime wakes.


## Session recordings

No recording was changed or added. These are matches against the existing TypeScript recordings, with the comparison tool's existing rules.

| Host | Prototype with 1 thread | Load | Prototype with 4 threads | Load |
| --- | ---: | ---: | ---: | ---: |
| m1 | 42/42 | 6.03 | 39/42 | 7.03 |
| k4 | 56/56 | 3.54 | 53/56 | 5.17 |
| packaged | 11/11 | 5.81 | 11/11 | 5.88 |
| Total | 109/109 | | 103/109 | |

Each differing host and case was run five more times on the unchanged binary and five more times at each prototype thread count. Each failed 5/5 at four threads and matched 5/5 on the unchanged daemon and at one thread. Repeat starting loads were 5.77 at four threads, 5.87 to 6.04 at one, and 6.04 to 6.20 on unchanged Rust for m1. On k4 they were 6.23 to 6.34, 6.21 to 6.23, and 6.12, respectively.

| Host and case | First differing position | What changed and where to put the order |
| --- | --- | --- |
| m1 `restart-question` | `server-frames.jsonl:29:1` | The stop response was followed by an extra `presentation.removed`. Main drives shutdown and the socket, but the root pump can publish while disposal is in progress. The stop response flush is not a cutoff for worker output. See `server.rs:784-792` in the patch and `server.rs:842-909` at the cloned commit. |
| m1 `restart-running` | `server-frames.jsonl:17:1` | The restored connection saw extra idle and presentation-removal frames during stop. The same cutoff gap lets the old run settle and its output reach the connection during drain. |
| m1 and k4 `s06` | `server-frames.jsonl:17:16` in the full runs | The second connection observed the resumed text earlier relative to the first connection's idle and completion batch. One k4 repeat moved it ahead of the first connection's copy of that text. Each connection kept its own order and text. A single main writer does not give the attached clients a common capture order when a worker can submit more frames during its drain. See `server/output.rs:20-30,254-279` at the cloned commit. |
| k4 `markitdown-command` | `server-frames.jsonl:8:1` | The command response and notification matched, but capture ended before the final idle reached this connection. The idle comes from the root after the response gate; the main writer can now send the response before the worker gets another poll. See `commands.rs` at the prompt command spawn and `server.rs` at the response gate. |
| k4 `prompt-history` | `server-frames.jsonl:10:1` | The view matched, but capture ended before the final idle. The presentation and command settlement can land in different output batches with separate producer and writer runtimes. |

The frame order and capture boundaries above are differences even where the payloads match. They are not new comparator rules.
