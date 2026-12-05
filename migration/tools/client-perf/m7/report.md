# Terminal client performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Rust client: a2be8234c5fd39882e41022adf3248cd2f3a2da5. Rust daemon: a2be8234c5fd39882e41022adf3248cd2f3a2da5.
TypeScript ran from the existing built workspace at checkout a2be8234c5fd39882e41022adf3248cd2f3a2da5.
Load averages at start: 2.73, 3.49, 4.17. At end: 2.97, 3.08, 3.16.

Full configuration. 10 measured trials per pair after one discarded warm-up.
200 sequential keys in each typing workload; 2000 characters in the initial draft; 20000 deltas, 300 history turns, 50 pages up and back, 32 tool calls and 30 seconds idle.
Cells show median / p95 / max-minus-min [matching measured trials]. The table excludes failed trials and trials whose visible text differs. The JSON retains them.

## TypeScript daemon

| Workload and metric | Unit | TypeScript client | Rust client |
| --- | --- | ---: | ---: |
| start.cold.first | ms | 377.835 / 384.498 / 10.344 [10] | 14.323 / 16.243 / 2.472 [10] |
| start.cold.ready | ms | 998.610 / 1023.158 / 30.158 [10] | 638.393 / 668.491 / 46.849 [10] |
| start.warm.first | ms | 379.241 / 399.732 / 24.243 [10] | 14.071 / 14.906 / 0.990 [10] |
| start.warm.ready | ms | 506.914 / 524.812 / 33.782 [10] | 121.624 / 132.372 / 16.168 [10] |
| typing.empty.median | ms | 0.131 / 0.134 / 0.008 [10] | 0.042 / 0.045 / 0.007 [10] |
| typing.empty.p95 | ms | 0.203 / 0.212 / 0.037 [10] | 0.054 / 0.057 / 0.009 [10] |
| typing.draft.median | ms | 0.588 / 0.611 / 0.028 [10] | 0.089 / 0.091 / 0.005 [10] |
| typing.draft.p95 | ms | 0.697 / 0.756 / 0.078 [10] | 0.104 / 0.112 / 0.013 [10] |
| stream.wall | ms | 435.615 / 445.049 / 17.589 [10] | 472.492 / 474.101 / 17.885 [10] |
| stream.cpu | s | 0.100 / 0.120 / 0.020 [10] | 0.050 / 0.050 / 0.000 [10] |
| stream.bytes | B | 87521.5 / 108538 / 41649 [10] | 99611.5 / 117560 / 28995 [10] |
| stream.peak | MiB | 167.64 / 169.63 / 3.95 [10] | 21.53 / 21.84 / 0.44 [10] |
| history.open.ready | ms | 1134.398 / 1179.301 / 74.319 [10] | 721.140 / 748.485 / 41.356 [10] |
| history.open.bytes | B | 29918 / 29982 / 128 [10] | 29674 / 29681 / 7 [10] |
| history.open.rss | MiB | 194.80 / 197.77 / 3.23 [10] | 48.71 / 48.94 / 0.38 [10] |
| history.page.cpu | s | 0.360 / 0.380 / 0.080 [10] | 0.070 / 0.080 / 0.020 [10] |
| history.page.bytes | B | 1030205 / 1030205 / 0 [10] | 1030205 / 1030205 / 0 [10] |
| tools.cpu | s | 0.070 / 0.080 / 0.010 [10] | 0.000 / 0.000 / 0.000 [10] |
| tools.bytes | B | 6766 / 7654 / 888 [10] | 6054 / 6222 / 168 [10] |
| idle.cpu | s | 0.135 / 0.180 / 0.090 [10] | 0.000 / 0.000 / 0.000 [10] |
| idle.percent | % core | 0.450 / 0.600 / 0.300 [10] | 0.000 / 0.000 / 0.000 [10] |
| idle.window | s | 30.014 / 30.023 / 0.014 [10] | 30.013 / 30.021 / 0.011 [10] |
| memory.ready.rss | MiB | 162.63 / 165.75 / 3.53 [10] | 18.63 / 18.80 / 0.20 [10] |
| memory.ready.combined | MiB | 345.52 / 348.42 / 3.80 [10] | 201.66 / 202.20 / 1.17 [10] |

## Rust daemon

| Workload and metric | Unit | TypeScript client | Rust client |
| --- | --- | ---: | ---: |
| start.cold.first | ms | 535.063 / 556.207 / 29.525 [10] | 14.143 / 15.165 / 1.566 [10] |
| start.cold.ready | ms | 868.965 / 897.025 / 60.082 [10] | 156.354 / 161.172 / 26.949 [10] |
| start.warm.first | ms | 533.390 / 600.996 / 71.283 [10] | 14.328 / 15.957 / 2.274 [10] |
| start.warm.ready | ms | 651.735 / 722.412 / 99.544 [10] | 100.961 / 104.954 / 9.292 [10] |
| typing.empty.median | ms | 0.131 / 0.135 / 0.007 [10] | 0.041 / 0.045 / 0.006 [10] |
| typing.empty.p95 | ms | 0.201 / 0.224 / 0.040 [10] | 0.052 / 0.063 / 0.015 [10] |
| typing.draft.median | ms | 0.588 / 0.605 / 0.025 [10] | 0.090 / 0.094 / 0.009 [10] |
| typing.draft.p95 | ms | 0.693 / 0.744 / 0.091 [10] | 0.106 / 0.131 / 0.034 [10] |
| stream.wall | ms | 523.334 / 525.881 / 21.551 [10] | 422.551 / 448.713 / 36.677 [10] |
| stream.cpu | s | 0.260 / 0.260 / 0.010 [10] | 0.085 / 0.090 / 0.020 [10] |
| stream.bytes | B | 126586.5 / 151365 / 62930 [10] | 127249 / 139533 / 32754 [10] |
| stream.peak | MiB | 195.52 / 200.34 / 10.48 [10] | 21.55 / 21.77 / 0.38 [10] |
| history.open.ready | ms | 944.993 / 1005.940 / 88.662 [10] | 184.373 / 189.131 / 9.385 [10] |
| history.open.bytes | B | 28803 / 28867 / 64 [10] | 28046 / 28053 / 7 [10] |
| history.open.rss | MiB | 225.98 / 229.36 / 8.25 [10] | 48.69 / 48.75 / 0.19 [10] |
| history.page.cpu | s | 0.355 / 0.390 / 0.100 [10] | 0.070 / 0.080 / 0.030 [10] |
| history.page.bytes | B | 1030205 / 1030205 / 0 [10] | 1030205 / 1030205 / 0 [10] |
| tools.cpu | s | 0.080 / 0.080 / 0.010 [10] | 0.010 / 0.010 / 0.010 [10] |
| tools.bytes | B | 6311 / 6311 / 0 [10] | 5599 / 5599 / 64 [10] |
| idle.cpu | s | 0.155 / 0.190 / 0.120 [10] | 0.000 / 0.000 / 0.000 [10] |
| idle.percent | % core | 0.516 / 0.633 / 0.400 [10] | 0.000 / 0.000 / 0.000 [10] |
| idle.window | s | 30.014 / 30.019 / 0.010 [10] | 30.015 / 30.017 / 0.010 [10] |
| memory.ready.rss | MiB | 190.77 / 200.42 / 10.33 [10] | 18.69 / 19.06 / 0.47 [10] |
| memory.ready.combined | MiB | 248.41 / 263.47 / 15.64 [10] | 76.39 / 81.78 / 5.58 [10] |

## Install size

The TypeScript install totals 283.23 MiB. Node uses 107.77 MiB and 209 package directories use 175.46 MiB. The unified Rust binary uses 85.03 MiB on either daemon pairing. The TypeScript numbers and file-counting method come from migration/tools/perf-compare/after-pf2/report.md.

## Higher Rust medians

- ts/stream.wall: 472.492 vs 435.615 ms.
- ts/stream.bytes: 99611.5 vs 87521.5 B.
- rust/stream.bytes: 127249 vs 126586.5 B.

## Higher Rust p95 without a higher median

None among cells that have results for both clients.

## Outcomes

20 measured TypeScript reference screens. 200 measured Rust outcomes matched. 0 measured outcomes differed or had no TypeScript reference. 0 workload or cleanup failures, including warm-ups.
