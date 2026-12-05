# Daemon performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Load averages at start: 6.04, 6.56, 7.40. At end: 3.31, 7.09, 8.00.
These numbers are indicative. Concurrent builds, scheduling, and disk cache state can affect measurements.

Cells show median / p95 / spread [successful measured samples]. Spread is max minus min. Each daemon and host drops its first trial.
Frame counts are separate observations. Stream checks require contiguous offsets and identical complete text, not identical frame boundaries.

| Metric | Unit | TypeScript | Rust | Median change |
| --- | --- | ---: | ---: | ---: |
| packaged/hello.wall | ms | 763.081 / 1108.390 / 431.980 [10] | 59.091 / 72.961 / 17.602 [10] | -92.3% |
| packaged/hello.rss | MiB | 193.36 / 196.42 / 3.84 [10] | 47.23 / 54.34 / 8.25 [10] | -75.6% |
| packaged/host.status.rtt | ms | 0.951 / 1.093 / 0.253 [10] | 0.701 / 1.144 / 0.585 [10] | -26.3% |
| packaged/sessions.list.rtt | ms | 0.263 / 0.307 / 0.075 [10] | 0.340 / 0.584 / 0.299 [10] | 29.5% |
| packaged/sessions.create.wall | ms | 236.974 / 254.854 / 33.888 [10] | 185.384 / 294.883 / 120.471 [10] | -21.8% |
| packaged/sessions.create.rss | MiB | 198.38 / 201.16 / 3.84 [10] | 63.18 / 68.84 / 6.59 [10] | -68.2% |
| packaged/attach.empty.wall | ms | 5.596 / 6.461 / 1.295 [10] | 1.333 / 1.682 / 0.481 [10] | -76.2% |
| packaged/attach.empty.snapshot | B | 31861 / 31861 / 0 [10] | 31861 / 31861 / 0 [10] | 0.0% |
| packaged/e2e.prompt.ack | ms | 4.765 / 5.363 / 1.017 [10] | 1.816 / 2.364 / 0.830 [10] | -61.9% |
| packaged/e2e.prompt.first | ms | 14.437 / 16.742 / 3.123 [10] | 10.487 / 11.990 / 2.768 [10] | -27.4% |
| packaged/e2e.prompt.provider-to-wire | ms | 0.300 / 0.444 / 0.245 [10] | 0.146 / 0.233 / 0.131 [10] | -51.2% |
| packaged/set_thinking.rtt | ms | 2.836 / 4.008 / 1.627 [10] | 1.223 / 4.296 / 3.196 [10] | -56.9% |
| packaged/attach.after-three-turns.wall | ms | 4.060 / 5.244 / 1.401 [10] | 1.173 / 1.502 / 0.458 [10] | -71.1% |
| packaged/attach.after-three-turns.snapshot | B | 36030 / 36030 / 0 [10] | 36030 / 36030 / 0 [10] | 0.0% |
| packaged/stream.long.wall | ms | 418.593 / 565.882 / 157.546 [10] | 386.592 / 400.896 / 29.987 [10] | -7.6% |
| packaged/stream.long.cpu | s | 0.535 / 0.680 / 0.160 [10] | 0.190 / 0.190 / 0.010 [10] | -64.5% |
| packaged/stream.long.frames | frames | 6 / 7 / 3 [10] | 1776.5 / 1786 / 14 [10] | 29508.3% |
| packaged/stream.long.rss | MiB | 237.15 / 240.95 / 4.89 [10] | 73.08 / 78.72 / 6.56 [10] | -69.2% |
| packaged/stream.fanout.wall | ms | 479.483 / 793.739 / 331.165 [10] | 351.038 / 386.602 / 48.529 [10] | -26.8% |
| packaged/stream.fanout.cpu | s | 0.560 / 0.890 / 0.360 [10] | 0.200 / 0.220 / 0.020 [10] | -64.3% |
| packaged/stream.fanout.frames | frames | 24 / 32 / 16 [10] | 7118 / 7192 / 96 [10] | 29558.3% |
| packaged/stream.concurrent-1.wall | ms | 64.388 / 160.708 / 100.020 [10] | 40.715 / 45.681 / 7.384 [10] | -36.8% |
| packaged/stream.concurrent-1.cpu | s | 0.095 / 0.160 / 0.080 [10] | 0.040 / 0.050 / 0.020 [10] | -57.9% |
| packaged/stream.concurrent-1.frames | frames | 5 / 6 / 4 [10] | 145 / 149 / 5 [10] | 2800.0% |
| packaged/stream.concurrent-4.wall | ms | 290.896 / 1216.133 / 937.483 [10] | 167.418 / 241.950 / 77.363 [10] | -42.4% |
| packaged/stream.concurrent-4.cpu | s | 0.320 / 0.770 / 0.480 [10] | 0.125 / 0.190 / 0.070 [10] | -60.9% |
| packaged/stream.concurrent-4.frames | frames | 6 / 7 / 1 [10] | 2178 / 2183 / 9 [10] | 36200.0% |
| packaged/stream.concurrent-16.wall | ms | 2943.519 / 4890.041 / 2144.020 [10] | 1709.677 / 1740.747 / 203.395 [10] | -41.9% |
| packaged/stream.concurrent-16.cpu | s | 2.970 / 4.470 / 1.650 [10] | 1.030 / 1.150 / 0.210 [10] | -65.3% |
| packaged/stream.concurrent-16.frames | frames | 18 / 18 / 1 [10] | 16961 / 17021 / 84 [10] | 94127.8% |
| packaged/tools.many.wall | ms | 91.350 / 157.124 / 75.692 [10] | 38.806 / 48.886 / 13.587 [10] | -57.5% |
| packaged/tools.many.cpu | s | 0.115 / 0.180 / 0.080 [10] | 0.055 / 0.070 / 0.030 [10] | -52.2% |
| packaged/attach.short.wall | ms | 109.304 / 185.681 / 100.257 [10] | 54.599 / 63.363 / 21.264 [10] | -50.0% |
| packaged/attach.short.snapshot | B | 41072 / 41072 / 28 [10] | 41044 / 41072 / 28 [10] | -0.1% |
| packaged/attach.long.wall | ms | 153.634 / 234.110 / 131.909 [10] | 73.638 / 89.220 / 23.123 [10] | -52.1% |
| packaged/attach.long.snapshot | B | 224385 / 224413 / 236 [10] | 224385 / 224385 / 0 [10] | 0.0% |
| packaged/fork.large.wall | ms | 106.932 / 211.537 / 115.867 [10] | 73.443 / 86.816 / 19.514 [10] | -31.3% |
| packaged/resume.large.reload | ms | 79.084 / 166.102 / 90.280 [10] | 66.848 / 83.112 / 22.221 [10] | -15.5% |
| packaged/resume.large.attach | ms | 24.888 / 44.785 / 21.123 [10] | 6.761 / 7.464 / 1.197 [10] | -72.8% |
| packaged/compact.wall | ms | 56.510 / 73.561 / 21.155 [10] | 7.821 / 12.399 / 5.378 [10] | -86.2% |
| packaged/compact.cpu | s | 0.070 / 0.090 / 0.030 [10] | 0.010 / 0.020 / 0.010 [10] | -85.7% |
| packaged/daemon.peak-rss.peak | MiB | 381.88 / 385.09 / 78.78 [10] | 211.38 / 214.56 / 4.98 [10] | -44.6% |
| m1/hello.wall | ms | 617.875 / 1078.553 / 509.225 [10] | 56.256 / 126.295 / 75.703 [10] | -90.9% |
| m1/hello.rss | MiB | 182.37 / 185.59 / 5.52 [10] | 47.76 / 54.25 / 8.22 [10] | -73.8% |
| m1/host.status.rtt | ms | 0.850 / 1.525 / 0.800 [10] | 0.648 / 2.079 / 1.464 [10] | -23.7% |
| m1/sessions.list.rtt | ms | 0.304 / 0.596 / 0.343 [10] | 0.321 / 0.591 / 0.304 [10] | 5.6% |
| m1/sessions.create.wall | ms | 45.397 / 60.070 / 19.806 [10] | 23.858 / 124.857 / 103.346 [10] | -47.4% |
| m1/sessions.create.rss | MiB | 184.37 / 187.95 / 5.81 [10] | 57.74 / 64.02 / 7.63 [10] | -68.7% |
| m1/attach.empty.wall | ms | 4.375 / 6.847 / 3.013 [10] | 1.095 / 1.813 / 0.893 [10] | -75.0% |
| m1/attach.empty.snapshot | B | 18757 / 18757 / 0 [10] | 18757 / 18757 / 0 [10] | 0.0% |
| m1/e2e.prompt.ack | ms | 5.265 / 7.514 / 3.372 [10] | 1.758 / 2.859 / 1.329 [10] | -66.6% |
| m1/e2e.prompt.first | ms | 14.828 / 20.279 / 6.949 [10] | 9.503 / 12.379 / 3.837 [10] | -35.9% |
| m1/e2e.prompt.provider-to-wire | ms | 0.272 / 0.544 / 0.328 [10] | 0.126 / 0.326 / 0.223 [10] | -53.7% |
| m1/set_thinking.rtt | ms | 2.742 / 3.989 / 1.550 [10] | 1.066 / 1.736 / 0.717 [10] | -61.1% |
| m1/attach.after-three-turns.wall | ms | 3.261 / 4.489 / 1.845 [10] | 0.854 / 1.342 / 0.574 [10] | -73.8% |
| m1/attach.after-three-turns.snapshot | B | 22698 / 22698 / 0 [10] | 22698 / 22698 / 0 [10] | 0.0% |
| m1/stream.long.wall | ms | 373.536 / 445.434 / 82.788 [10] | 391.391 / 455.554 / 76.952 [10] | 4.8% |
| m1/stream.long.cpu | s | 0.490 / 0.590 / 0.110 [10] | 0.170 / 0.230 / 0.070 [10] | -65.3% |
| m1/stream.long.frames | frames | 13.5 / 92 / 86 [10] | 1767.5 / 1850 / 89 [10] | 12992.6% |
| m1/stream.long.rss | MiB | 217.02 / 223.11 / 6.92 [10] | 63.91 / 70.30 / 7.83 [10] | -70.6% |
| m1/stream.fanout.wall | ms | 410.425 / 481.142 / 88.720 [10] | 365.080 / 425.572 / 76.876 [10] | -11.0% |
| m1/stream.fanout.cpu | s | 0.485 / 0.570 / 0.110 [10] | 0.190 / 0.270 / 0.090 [10] | -60.8% |
| m1/stream.fanout.frames | frames | 32 / 44 / 16 [10] | 7116 / 7368 / 380 [10] | 22137.5% |
| m1/stream.concurrent-1.wall | ms | 41.083 / 72.582 / 34.203 [10] | 35.948 / 44.891 / 11.173 [10] | -12.5% |
| m1/stream.concurrent-1.cpu | s | 0.050 / 0.070 / 0.030 [10] | 0.020 / 0.030 / 0.020 [10] | -60.0% |
| m1/stream.concurrent-1.frames | frames | 13 / 21 / 17 [10] | 142 / 149 / 9 [10] | 992.3% |
| m1/stream.concurrent-4.wall | ms | 158.825 / 189.973 / 43.580 [10] | 74.934 / 110.316 / 39.897 [10] | -52.8% |
| m1/stream.concurrent-4.cpu | s | 0.195 / 0.230 / 0.050 [10] | 0.070 / 0.110 / 0.040 [10] | -64.1% |
| m1/stream.concurrent-4.frames | frames | 7 / 8 / 1 [10] | 2169.5 / 2170 / 1 [10] | 30892.9% |
| m1/stream.concurrent-16.wall | ms | 650.062 / 765.949 / 198.108 [10] | 344.487 / 473.948 / 160.644 [10] | -47.0% |
| m1/stream.concurrent-16.cpu | s | 0.720 / 0.820 / 0.180 [10] | 0.340 / 0.450 / 0.140 [10] | -52.8% |
| m1/stream.concurrent-16.frames | frames | 21 / 22 / 2 [10] | 17089.5 / 17109 / 141 [10] | 81278.6% |
| m1/tools.many.wall | ms | 45.194 / 53.786 / 13.413 [10] | 33.395 / 45.758 / 21.405 [10] | -26.1% |
| m1/tools.many.cpu | s | 0.050 / 0.070 / 0.030 [10] | 0.040 / 0.060 / 0.030 [10] | -20.0% |
| m1/attach.short.wall | ms | 24.622 / 34.415 / 13.822 [10] | 18.051 / 25.675 / 9.632 [10] | -26.7% |
| m1/attach.short.snapshot | B | 27730 / 27730 / 0 [10] | 27730 / 27730 / 0 [10] | 0.0% |
| m1/attach.long.wall | ms | 58.518 / 77.224 / 23.745 [10] | 39.724 / 54.109 / 17.938 [10] | -32.1% |
| m1/attach.long.snapshot | B | 211069 / 211069 / 0 [10] | 211069 / 211069 / 0 [10] | 0.0% |
| m1/fork.large.wall | ms | 41.324 / 50.729 / 11.840 [10] | 34.087 / 44.930 / 13.066 [10] | -17.5% |
| m1/resume.large.reload | ms | 38.729 / 50.852 / 16.790 [10] | 36.507 / 45.137 / 13.745 [10] | -5.7% |
| m1/resume.large.attach | ms | 22.458 / 28.337 / 7.506 [10] | 6.566 / 8.670 / 2.720 [10] | -70.8% |
| m1/compact.wall | ms | 7.220 / 8.916 / 2.475 [10] | 4.342 / 8.831 / 5.043 [10] | -39.9% |
| m1/compact.cpu | s | 0.010 / 0.010 / 0.010 [10] | 0.005 / 0.010 / 0.010 [10] | -50.0% |
| m1/daemon.peak-rss.peak | MiB | 305.29 / 310.77 / 27.63 [10] | 179.53 / 183.50 / 5.80 [10] | -41.2% |
| packaged/idle.cpu | s | 0.240 / 0.310 / 0.130 [10] | 0.070 / 0.100 / 0.040 [10] | -70.8% |
| packaged/idle.cpu-percent | % core | 0.800 / 1.033 / 0.434 [10] | 0.233 / 0.333 / 0.133 [10] | -70.8% |
| packaged/idle.rss | MiB | 141.20 / 167.41 / 34.28 [10] | 52.92 / 68.84 / 35.75 [10] | -62.5% |
| packaged/idle.window | s | 30.009 / 30.044 / 0.037 [10] | 30.009 / 30.051 / 0.043 [10] | -0.0% |
| m1/idle.cpu | s | 0.245 / 0.320 / 0.100 [10] | 0.065 / 0.090 / 0.030 [10] | -73.5% |
| m1/idle.cpu-percent | % core | 0.816 / 1.066 / 0.333 [10] | 0.217 / 0.300 / 0.100 [10] | -73.5% |
| m1/idle.rss | MiB | 135.71 / 148.23 / 30.97 [10] | 36.41 / 61.64 / 36.33 [10] | -73.2% |
| m1/idle.window | s | 30.009 / 30.014 / 0.007 [10] | 30.009 / 30.031 / 0.024 [10] | 0.0% |

## Install size

Node: 107.77 MiB. TypeScript packages: 175.46 MiB across 209 package directories. TypeScript total: 283.23 MiB. Rust binary: 68.59 MiB.

## Outcomes

Recorded 44 TypeScript cases. 440 Rust observations matched. 0 cases failed. 0 successful observations had no matching TypeScript result.

No unsuccessful or unmatched cases.

## Rust profiles

Apple sample thread-stack hits. Known waits are excluded from the shares. These are sample counts, not measured CPU durations. An active but unclassified stack is counted as other.

### m1/long

131 working samples, 2873 known wait samples. Raw profile: [m1-long.sample.txt.gz](m1-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 91 | 69.5% |
| other | 25 | 19.1% |
| JSON writing | 8 | 6.1% |
| cloning messages | 3 | 2.3% |
| extension hooks | 3 | 2.3% |
| socket writes | 1 | 0.8% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _xzm_free  (in libsystem_malloc.dylib) | 15 |
| _platform_memmove  (in libsystem_platform.dylib) | 14 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 13 |
| _free  (in libsystem_malloc.dylib) | 7 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 5 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 5 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 5 |
| DYLD-STUB$$malloc  (in felan-daemon) | 4 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 4 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 4 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 3 |
| lstat  (in libsystem_kernel.dylib) | 3 |

### m1/concurrent-16

275 working samples, 21050 known wait samples. Raw profile: [m1-concurrent-16.sample.txt.gz](m1-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 172 | 62.5% |
| other | 67 | 24.4% |
| JSON writing | 14 | 5.1% |
| socket writes | 8 | 2.9% |
| cloning messages | 7 | 2.5% |
| extension hooks | 6 | 2.2% |
| SQLite | 1 | 0.4% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 36 |
| _platform_memmove  (in libsystem_platform.dylib) | 23 |
| _xzm_free  (in libsystem_malloc.dylib) | 17 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 13 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 11 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 10 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 9 |
| __sendto  (in libsystem_kernel.dylib) | 8 |
| eventsource_stream::parser::line  (in felan-daemon) | 7 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&str>  (in felan-daemon) | 6 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 6 |
| DYLD-STUB$$free  (in felan-daemon) | 6 |

### packaged/long

144 working samples, 5070 known wait samples. Raw profile: [packaged-long.sample.txt.gz](packaged-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 90 | 62.5% |
| other | 36 | 25.0% |
| extension hooks | 8 | 5.6% |
| JSON writing | 7 | 4.9% |
| cloning messages | 2 | 1.4% |
| socket writes | 1 | 0.7% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _xzm_free  (in libsystem_malloc.dylib) | 13 |
| _platform_memmove  (in libsystem_platform.dylib) | 12 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 7 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 7 |
| lstat  (in libsystem_kernel.dylib) | 7 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 5 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 5 |
| _platform_memcmp  (in libsystem_platform.dylib) | 5 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 4 |
| core::ptr::drop_glue::<serde_json::value::Value>  (in felan-daemon) | 3 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 3 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 3 |

### packaged/concurrent-16

568 working samples, 19940 known wait samples. Raw profile: [packaged-concurrent-16.sample.txt.gz](packaged-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 282 | 49.6% |
| other | 151 | 26.6% |
| extension hooks | 75 | 13.2% |
| JSON writing | 32 | 5.6% |
| SQLite | 10 | 1.8% |
| socket writes | 10 | 1.8% |
| cloning messages | 8 | 1.4% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 65 |
| _xzm_free  (in libsystem_malloc.dylib) | 43 |
| _platform_memmove  (in libsystem_platform.dylib) | 40 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 23 |
| __open  (in libsystem_kernel.dylib) | 18 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 16 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 11 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 11 |
| __sendto  (in libsystem_kernel.dylib) | 10 |
| <alloc::string::String as core::clone::Clone>::clone  (in felan-daemon) | 9 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 8 |
| pthread_mutex_lock  (in libsystem_pthread.dylib) | 8 |

