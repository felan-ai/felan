# Daemon performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Load averages at start: 2.03, 3.21, 3.95. At end: 7.35, 5.19, 4.31.
These numbers are indicative. Concurrent builds, scheduling, and disk cache state can affect measurements.

Cells show median / p95 / spread [successful measured samples]. Spread is max minus min. Each daemon and host drops its first trial.
Frame counts are separate observations. Stream checks require contiguous offsets and identical complete text, not identical frame boundaries.

| Metric | Unit | TypeScript | Rust | Median change |
| --- | --- | ---: | ---: | ---: |
| packaged/hello.wall | ms | 665.641 / 715.813 / 78.510 [10] | 58.487 / 62.050 / 6.124 [10] | -91.2% |
| packaged/hello.rss | MiB | 192.66 / 195.06 / 4.16 [10] | 52.91 / 54.69 / 8.36 [10] | -72.5% |
| packaged/host.status.rtt | ms | 0.905 / 0.979 / 0.177 [10] | 0.653 / 0.694 / 0.067 [10] | -27.8% |
| packaged/sessions.list.rtt | ms | 0.243 / 0.263 / 0.038 [10] | 0.276 / 0.312 / 0.056 [10] | 13.6% |
| packaged/sessions.create.wall | ms | 242.354 / 376.691 / 143.500 [10] | 182.061 / 189.856 / 15.949 [10] | -24.9% |
| packaged/sessions.create.rss | MiB | 197.75 / 200.34 / 4.36 [10] | 68.03 / 68.63 / 5.98 [10] | -65.6% |
| packaged/attach.empty.wall | ms | 5.336 / 9.947 / 4.943 [10] | 1.321 / 1.556 / 0.299 [10] | -75.2% |
| packaged/attach.empty.snapshot | B | 31861 / 31861 / 0 [10] | 31861 / 31861 / 0 [10] | 0.0% |
| packaged/e2e.prompt.ack | ms | 4.886 / 11.930 / 7.438 [10] | 1.822 / 2.745 / 1.049 [10] | -62.7% |
| packaged/e2e.prompt.first | ms | 15.110 / 24.095 / 10.207 [10] | 10.705 / 13.033 / 3.544 [10] | -29.1% |
| packaged/e2e.prompt.provider-to-wire | ms | 0.235 / 0.325 / 0.110 [10] | 0.139 / 0.162 / 0.065 [10] | -40.8% |
| packaged/set_thinking.rtt | ms | 2.995 / 8.798 / 6.285 [10] | 1.383 / 2.621 / 1.458 [10] | -53.8% |
| packaged/attach.after-three-turns.wall | ms | 4.278 / 5.577 / 1.543 [10] | 1.313 / 2.114 / 0.860 [10] | -69.3% |
| packaged/attach.after-three-turns.snapshot | B | 36030 / 36030 / 0 [10] | 36030 / 36030 / 0 [10] | 0.0% |
| packaged/stream.long.wall | ms | 413.282 / 445.305 / 37.125 [10] | 334.766 / 342.264 / 11.804 [10] | -19.0% |
| packaged/stream.long.cpu | s | 0.530 / 0.530 / 0.010 [10] | 0.340 / 0.350 / 0.020 [10] | -35.8% |
| packaged/stream.long.frames | frames | 6 / 7 / 3 [10] | 20000 / 20000 / 0 [10] | 333233.3% |
| packaged/stream.long.rss | MiB | 236.38 / 238.77 / 3.56 [10] | 77.64 / 78.20 / 5.27 [10] | -67.2% |
| packaged/stream.fanout.wall | ms | 472.704 / 499.291 / 43.447 [10] | 364.496 / 377.299 / 16.110 [10] | -22.9% |
| packaged/stream.fanout.cpu | s | 0.545 / 0.600 / 0.070 [10] | 0.370 / 0.390 / 0.030 [10] | -32.1% |
| packaged/stream.fanout.frames | frames | 28 / 32 / 8 [10] | 80000 / 80000 / 0 [10] | 285614.3% |
| packaged/stream.concurrent-1.wall | ms | 69.439 / 104.396 / 44.951 [10] | 38.919 / 44.136 / 6.127 [10] | -44.0% |
| packaged/stream.concurrent-1.cpu | s | 0.095 / 0.170 / 0.090 [10] | 0.050 / 0.050 / 0.010 [10] | -47.4% |
| packaged/stream.concurrent-1.frames | frames | 5 / 6 / 4 [10] | 1600 / 1600 / 0 [10] | 31900.0% |
| packaged/stream.concurrent-4.wall | ms | 285.497 / 452.088 / 178.514 [10] | 217.505 / 222.745 / 7.546 [10] | -23.8% |
| packaged/stream.concurrent-4.cpu | s | 0.305 / 0.380 / 0.100 [10] | 0.170 / 0.180 / 0.010 [10] | -44.3% |
| packaged/stream.concurrent-4.frames | frames | 6 / 7 / 2 [10] | 6400 / 6400 / 0 [10] | 106566.7% |
| packaged/stream.concurrent-16.wall | ms | 2872.811 / 3245.022 / 823.316 [10] | 1977.679 / 2012.670 / 139.118 [10] | -31.2% |
| packaged/stream.concurrent-16.cpu | s | 2.810 / 2.920 / 0.170 [10] | 1.290 / 1.350 / 0.090 [10] | -54.1% |
| packaged/stream.concurrent-16.frames | frames | 18 / 18 / 2 [10] | 25600 / 25600 / 0 [10] | 142122.2% |
| packaged/tools.many.wall | ms | 87.044 / 112.733 / 33.866 [10] | 46.290 / 89.802 / 45.637 [10] | -46.8% |
| packaged/tools.many.cpu | s | 0.100 / 0.140 / 0.050 [10] | 0.060 / 0.070 / 0.020 [10] | -40.0% |
| packaged/attach.short.wall | ms | 100.274 / 131.425 / 47.730 [10] | 46.020 / 59.328 / 16.487 [10] | -54.1% |
| packaged/attach.short.snapshot | B | 41072 / 41072 / 28 [10] | 41044 / 41044 / 0 [10] | -0.1% |
| packaged/attach.long.wall | ms | 119.840 / 192.071 / 96.910 [10] | 91.954 / 113.649 / 29.856 [10] | -23.3% |
| packaged/attach.long.snapshot | B | 224385 / 224413 / 236 [10] | 224385 / 224385 / 0 [10] | 0.0% |
| packaged/fork.large.wall | ms | 97.444 / 227.887 / 137.348 [10] | 91.766 / 138.113 / 55.486 [10] | -5.8% |
| packaged/resume.large.reload | ms | 76.141 / 84.430 / 14.391 [10] | 85.431 / 90.868 / 12.772 [10] | 12.2% |
| packaged/resume.large.attach | ms | 23.688 / 25.709 / 2.795 [10] | 8.729 / 9.264 / 1.019 [10] | -63.2% |
| packaged/compact.wall | ms | 54.668 / 65.564 / 13.807 [10] | 8.485 / 19.689 / 11.549 [10] | -84.5% |
| packaged/compact.cpu | s | 0.065 / 0.150 / 0.090 [10] | 0.010 / 0.020 / 0.010 [10] | -84.6% |
| packaged/daemon.peak-rss.peak | MiB | 380.04 / 383.72 / 75.78 [10] | 228.16 / 230.50 / 10.00 [10] | -40.0% |
| m1/hello.wall | ms | 564.880 / 579.511 / 27.004 [10] | 58.027 / 96.724 / 41.078 [10] | -89.7% |
| m1/hello.rss | MiB | 182.37 / 182.98 / 1.98 [10] | 50.39 / 54.56 / 8.30 [10] | -72.4% |
| m1/host.status.rtt | ms | 0.752 / 0.883 / 0.187 [10] | 0.696 / 3.855 / 3.201 [10] | -7.4% |
| m1/sessions.list.rtt | ms | 0.264 / 0.286 / 0.026 [10] | 0.270 / 0.385 / 0.123 [10] | 2.1% |
| m1/sessions.create.wall | ms | 41.271 / 45.030 / 5.245 [10] | 18.131 / 39.837 / 23.366 [10] | -56.1% |
| m1/sessions.create.rss | MiB | 184.30 / 185.17 / 2.23 [10] | 59.74 / 62.86 / 6.20 [10] | -67.6% |
| m1/attach.empty.wall | ms | 4.047 / 4.655 / 0.768 [10] | 0.903 / 0.999 / 0.171 [10] | -77.7% |
| m1/attach.empty.snapshot | B | 18757 / 18757 / 0 [10] | 18757 / 18757 / 0 [10] | 0.0% |
| m1/e2e.prompt.ack | ms | 4.328 / 5.034 / 1.216 [10] | 1.712 / 2.447 / 0.778 [10] | -60.4% |
| m1/e2e.prompt.first | ms | 13.707 / 14.687 / 2.043 [10] | 9.716 / 10.756 / 2.015 [10] | -29.1% |
| m1/e2e.prompt.provider-to-wire | ms | 0.223 / 0.279 / 0.109 [10] | 0.128 / 0.159 / 0.071 [10] | -42.8% |
| m1/set_thinking.rtt | ms | 2.368 / 3.182 / 1.038 [10] | 1.119 / 2.063 / 0.982 [10] | -52.8% |
| m1/attach.after-three-turns.wall | ms | 2.780 / 3.933 / 1.274 [10] | 0.943 / 1.700 / 0.806 [10] | -66.1% |
| m1/attach.after-three-turns.snapshot | B | 22698 / 22698 / 0 [10] | 22698 / 22698 / 0 [10] | 0.0% |
| m1/stream.long.wall | ms | 368.808 / 375.264 / 9.984 [10] | 335.432 / 341.464 / 15.753 [10] | -9.0% |
| m1/stream.long.cpu | s | 0.480 / 0.490 / 0.020 [10] | 0.300 / 0.320 / 0.020 [10] | -37.5% |
| m1/stream.long.frames | frames | 77 / 117 / 69 [10] | 20000 / 20000 / 0 [10] | 25874.0% |
| m1/stream.long.rss | MiB | 216.89 / 220.19 / 4.08 [10] | 66.31 / 69.39 / 6.11 [10] | -69.4% |
| m1/stream.fanout.wall | ms | 396.321 / 404.309 / 15.040 [10] | 336.007 / 344.274 / 15.172 [10] | -15.2% |
| m1/stream.fanout.cpu | s | 0.465 / 0.480 / 0.030 [10] | 0.335 / 0.340 / 0.020 [10] | -28.0% |
| m1/stream.fanout.frames | frames | 44 / 64 / 24 [10] | 80000 / 80000 / 0 [10] | 181718.2% |
| m1/stream.concurrent-1.wall | ms | 38.929 / 40.362 / 2.443 [10] | 40.318 / 41.622 / 5.701 [10] | 3.6% |
| m1/stream.concurrent-1.cpu | s | 0.050 / 0.050 / 0.010 [10] | 0.030 / 0.030 / 0.000 [10] | -40.0% |
| m1/stream.concurrent-1.frames | frames | 17.5 / 21 / 9 [10] | 1600 / 1600 / 0 [10] | 9042.9% |
| m1/stream.concurrent-4.wall | ms | 152.012 / 157.673 / 10.448 [10] | 111.378 / 117.989 / 8.191 [10] | -26.7% |
| m1/stream.concurrent-4.cpu | s | 0.190 / 0.190 / 0.010 [10] | 0.110 / 0.120 / 0.020 [10] | -42.1% |
| m1/stream.concurrent-4.frames | frames | 7 / 8 / 1 [10] | 6400 / 6400 / 0 [10] | 91328.6% |
| m1/stream.concurrent-16.wall | ms | 576.041 / 604.807 / 41.291 [10] | 513.471 / 537.524 / 33.764 [10] | -10.9% |
| m1/stream.concurrent-16.cpu | s | 0.635 / 0.720 / 0.110 [10] | 0.510 / 0.530 / 0.030 [10] | -19.7% |
| m1/stream.concurrent-16.frames | frames | 21 / 22 / 2 [10] | 25600 / 25600 / 0 [10] | 121804.8% |
| m1/tools.many.wall | ms | 40.813 / 43.952 / 3.937 [10] | 34.270 / 53.095 / 23.195 [10] | -16.0% |
| m1/tools.many.cpu | s | 0.050 / 0.050 / 0.010 [10] | 0.040 / 0.050 / 0.020 [10] | -20.0% |
| m1/attach.short.wall | ms | 21.368 / 23.519 / 3.259 [10] | 15.366 / 16.120 / 2.034 [10] | -28.1% |
| m1/attach.short.snapshot | B | 27730 / 27730 / 0 [10] | 27730 / 27730 / 0 [10] | 0.0% |
| m1/attach.long.wall | ms | 54.638 / 58.837 / 5.413 [10] | 49.064 / 55.905 / 11.232 [10] | -10.2% |
| m1/attach.long.snapshot | B | 211069 / 211069 / 0 [10] | 211069 / 211069 / 0 [10] | 0.0% |
| m1/fork.large.wall | ms | 38.020 / 40.354 / 3.091 [10] | 43.268 / 50.252 / 9.739 [10] | 13.8% |
| m1/resume.large.reload | ms | 35.781 / 37.705 / 3.049 [10] | 44.265 / 46.727 / 4.647 [10] | 23.7% |
| m1/resume.large.attach | ms | 21.465 / 22.995 / 1.931 [10] | 8.606 / 9.011 / 0.875 [10] | -59.9% |
| m1/compact.wall | ms | 6.609 / 7.210 / 1.504 [10] | 4.391 / 8.713 / 4.710 [10] | -33.6% |
| m1/compact.cpu | s | 0.010 / 0.010 / 0.010 [10] | 0.005 / 0.010 / 0.010 [10] | -50.0% |
| m1/daemon.peak-rss.peak | MiB | 303.99 / 308.08 / 16.20 [10] | 193.42 / 198.44 / 8.72 [10] | -36.4% |
| packaged/idle.cpu | s | 0.245 / 0.350 / 0.140 [10] | 0.070 / 0.100 / 0.040 [10] | -71.4% |
| packaged/idle.cpu-percent | % core | 0.816 / 1.166 / 0.466 [10] | 0.233 / 0.333 / 0.133 [10] | -71.4% |
| packaged/idle.rss | MiB | 165.44 / 166.42 / 24.38 [10] | 68.01 / 68.75 / 11.33 [10] | -58.9% |
| packaged/idle.window | s | 30.008 / 30.012 / 0.005 [10] | 30.008 / 30.011 / 0.005 [10] | -0.0% |
| m1/idle.cpu | s | 0.235 / 0.280 / 0.070 [10] | 0.065 / 0.100 / 0.040 [10] | -72.3% |
| m1/idle.cpu-percent | % core | 0.783 / 0.933 / 0.233 [10] | 0.217 / 0.333 / 0.133 [10] | -72.3% |
| m1/idle.rss | MiB | 146.19 / 147.52 / 21.73 [10] | 59.51 / 62.59 / 30.50 [10] | -59.3% |
| m1/idle.window | s | 30.008 / 30.014 / 0.006 [10] | 30.008 / 30.013 / 0.005 [10] | 0.0% |

## Install size

Node: 107.77 MiB. TypeScript packages: 175.46 MiB across 209 package directories. TypeScript total: 283.23 MiB. Rust binary: 66.58 MiB.

## Outcomes

Recorded 44 TypeScript cases. 440 Rust observations matched. 0 cases failed. 0 successful observations had no matching TypeScript result.

No unsuccessful or unmatched cases.

## Rust profiles

Apple sample thread-stack hits. Known waits are excluded from the shares. These are sample counts, not measured CPU durations. An active but unclassified stack is counted as other.

### m1/long

256 working samples, 3204 known wait samples. Raw profile: [m1-long.sample.txt.gz](m1-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 181 | 70.7% |
| extension hooks | 31 | 12.1% |
| other | 25 | 9.8% |
| JSON writing | 9 | 3.5% |
| cloning messages | 7 | 2.7% |
| socket writes | 3 | 1.2% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _platform_memmove  (in libsystem_platform.dylib) | 48 |
| _xzm_free  (in libsystem_malloc.dylib) | 41 |
| _platform_memset  (in libsystem_platform.dylib) | 10 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 9 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 9 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 7 |
| lstat  (in libsystem_kernel.dylib) | 7 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 6 |
| DYLD-STUB$$memcpy  (in felan-daemon) | 5 |
| core::ptr::drop_glue::<serde_json::value::Value>  (in felan-daemon) | 5 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 5 |
| <alloc::string::String as core::clone::Clone>::clone  (in felan-daemon) | 5 |

### m1/concurrent-16

450 working samples, 13126 known wait samples. Raw profile: [m1-concurrent-16.sample.txt.gz](m1-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 276 | 61.3% |
| other | 88 | 19.6% |
| extension hooks | 29 | 6.4% |
| JSON writing | 28 | 6.2% |
| socket writes | 18 | 4.0% |
| cloning messages | 8 | 1.8% |
| SQLite | 3 | 0.7% |

| Function | Self samples |
| --- | ---: |
| _xzm_free  (in libsystem_malloc.dylib) | 67 |
| _platform_memmove  (in libsystem_platform.dylib) | 39 |
| lstat  (in libsystem_kernel.dylib) | 39 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 21 |
| felan_json::write_string  (in felan-daemon) | 20 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 19 |
| __sendto  (in libsystem_kernel.dylib) | 17 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 13 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 13 |
| _platform_memset  (in libsystem_platform.dylib) | 10 |
| <alloc::string::String as core::clone::Clone>::clone  (in felan-daemon) | 9 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 8 |

### packaged/long

301 working samples, 4877 known wait samples. Raw profile: [packaged-long.sample.txt.gz](packaged-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 213 | 70.8% |
| extension hooks | 41 | 13.6% |
| other | 27 | 9.0% |
| JSON writing | 10 | 3.3% |
| cloning messages | 9 | 3.0% |
| socket writes | 1 | 0.3% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _platform_memmove  (in libsystem_platform.dylib) | 51 |
| _xzm_free  (in libsystem_malloc.dylib) | 38 |
| _free  (in libsystem_malloc.dylib) | 20 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 16 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 15 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 12 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 11 |
| core::ptr::drop_glue::<serde_json::value::Value>  (in felan-daemon) | 7 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 6 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 6 |
| __bzero  (in libsystem_platform.dylib) | 6 |
| lstat  (in libsystem_kernel.dylib) | 6 |

### packaged/concurrent-16

681 working samples, 25775 known wait samples. Raw profile: [packaged-concurrent-16.sample.txt.gz](packaged-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 343 | 50.4% |
| other | 132 | 19.4% |
| extension hooks | 119 | 17.5% |
| JSON writing | 53 | 7.8% |
| cloning messages | 21 | 3.1% |
| socket writes | 9 | 1.3% |
| SQLite | 4 | 0.6% |

| Function | Self samples |
| --- | ---: |
| _xzm_free  (in libsystem_malloc.dylib) | 79 |
| lstat  (in libsystem_kernel.dylib) | 68 |
| _platform_memmove  (in libsystem_platform.dylib) | 57 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 37 |
| felan_json::write_string  (in felan-daemon) | 36 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 27 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 23 |
| _platform_memset  (in libsystem_platform.dylib) | 21 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 18 |
| _free  (in libsystem_malloc.dylib) | 15 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 13 |
| core::ptr::drop_glue::<serde_json::value::Value>  (in felan-daemon) | 11 |

