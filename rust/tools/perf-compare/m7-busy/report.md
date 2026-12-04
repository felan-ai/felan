# Daemon performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Load averages at start: 2.95, 3.38, 3.50. At end: 6.88, 5.24, 4.39.
These numbers are indicative. Concurrent builds, scheduling, and disk cache state can affect measurements.

Cells show median / p95 / spread [successful measured samples]. Spread is max minus min. Each daemon and host drops its first trial.
Frame counts are separate observations. Stream checks require contiguous offsets and identical complete text, not identical frame boundaries.

| Metric | Unit | TypeScript | Rust | Median change |
| --- | --- | ---: | ---: | ---: |
| packaged/hello.wall | ms | 636.072 / 675.182 / 42.677 [10] | 55.345 / 59.649 / 6.069 [10] | -91.3% |
| packaged/hello.rss | MiB | 193.30 / 194.05 / 1.75 [10] | 46.42 / 52.94 / 6.58 [10] | -76.0% |
| packaged/host.status.rtt | ms | 0.863 / 0.971 / 0.129 [10] | 0.658 / 0.703 / 0.068 [10] | -23.8% |
| packaged/sessions.list.rtt | ms | 0.238 / 0.259 / 0.035 [10] | 0.263 / 0.272 / 0.017 [10] | 10.6% |
| packaged/sessions.create.wall | ms | 253.577 / 465.293 / 247.001 [10] | 199.505 / 576.020 / 408.719 [10] | -21.3% |
| packaged/sessions.create.rss | MiB | 198.64 / 198.97 / 1.75 [10] | 63.09 / 68.30 / 5.42 [10] | -68.2% |
| packaged/attach.empty.wall | ms | 5.229 / 5.505 / 0.416 [10] | 1.146 / 1.722 / 0.641 [10] | -78.1% |
| packaged/attach.empty.snapshot | B | 31928 / 31928 / 0 [10] | 31928 / 31928 / 0 [10] | 0.0% |
| packaged/e2e.prompt.ack | ms | 4.390 / 4.991 / 1.137 [10] | 1.464 / 1.510 / 0.084 [10] | -66.7% |
| packaged/e2e.prompt.first | ms | 14.062 / 15.309 / 1.893 [10] | 10.299 / 10.516 / 1.409 [10] | -26.8% |
| packaged/e2e.prompt.provider-to-wire | ms | 0.164 / 0.231 / 0.073 [10] | 0.081 / 0.090 / 0.014 [10] | -51.0% |
| packaged/set_thinking.rtt | ms | 2.492 / 2.627 / 0.256 [10] | 1.090 / 1.427 / 0.360 [10] | -56.3% |
| packaged/attach.after-three-turns.wall | ms | 4.164 / 4.386 / 0.536 [10] | 1.030 / 1.140 / 0.153 [10] | -75.3% |
| packaged/attach.after-three-turns.snapshot | B | 36097 / 36097 / 0 [10] | 36097 / 36097 / 0 [10] | 0.0% |
| packaged/stream.long.wall | ms | 419.866 / 426.353 / 10.384 [10] | 391.959 / 405.324 / 35.070 [10] | -6.6% |
| packaged/stream.long.cpu | s | 0.540 / 0.550 / 0.020 [10] | 0.180 / 0.190 / 0.020 [10] | -66.7% |
| packaged/stream.long.frames | frames | 40 / 76 / 69 [10] | 1789.5 / 1793 / 10 [10] | 4373.8% |
| packaged/stream.long.rss | MiB | 237.14 / 237.77 / 1.67 [10] | 72.95 / 77.06 / 4.56 [10] | -69.2% |
| packaged/stream.fanout.wall | ms | 463.266 / 484.117 / 26.753 [10] | 435.938 / 504.166 / 93.785 [10] | -5.9% |
| packaged/stream.fanout.cpu | s | 0.540 / 0.590 / 0.060 [10] | 0.200 / 0.210 / 0.020 [10] | -63.0% |
| packaged/stream.fanout.frames | frames | 34 / 48 / 20 [10] | 7244 / 7324 / 116 [10] | 21205.9% |
| packaged/stream.burst.wall | ms | 448.114 / 458.223 / 14.601 [10] | 187.326 / 191.366 / 8.536 [10] | -58.2% |
| packaged/stream.burst.cpu | s | 0.510 / 0.580 / 0.080 [10] | 0.180 / 0.190 / 0.020 [10] | -64.7% |
| packaged/stream.burst.frames | frames | 2 / 3 / 1 [10] | 1697 / 1697 / 1 [10] | 84750.0% |
| packaged/stream.concurrent-1.wall | ms | 54.004 / 56.038 / 3.074 [10] | 42.257 / 46.477 / 7.174 [10] | -21.8% |
| packaged/stream.concurrent-1.cpu | s | 0.060 / 0.080 / 0.030 [10] | 0.030 / 0.030 / 0.010 [10] | -50.0% |
| packaged/stream.concurrent-1.frames | frames | 12 / 16 / 8 [10] | 144 / 146 / 3 [10] | 1100.0% |
| packaged/stream.concurrent-4.wall | ms | 286.410 / 291.543 / 11.089 [10] | 164.989 / 167.826 / 6.979 [10] | -42.4% |
| packaged/stream.concurrent-4.cpu | s | 0.330 / 0.340 / 0.010 [10] | 0.160 / 0.170 / 0.010 [10] | -51.5% |
| packaged/stream.concurrent-4.frames | frames | 7 / 7 / 1 [10] | 2178 / 2180 / 9 [10] | 31014.3% |
| packaged/stream.concurrent-16.wall | ms | 2864.586 / 2960.787 / 167.558 [10] | 1693.094 / 1716.449 / 235.852 [10] | -40.9% |
| packaged/stream.concurrent-16.cpu | s | 2.890 / 3.100 / 0.290 [10] | 0.955 / 0.990 / 0.060 [10] | -67.0% |
| packaged/stream.concurrent-16.frames | frames | 18 / 18 / 0 [10] | 16972.5 / 17028 / 80 [10] | 94191.7% |
| packaged/tools.many.wall | ms | 81.908 / 116.545 / 37.348 [10] | 32.389 / 34.584 / 2.695 [10] | -60.5% |
| packaged/tools.many.cpu | s | 0.090 / 0.140 / 0.050 [10] | 0.045 / 0.050 / 0.010 [10] | -50.0% |
| packaged/attach.short.wall | ms | 95.883 / 108.263 / 22.136 [10] | 39.860 / 43.165 / 5.735 [10] | -58.4% |
| packaged/attach.short.snapshot | B | 41125 / 41139 / 28 [10] | 41111 / 41111 / 0 [10] | -0.0% |
| packaged/attach.long.wall | ms | 124.638 / 189.063 / 94.754 [10] | 60.378 / 62.725 / 5.236 [10] | -51.6% |
| packaged/attach.long.snapshot | B | 224452 / 224452 / 208 [10] | 224452 / 224452 / 0 [10] | 0.0% |
| packaged/fork.large.wall | ms | 94.120 / 135.865 / 43.474 [10] | 57.605 / 62.654 / 7.362 [10] | -38.8% |
| packaged/resume.large.reload | ms | 71.455 / 78.029 / 7.433 [10] | 52.877 / 55.600 / 4.975 [10] | -26.0% |
| packaged/resume.large.attach | ms | 23.634 / 24.587 / 1.313 [10] | 6.070 / 6.464 / 0.532 [10] | -74.3% |
| packaged/compact.wall | ms | 55.009 / 61.829 / 9.173 [10] | 7.520 / 7.978 / 0.917 [10] | -86.3% |
| packaged/compact.cpu | s | 0.070 / 0.070 / 0.000 [10] | 0.020 / 0.030 / 0.010 [10] | -71.4% |
| packaged/daemon.peak-rss.peak | MiB | 392.52 / 396.73 / 67.50 [10] | 215.33 / 217.14 / 4.08 [10] | -45.1% |
| m1/hello.wall | ms | 551.381 / 593.391 / 44.705 [10] | 54.919 / 58.393 / 4.822 [10] | -90.0% |
| m1/hello.rss | MiB | 182.35 / 183.83 / 3.59 [10] | 46.34 / 52.84 / 6.58 [10] | -74.6% |
| m1/host.status.rtt | ms | 0.740 / 0.850 / 0.165 [10] | 0.653 / 0.683 / 0.046 [10] | -11.8% |
| m1/sessions.list.rtt | ms | 0.268 / 0.345 / 0.102 [10] | 0.263 / 0.276 / 0.021 [10] | -2.0% |
| m1/sessions.create.wall | ms | 40.353 / 41.578 / 2.253 [10] | 17.451 / 18.856 / 2.967 [10] | -56.8% |
| m1/sessions.create.rss | MiB | 184.24 / 185.91 / 3.77 [10] | 56.91 / 62.27 / 5.44 [10] | -69.1% |
| m1/attach.empty.wall | ms | 3.918 / 4.086 / 0.313 [10] | 0.876 / 0.931 / 0.147 [10] | -77.6% |
| m1/attach.empty.snapshot | B | 18824 / 18824 / 0 [10] | 18824 / 18824 / 0 [10] | 0.0% |
| m1/e2e.prompt.ack | ms | 3.907 / 4.265 / 0.431 [10] | 1.450 / 1.546 / 0.124 [10] | -62.9% |
| m1/e2e.prompt.first | ms | 13.556 / 13.999 / 0.714 [10] | 9.527 / 10.036 / 1.550 [10] | -29.7% |
| m1/e2e.prompt.provider-to-wire | ms | 0.162 / 0.189 / 0.039 [10] | 0.080 / 0.120 / 0.044 [10] | -50.6% |
| m1/set_thinking.rtt | ms | 2.215 / 2.382 / 0.234 [10] | 1.026 / 1.076 / 0.088 [10] | -53.7% |
| m1/attach.after-three-turns.wall | ms | 3.043 / 3.328 / 0.695 [10] | 0.775 / 0.814 / 0.063 [10] | -74.5% |
| m1/attach.after-three-turns.snapshot | B | 22765 / 22765 / 0 [10] | 22765 / 22765 / 0 [10] | 0.0% |
| m1/stream.long.wall | ms | 380.306 / 385.686 / 13.842 [10] | 415.325 / 448.235 / 67.810 [10] | 9.2% |
| m1/stream.long.cpu | s | 0.490 / 0.510 / 0.030 [10] | 0.165 / 0.170 / 0.010 [10] | -66.3% |
| m1/stream.long.frames | frames | 187.5 / 203 / 40 [10] | 1793 / 1796 / 10 [10] | 856.3% |
| m1/stream.long.rss | MiB | 217.91 / 220.48 / 4.81 [10] | 62.87 / 67.91 / 5.20 [10] | -71.2% |
| m1/stream.fanout.wall | ms | 403.184 / 413.860 / 14.552 [10] | 393.674 / 449.576 / 83.755 [10] | -2.4% |
| m1/stream.fanout.cpu | s | 0.480 / 0.500 / 0.020 [10] | 0.180 / 0.190 / 0.010 [10] | -62.5% |
| m1/stream.fanout.frames | frames | 278 / 388 / 244 [10] | 7176 / 7256 / 120 [10] | 2481.3% |
| m1/stream.burst.wall | ms | 357.650 / 369.402 / 16.790 [10] | 174.337 / 183.470 / 14.374 [10] | -51.3% |
| m1/stream.burst.cpu | s | 0.380 / 0.390 / 0.020 [10] | 0.150 / 0.160 / 0.020 [10] | -60.5% |
| m1/stream.burst.frames | frames | 3 / 3 / 0 [10] | 1696 / 1696 / 0 [10] | 56433.3% |
| m1/stream.concurrent-1.wall | ms | 38.374 / 45.673 / 8.793 [10] | 40.120 / 42.410 / 6.606 [10] | 4.6% |
| m1/stream.concurrent-1.cpu | s | 0.040 / 0.050 / 0.010 [10] | 0.020 / 0.020 / 0.010 [10] | -50.0% |
| m1/stream.concurrent-1.frames | frames | 21 / 22 / 3 [10] | 144 / 144 / 2 [10] | 585.7% |
| m1/stream.concurrent-4.wall | ms | 142.827 / 144.524 / 3.833 [10] | 70.058 / 73.609 / 4.529 [10] | -50.9% |
| m1/stream.concurrent-4.cpu | s | 0.160 / 0.170 / 0.010 [10] | 0.070 / 0.070 / 0.010 [10] | -56.3% |
| m1/stream.concurrent-4.frames | frames | 8 / 9 / 1 [10] | 2169 / 2170 / 1 [10] | 27012.5% |
| m1/stream.concurrent-16.wall | ms | 566.189 / 573.565 / 18.900 [10] | 323.927 / 338.696 / 21.791 [10] | -42.8% |
| m1/stream.concurrent-16.cpu | s | 0.610 / 0.720 / 0.120 [10] | 0.305 / 0.320 / 0.020 [10] | -50.0% |
| m1/stream.concurrent-16.frames | frames | 21 / 22 / 1 [10] | 17089 / 17094 / 86 [10] | 81276.2% |
| m1/tools.many.wall | ms | 40.021 / 44.661 / 5.435 [10] | 22.875 / 25.639 / 3.845 [10] | -42.8% |
| m1/tools.many.cpu | s | 0.040 / 0.060 / 0.020 [10] | 0.030 / 0.040 / 0.010 [10] | -25.0% |
| m1/attach.short.wall | ms | 20.579 / 24.916 / 4.943 [10] | 14.802 / 16.022 / 1.879 [10] | -28.1% |
| m1/attach.short.snapshot | B | 27797 / 27797 / 0 [10] | 27797 / 27797 / 0 [10] | 0.0% |
| m1/attach.long.wall | ms | 54.738 / 61.634 / 8.448 [10] | 32.778 / 34.954 / 2.778 [10] | -40.1% |
| m1/attach.long.snapshot | B | 211136 / 211136 / 0 [10] | 211136 / 211136 / 0 [10] | 0.0% |
| m1/fork.large.wall | ms | 38.267 / 39.355 / 1.529 [10] | 29.088 / 31.115 / 2.675 [10] | -24.0% |
| m1/resume.large.reload | ms | 35.078 / 36.189 / 1.895 [10] | 29.258 / 31.115 / 2.496 [10] | -16.6% |
| m1/resume.large.attach | ms | 21.416 / 22.203 / 1.383 [10] | 5.729 / 6.015 / 0.433 [10] | -73.2% |
| m1/compact.wall | ms | 6.183 / 6.784 / 0.966 [10] | 3.469 / 3.837 / 0.492 [10] | -43.9% |
| m1/compact.cpu | s | 0.010 / 0.010 / 0.000 [10] | 0.000 / 0.010 / 0.010 [10] | -100.0% |
| m1/daemon.peak-rss.peak | MiB | 323.34 / 326.98 / 47.86 [10] | 183.05 / 184.88 / 2.97 [10] | -43.4% |
| packaged/idle.cpu | s | 0.190 / 0.200 / 0.020 [10] | 0.040 / 0.050 / 0.010 [10] | -78.9% |
| packaged/idle.cpu-percent | % core | 0.633 / 0.667 / 0.067 [10] | 0.133 / 0.167 / 0.033 [10] | -78.9% |
| packaged/idle.rss | MiB | 164.91 / 166.16 / 2.41 [10] | 62.86 / 63.39 / 0.66 [10] | -61.9% |
| packaged/idle.window | s | 30.008 / 30.008 / 0.002 [10] | 30.008 / 30.008 / 0.002 [10] | 0.0% |
| m1/idle.cpu | s | 0.180 / 0.190 / 0.020 [10] | 0.040 / 0.050 / 0.010 [10] | -77.8% |
| m1/idle.cpu-percent | % core | 0.600 / 0.633 / 0.067 [10] | 0.133 / 0.167 / 0.033 [10] | -77.8% |
| m1/idle.rss | MiB | 146.82 / 147.16 / 1.25 [10] | 56.48 / 61.92 / 5.53 [10] | -61.5% |
| m1/idle.window | s | 30.008 / 30.008 / 0.003 [10] | 30.008 / 30.008 / 0.002 [10] | -0.0% |

## Install size

Node: 107.77 MiB. TypeScript packages: 175.46 MiB across 209 package directories. TypeScript total: 283.23 MiB. Rust binary: 70.24 MiB.

## Outcomes

Recorded 46 TypeScript cases. 460 Rust observations matched. 0 cases failed. 0 successful observations had no matching TypeScript result.

No unsuccessful or unmatched cases.

## Rust profiles

Apple sample thread-stack hits. Known waits are excluded from the shares. These are sample counts, not measured CPU durations. An active but unclassified stack is counted as other.

### m1/long

112 working samples, 3108 known wait samples. Raw profile: [m1-long.sample.txt.gz](m1-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 67 | 59.8% |
| other | 33 | 29.5% |
| JSON writing | 7 | 6.3% |
| cloning messages | 3 | 2.7% |
| socket writes | 1 | 0.9% |
| extension hooks | 1 | 0.9% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| __recvfrom  (in libsystem_kernel.dylib) | 10 |
| _xzm_free  (in libsystem_malloc.dylib) | 9 |
| _platform_memmove  (in libsystem_platform.dylib) | 8 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 6 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 5 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 4 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 4 |
| lstat  (in libsystem_kernel.dylib) | 4 |
| <indexmap::map::IndexMap<alloc::string::String, serde_json::value::Value>>::get_index_of::<str>  (in felan-daemon) | 3 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&str>  (in felan-daemon) | 3 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::insert_full  (in felan-daemon) | 3 |
| __rustc::__rdl_alloc  (in felan-daemon) | 2 |

### m1/concurrent-16

230 working samples, 14080 known wait samples. Raw profile: [m1-concurrent-16.sample.txt.gz](m1-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 122 | 53.0% |
| other | 83 | 36.1% |
| JSON writing | 16 | 7.0% |
| cloning messages | 3 | 1.3% |
| extension hooks | 3 | 1.3% |
| SQLite | 2 | 0.9% |
| socket writes | 1 | 0.4% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 34 |
| _platform_memmove  (in libsystem_platform.dylib) | 17 |
| _xzm_free  (in libsystem_malloc.dylib) | 16 |
| <tokio::runtime::io::driver::Driver>::turn  (in felan-daemon) | 8 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 7 |
| _platform_memset  (in libsystem_platform.dylib) | 6 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 6 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 6 |
| mach_absolute_time  (in libsystem_kernel.dylib) | 6 |
| <alloc::string::String as core::clone::Clone>::clone  (in felan-daemon) | 5 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 5 |
| _free  (in libsystem_malloc.dylib) | 4 |

### packaged/long

113 working samples, 5501 known wait samples. Raw profile: [packaged-long.sample.txt.gz](packaged-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 69 | 61.1% |
| other | 26 | 23.0% |
| JSON writing | 9 | 8.0% |
| cloning messages | 5 | 4.4% |
| extension hooks | 4 | 3.5% |
| SQLite | 0 | 0.0% |
| socket writes | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 10 |
| _platform_memmove  (in libsystem_platform.dylib) | 10 |
| _xzm_free  (in libsystem_malloc.dylib) | 8 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 7 |
| __recvfrom  (in libsystem_kernel.dylib) | 7 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 6 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 4 |
| eventsource_stream::parser::line  (in felan-daemon) | 4 |
| lstat  (in libsystem_kernel.dylib) | 4 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 3 |
| DYLD-STUB$$malloc  (in felan-daemon) | 3 |
| _platform_memset  (in libsystem_platform.dylib) | 3 |

### packaged/concurrent-16

359 working samples, 19565 known wait samples. Raw profile: [packaged-concurrent-16.sample.txt.gz](packaged-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 179 | 49.9% |
| other | 99 | 27.6% |
| extension hooks | 50 | 13.9% |
| JSON writing | 14 | 3.9% |
| cloning messages | 8 | 2.2% |
| socket writes | 5 | 1.4% |
| SQLite | 4 | 1.1% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 43 |
| _platform_memmove  (in libsystem_platform.dylib) | 38 |
| _xzm_free  (in libsystem_malloc.dylib) | 29 |
| __open  (in libsystem_kernel.dylib) | 16 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 10 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 9 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 9 |
| core::ptr::drop_glue::<serde_json::value::Value>  (in felan-daemon) | 7 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 5 |
| _platform_memset  (in libsystem_platform.dylib) | 5 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&core::any::TypeId>  (in felan-daemon) | 5 |
| __sendto  (in libsystem_kernel.dylib) | 5 |

