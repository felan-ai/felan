# Terminal client performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Rust client: 50f6d30f9e5527b3739bb41b6aeb37b7c15ee6a9. Rust daemon: 50f6d30f9e5527b3739bb41b6aeb37b7c15ee6a9.
TypeScript ran from the existing built workspace at checkout 686e13ac5b1ebf3243c2fc39680bed77bbc3a58d.
Load averages at start: 4.57, 5.77, 6.53. At end: 3.80, 4.29, 5.11.

Full configuration. 10 measured trials per pair after one discarded warm-up.
200 sequential keys in each typing workload; 2000 characters in the initial draft; 20000 deltas, 300 history turns, 50 pages up and back, 32 tool calls and 30 seconds idle.
Cells show median / p95 / max-minus-min [matching measured trials]. The table excludes failed trials and trials whose visible text differs. The JSON retains them.

## TypeScript daemon

| Workload and metric | Unit | TypeScript client | Rust client |
| --- | --- | ---: | ---: |
| start.cold.first | ms | 419.998 / 664.353 / 271.476 [10] | 15.665 / 18.023 / 3.493 [10] |
| start.cold.ready | ms | 1133.979 / 1471.772 / 425.809 [10] | 708.028 / 844.322 / 209.445 [10] |
| start.warm.first | ms | 413.004 / 471.323 / 80.107 [10] | 15.154 / 20.038 / 5.728 [10] |
| start.warm.ready | ms | 546.670 / 625.633 / 105.730 [10] | 122.281 / 192.634 / 92.901 [10] |
| typing.empty.median | ms | 0.133 / 0.272 / 0.151 [10] | 0.030 / 0.038 / 0.010 [10] |
| typing.empty.p95 | ms | 0.209 / 0.432 / 0.258 [10] | 0.043 / 0.062 / 0.023 [10] |
| typing.draft.median | ms | 0.640 / 0.689 / 0.090 [10] | 0.077 / 0.107 / 0.033 [10] |
| typing.draft.p95 | ms | 0.779 / 0.934 / 0.235 [10] | 0.105 / 0.208 / 0.123 [10] |
| stream.wall | ms | 456.438 / 513.061 / 88.216 [10] | 468.076 / 897.637 / 463.673 [10] |
| stream.cpu | s | 0.100 / 0.110 / 0.040 [10] | 0.180 / 0.320 / 0.220 [10] |
| stream.bytes | B | 62361.5 / 90797 / 57135 [10] | 27674 / 477146 / 462886 [10] |
| stream.peak | MiB | 167.80 / 169.36 / 1.91 [10] | 21.14 / 21.69 / 0.91 [10] |
| history.open.ready | ms | 1227.053 / 1321.370 / 127.253 [10] | 771.240 / 1710.603 / 995.386 [10] |
| history.open.bytes | B | 29982 / 30311 / 513 [10] | 29666.5 / 29887 / 320 [10] |
| history.open.rss | MiB | 197.91 / 198.94 / 2.92 [10] | 48.84 / 49.30 / 0.64 [10] |
| history.page.cpu | s | 0.230 / 0.250 / 0.030 [10] | 0.180 / 0.210 / 0.190 [10] |
| history.page.bytes | B | 1030205 / 1030205 / 0 [10] | 1030205 / 1030205 / 0 [10] |
| tools.cpu | s | 0.075 / 0.120 / 0.050 [10] | 0.120 / 0.130 / 0.060 [10] |
| tools.bytes | B | 6766 / 11759 / 4993 [10] | 6440 / 10477 / 4726 [10] |
| idle.cpu | s | 0.070 / 0.080 / 0.040 [10] | 5.815 / 6.640 / 1.510 [10] |
| idle.percent | % core | 0.233 / 0.267 / 0.133 [10] | 19.378 / 22.127 / 5.032 [10] |
| idle.window | s | 30.008 / 30.009 / 0.002 [10] | 30.008 / 30.009 / 0.001 [10] |
| memory.ready.rss | MiB | 164.20 / 165.30 / 2.09 [10] | 18.51 / 18.89 / 0.45 [10] |
| memory.ready.combined | MiB | 347.77 / 348.92 / 2.56 [10] | 202.17 / 204.09 / 3.02 [10] |

## Rust daemon

| Workload and metric | Unit | TypeScript client | Rust client |
| --- | --- | ---: | ---: |
| start.cold.first | ms | 663.893 / 803.971 / 246.954 [10] | 18.405 / 63.209 / 47.978 [10] |
| start.cold.ready | ms | 1076.154 / 1209.720 / 323.609 [10] | 152.542 / 235.639 / 100.354 [10] |
| start.warm.first | ms | 603.880 / 677.241 / 125.217 [10] | 15.839 / 19.727 / 5.724 [10] |
| start.warm.ready | ms | 740.670 / 822.292 / 162.031 [10] | 106.708 / 114.180 / 27.558 [10] |
| typing.empty.median | ms | 0.128 / 0.195 / 0.070 [10] | 0.030 / 0.038 / 0.010 [10] |
| typing.empty.p95 | ms | 0.208 / 0.340 / 0.165 [10] | 0.041 / 0.074 / 0.035 [10] |
| typing.draft.median | ms | 0.630 / 0.847 / 0.246 [10] | 0.077 / 0.116 / 0.042 [10] |
| typing.draft.p95 | ms | 0.804 / 1.089 / 0.396 [10] | 0.087 / 0.274 / 0.189 [10] |
| stream.wall | ms | 427.722 / 540.272 / 176.387 [10] | 358.591 / 389.423 / 37.187 [10] |
| stream.cpu | s | 0.270 / 0.340 / 0.090 [10] | 0.420 / 0.430 / 0.040 [10] |
| stream.bytes | B | 123018.5 / 151456 / 57344 [10] | 720561.5 / 750849 / 130149 [10] |
| stream.peak | MiB | 197.80 / 204.67 / 9.86 [10] | 21.70 / 22.28 / 0.80 [10] |
| history.open.ready | ms | 1067.279 / 1249.591 / 272.177 [10] | 165.901 / 206.426 / 48.297 [10] |
| history.open.bytes | B | 29196 / 29260 / 329 [10] | 29695 / 29823 / 256 [10] |
| history.open.rss | MiB | 230.48 / 234.84 / 13.13 [10] | 48.79 / 49.36 / 0.81 [10] |
| history.page.cpu | s | 0.265 / 0.330 / 0.120 [10] | 0.125 / 0.240 / 0.210 [10] |
| history.page.bytes | B | 1030205 / 1030205 / 0 [10] | 1030205 / 1030205 / 0 [10] |
| tools.cpu | s | 0.080 / 0.100 / 0.030 [10] | 0.100 / 0.110 / 0.020 [10] |
| tools.bytes | B | 6311 / 6638 / 327 [10] | 5751 / 5751 / 64 [10] |
| idle.cpu | s | 0.070 / 0.100 / 0.030 [10] | 5.815 / 6.620 / 1.460 [10] |
| idle.percent | % core | 0.233 / 0.333 / 0.100 [10] | 19.378 / 22.060 / 4.864 [10] |
| idle.window | s | 30.008 / 30.009 / 0.002 [10] | 30.008 / 30.009 / 0.002 [10] |
| memory.ready.rss | MiB | 192.91 / 202.31 / 11.88 [10] | 18.50 / 18.91 / 0.50 [10] |
| memory.ready.combined | MiB | 256.48 / 265.53 / 16.78 [10] | 82.05 / 84.06 / 7.34 [10] |

## Install size

The TypeScript install totals 283.23 MiB. Node uses 107.77 MiB and 209 package directories use 175.46 MiB. The unified Rust binary uses 84.63 MiB on either daemon pairing. The TypeScript numbers and file-counting method come from migration/tools/perf-compare/after-pf2/report.md.

## Higher Rust medians

- ts/stream.wall: 468.076 vs 456.438 ms.
- ts/stream.cpu: 0.180 vs 0.100 s.
- ts/tools.cpu: 0.120 vs 0.075 s.
- ts/idle.cpu: 5.815 vs 0.070 s.
- ts/idle.percent: 19.378 vs 0.233 % core.
- rust/stream.cpu: 0.420 vs 0.270 s.
- rust/stream.bytes: 720561.5 vs 123018.5 B.
- rust/history.open.bytes: 29695 vs 29196 B.
- migration/tools.cpu: 0.100 vs 0.080 s.
- rust/idle.cpu: 5.815 vs 0.070 s.
- rust/idle.percent: 19.378 vs 0.233 % core.

## Higher Rust p95 without a higher median

- ts/stream.bytes: 477146 vs 90797 B.
- ts/history.open.ready: 1710.603 vs 1321.370 ms.

## Outcomes

20 measured TypeScript reference screens. 200 measured Rust outcomes matched. 0 measured outcomes differed or had no TypeScript reference. 0 workload or cleanup failures, including warm-ups.
