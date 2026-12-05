# Terminal client performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Rust client: 631426a5ee596e2e5199ba91f907f8165671397e. Rust daemon: 631426a5ee596e2e5199ba91f907f8165671397e.
TypeScript ran from the existing built workspace at checkout 0fc292b8dc795249248a7635c418dd3ef526daa4.
Load averages at start: 2.61, 2.89, 3.38. At end: 2.24, 2.49, 2.65.

Full configuration. 10 measured trials per pair after one discarded warm-up.
200 sequential keys in each typing workload; 2000 characters in the initial draft; 20000 deltas, 300 history turns, 50 pages up and back, 32 tool calls and 30 seconds idle.
Cells show median / p95 / max-minus-min [matching measured trials]. The table excludes failed trials and trials whose visible text differs. The JSON retains them.

## TypeScript daemon

| Workload and metric | Unit | TypeScript client | Rust client |
| --- | --- | ---: | ---: |
| start.cold.first | ms | 388.087 / 404.306 / 19.150 [10] | 15.005 / 15.924 / 1.119 [10] |
| start.cold.ready | ms | 1019.591 / 1054.690 / 58.218 [10] | 653.197 / 724.362 / 102.321 [10] |
| start.warm.first | ms | 386.162 / 388.770 / 4.797 [10] | 15.387 / 16.076 / 1.655 [10] |
| start.warm.ready | ms | 524.696 / 529.140 / 14.805 [10] | 118.080 / 129.287 / 16.882 [10] |
| typing.empty.median | ms | 0.130 / 0.134 / 0.007 [10] | 0.041 / 0.042 / 0.003 [10] |
| typing.empty.p95 | ms | 0.194 / 0.217 / 0.038 [10] | 0.055 / 0.077 / 0.027 [10] |
| typing.draft.median | ms | 0.596 / 0.629 / 0.044 [10] | 0.088 / 0.093 / 0.008 [10] |
| typing.draft.p95 | ms | 0.716 / 0.747 / 0.057 [10] | 0.105 / 0.113 / 0.018 [10] |
| stream.wall | ms | 438.812 / 467.179 / 39.007 [10] | 482.091 / 505.847 / 46.673 [10] |
| stream.cpu | s | 0.105 / 0.110 / 0.010 [10] | 0.050 / 0.050 / 0.000 [10] |
| stream.bytes | B | 96004 / 108514 / 29555 [10] | 100571 / 111761 / 28707 [10] |
| stream.peak | MiB | 168.17 / 168.63 / 2.30 [10] | 21.84 / 22.19 / 0.47 [10] |
| history.open.ready | ms | 1156.425 / 1177.915 / 46.707 [10] | 741.018 / 781.714 / 69.853 [10] |
| history.open.bytes | B | 29982 / 29982 / 120 [10] | 29665 / 29672 / 7 [10] |
| history.open.rss | MiB | 197.21 / 198.13 / 3.92 [10] | 48.91 / 49.05 / 0.27 [10] |
| history.page.cpu | s | 0.315 / 0.330 / 0.070 [10] | 0.050 / 0.060 / 0.010 [10] |
| history.page.bytes | B | 1030205 / 1030205 / 0 [10] | 1030205 / 1030205 / 0 [10] |
| tools.cpu | s | 0.070 / 0.080 / 0.010 [10] | 0.000 / 0.000 / 0.000 [10] |
| tools.bytes | B | 6766 / 7654 / 888 [10] | 6054 / 9183 / 3129 [10] |
| idle.cpu | s | 0.115 / 0.120 / 0.040 [10] | 0.000 / 0.000 / 0.000 [10] |
| idle.percent | % core | 0.383 / 0.400 / 0.133 [10] | 0.000 / 0.000 / 0.000 [10] |
| idle.window | s | 30.012 / 30.016 / 0.009 [10] | 30.012 / 30.015 / 0.007 [10] |
| memory.ready.rss | MiB | 165.02 / 165.53 / 1.45 [10] | 18.84 / 18.89 / 0.17 [10] |
| memory.ready.combined | MiB | 347.76 / 348.63 / 1.70 [10] | 201.92 / 202.91 / 1.80 [10] |

## Rust daemon

| Workload and metric | Unit | TypeScript client | Rust client |
| --- | --- | ---: | ---: |
| start.cold.first | ms | 547.045 / 553.129 / 11.632 [10] | 15.313 / 17.734 / 3.010 [10] |
| start.cold.ready | ms | 892.339 / 908.310 / 43.709 [10] | 153.058 / 157.493 / 12.153 [10] |
| start.warm.first | ms | 552.373 / 590.945 / 47.533 [10] | 15.011 / 18.758 / 4.281 [10] |
| start.warm.ready | ms | 661.153 / 732.593 / 84.850 [10] | 100.163 / 103.071 / 7.997 [10] |
| typing.empty.median | ms | 0.131 / 0.134 / 0.008 [10] | 0.040 / 0.043 / 0.004 [10] |
| typing.empty.p95 | ms | 0.194 / 0.220 / 0.041 [10] | 0.052 / 0.059 / 0.010 [10] |
| typing.draft.median | ms | 0.594 / 0.599 / 0.018 [10] | 0.088 / 0.092 / 0.006 [10] |
| typing.draft.p95 | ms | 0.703 / 0.730 / 0.051 [10] | 0.104 / 0.108 / 0.011 [10] |
| stream.wall | ms | 519.336 / 525.447 / 26.185 [10] | 430.573 / 432.056 / 20.594 [10] |
| stream.cpu | s | 0.260 / 0.280 / 0.030 [10] | 0.070 / 0.080 / 0.010 [10] |
| stream.bytes | B | 129538 / 162351 / 64373 [10] | 132062.5 / 139533 / 26715 [10] |
| stream.peak | MiB | 195.75 / 198.52 / 5.58 [10] | 21.89 / 22.02 / 0.20 [10] |
| history.open.ready | ms | 969.677 / 999.349 / 55.552 [10] | 183.415 / 188.115 / 8.189 [10] |
| history.open.bytes | B | 28835 / 28867 / 64 [10] | 28037 / 28044 / 7 [10] |
| history.open.rss | MiB | 224.28 / 231.38 / 8.61 [10] | 48.85 / 49.11 / 0.38 [10] |
| history.page.cpu | s | 0.310 / 0.340 / 0.070 [10] | 0.060 / 0.070 / 0.020 [10] |
| history.page.bytes | B | 1030205 / 1030205 / 0 [10] | 1030205 / 1030205 / 0 [10] |
| tools.cpu | s | 0.070 / 0.080 / 0.010 [10] | 0.000 / 0.000 / 0.000 [10] |
| tools.bytes | B | 6311 / 6311 / 0 [10] | 5599 / 5599 / 0 [10] |
| idle.cpu | s | 0.120 / 0.140 / 0.040 [10] | 0.000 / 0.000 / 0.000 [10] |
| idle.percent | % core | 0.400 / 0.466 / 0.133 [10] | 0.000 / 0.000 / 0.000 [10] |
| idle.window | s | 30.013 / 30.015 / 0.007 [10] | 30.014 / 30.016 / 0.008 [10] |
| memory.ready.rss | MiB | 192.26 / 196.27 / 6.22 [10] | 18.84 / 18.88 / 0.17 [10] |
| memory.ready.combined | MiB | 251.14 / 255.81 / 6.77 [10] | 77.26 / 82.75 / 5.64 [10] |

## Install size

The TypeScript install totals 283.23 MiB. Node uses 107.77 MiB and 209 package directories use 175.46 MiB. The unified Rust binary uses 89.76 MiB on either daemon pairing. The TypeScript numbers and file-counting method come from migration/tools/perf-compare/after-pf2/report.md.

## Higher Rust medians

- ts/stream.wall: 482.091 vs 438.812 ms.
- ts/stream.bytes: 100571 vs 96004 B.
- rust/stream.bytes: 132062.5 vs 129538 B.

## Higher Rust p95 without a higher median

- ts/tools.bytes: 9183 vs 7654 B.

## Outcomes

20 measured TypeScript reference screens. 200 measured Rust outcomes matched. 0 measured outcomes differed or had no TypeScript reference. 0 workload or cleanup failures, including warm-ups.
