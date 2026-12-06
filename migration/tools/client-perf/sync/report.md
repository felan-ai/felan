# Terminal client performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Rust client: e924dfd6bec625ebd4c0f6f5755df5fedf0e8482. Rust daemon: e924dfd6bec625ebd4c0f6f5755df5fedf0e8482.
TypeScript ran from the existing built workspace at checkout e924dfd6bec625ebd4c0f6f5755df5fedf0e8482.
Load averages at start: 3.71, 3.70, 4.84. At end: 4.01, 3.73, 3.77.

Full configuration. 10 measured trials per pair after one discarded warm-up.
200 sequential keys in each typing workload; 2000 characters in the initial draft; 20000 deltas, 300 history turns, 50 pages up and back, 32 tool calls and 30 seconds idle.
Cells show median / p95 / max-minus-min [matching measured trials]. The table excludes failed trials and trials whose visible text differs. The JSON retains them.

## TypeScript daemon

| Workload and metric | Unit | TypeScript client | Rust client |
| --- | --- | ---: | ---: |
| start.cold.first | ms | 431.909 / 694.060 / 314.849 [10] | 14.674 / 37.486 / 23.968 [10] |
| start.cold.ready | ms | 1102.156 / 1445.335 / 434.866 [10] | 659.568 / 781.124 / 141.367 [10] |
| start.warm.first | ms | 382.555 / 453.608 / 74.166 [10] | 15.157 / 16.030 / 2.371 [10] |
| start.warm.ready | ms | 517.857 / 579.579 / 69.823 [10] | 122.005 / 141.247 / 23.471 [10] |
| typing.empty.median | ms | 0.131 / 0.138 / 0.016 [10] | 0.040 / 0.042 / 0.006 [10] |
| typing.empty.p95 | ms | 0.197 / 0.255 / 0.084 [10] | 0.050 / 0.079 / 0.034 [10] |
| typing.draft.median | ms | 0.595 / 0.615 / 0.036 [10] | 0.087 / 0.093 / 0.009 [10] |
| typing.draft.p95 | ms | 0.699 / 0.741 / 0.056 [10] | 0.101 / 0.133 / 0.036 [10] |
| stream.wall | ms | 447.191 / 468.226 / 45.045 [10] | 460.162 / 500.924 / 81.375 [10] |
| stream.cpu | s | 0.090 / 0.110 / 0.040 [10] | 0.035 / 0.050 / 0.030 [10] |
| stream.bytes | B | 59206 / 101027 / 73068 [10] | 40845 / 106490 / 78491 [10] |
| stream.peak | MiB | 167.65 / 168.83 / 3.98 [10] | 21.55 / 21.97 / 0.58 [10] |
| history.open.ready | ms | 1146.967 / 1226.615 / 119.798 [10] | 725.526 / 831.742 / 110.811 [10] |
| history.open.bytes | B | 29950 / 29982 / 120 [10] | 29601 / 29601 / 0 [10] |
| history.open.rss | MiB | 197.60 / 199.83 / 5.22 [10] | 49.53 / 49.75 / 0.77 [10] |
| history.page.cpu | s | 0.250 / 0.290 / 0.060 [10] | 0.040 / 0.050 / 0.020 [10] |
| history.page.bytes | B | 1030205 / 1030205 / 0 [10] | 1030205 / 1030205 / 0 [10] |
| tools.cpu | s | 0.070 / 0.080 / 0.010 [10] | 0.000 / 0.000 / 0.000 [10] |
| tools.bytes | B | 6766 / 7654 / 888 [10] | 6054 / 9183 / 3129 [10] |
| idle.cpu | s | 0.075 / 0.100 / 0.060 [10] | 0.000 / 0.010 / 0.010 [10] |
| idle.percent | % core | 0.250 / 0.333 / 0.200 [10] | 0.000 / 0.033 / 0.033 [10] |
| idle.window | s | 30.010 / 30.021 / 0.013 [10] | 30.009 / 30.019 / 0.012 [10] |
| memory.ready.rss | MiB | 163.16 / 165.63 / 5.11 [10] | 18.76 / 18.86 / 0.22 [10] |
| memory.ready.combined | MiB | 345.60 / 352.14 / 8.13 [10] | 201.88 / 203.61 / 3.20 [10] |

## Rust daemon

| Workload and metric | Unit | TypeScript client | Rust client |
| --- | --- | ---: | ---: |
| start.cold.first | ms | 547.838 / 699.747 / 165.311 [10] | 24.508 / 50.028 / 36.342 [10] |
| start.cold.ready | ms | 896.731 / 1113.083 / 242.986 [10] | 173.184 / 206.644 / 69.112 [10] |
| start.warm.first | ms | 546.899 / 588.117 / 52.874 [10] | 15.243 / 18.754 / 4.668 [10] |
| start.warm.ready | ms | 665.999 / 722.269 / 87.850 [10] | 94.689 / 130.034 / 40.913 [10] |
| typing.empty.median | ms | 0.129 / 0.134 / 0.015 [10] | 0.040 / 0.042 / 0.007 [10] |
| typing.empty.p95 | ms | 0.187 / 0.216 / 0.045 [10] | 0.053 / 0.059 / 0.013 [10] |
| typing.draft.median | ms | 0.613 / 0.632 / 0.038 [10] | 0.086 / 0.092 / 0.008 [10] |
| typing.draft.p95 | ms | 0.724 / 0.781 / 0.096 [10] | 0.098 / 0.104 / 0.009 [10] |
| stream.wall | ms | 391.106 / 520.131 / 156.089 [10] | 395.144 / 413.050 / 34.677 [10] |
| stream.cpu | s | 0.250 / 0.300 / 0.060 [10] | 0.070 / 0.070 / 0.010 [10] |
| stream.bytes | B | 126087 / 169320 / 59434 [10] | 90424 / 128047 / 67002 [10] |
| stream.peak | MiB | 197.58 / 203.83 / 12.88 [10] | 21.88 / 21.95 / 0.22 [10] |
| history.open.ready | ms | 995.272 / 1159.122 / 213.847 [10] | 171.939 / 210.199 / 43.167 [10] |
| history.open.bytes | B | 28867 / 29260 / 457 [10] | 28037 / 28157 / 184 [10] |
| history.open.rss | MiB | 226.03 / 231.27 / 7.92 [10] | 49.54 / 49.84 / 1.05 [10] |
| history.page.cpu | s | 0.240 / 0.290 / 0.070 [10] | 0.040 / 0.060 / 0.030 [10] |
| history.page.bytes | B | 1030205 / 1030205 / 0 [10] | 1030205 / 1030205 / 0 [10] |
| tools.cpu | s | 0.075 / 0.110 / 0.040 [10] | 0.000 / 0.010 / 0.010 [10] |
| tools.bytes | B | 6311 / 6375 / 64 [10] | 5599 / 5599 / 0 [10] |
| idle.cpu | s | 0.090 / 0.110 / 0.040 [10] | 0.000 / 0.000 / 0.000 [10] |
| idle.percent | % core | 0.300 / 0.367 / 0.133 [10] | 0.000 / 0.000 / 0.000 [10] |
| idle.window | s | 30.009 / 30.017 / 0.010 [10] | 30.009 / 30.015 / 0.008 [10] |
| memory.ready.rss | MiB | 195.58 / 200.91 / 10.25 [10] | 18.73 / 18.78 / 0.11 [10] |
| memory.ready.combined | MiB | 260.86 / 266.23 / 10.42 [10] | 83.95 / 84.08 / 0.23 [10] |

## Install size

The TypeScript install totals 283.23 MiB. Node uses 107.77 MiB and 209 package directories use 175.46 MiB. The unified Rust binary uses 91.20 MiB on either daemon pairing. The TypeScript numbers and file-counting method come from migration/tools/perf-compare/after-pf2/report.md.

## Higher Rust medians

- ts/stream.wall: 460.162 vs 447.191 ms.
- rust/stream.wall: 395.144 vs 391.106 ms.

## Higher Rust p95 without a higher median

- ts/stream.bytes: 106490 vs 101027 B.
- ts/tools.bytes: 9183 vs 7654 B.

## Outcomes

20 measured TypeScript reference screens. 200 measured Rust outcomes matched. 0 measured outcomes differed or had no TypeScript reference. 0 workload or cleanup failures, including warm-ups.
