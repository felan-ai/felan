# Daemon performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Load averages at start: 3.05, 4.61, 6.10. At end: 2.43, 2.86, 4.25.
These numbers are indicative. Concurrent builds, scheduling, and disk cache state can affect measurements.

Cells show median / p95 / spread [successful measured samples]. Spread is max minus min. Each daemon and host drops its first trial.
Frame counts are separate observations. Stream checks require contiguous offsets and identical complete text, not identical frame boundaries.

| Metric | Unit | TypeScript | Rust | Median change |
| --- | --- | ---: | ---: | ---: |
| packaged/hello.wall | ms | 703.865 / 756.838 / 117.445 [10] | 63.839 / 71.540 / 12.062 [10] | -90.9% |
| packaged/hello.rss | MiB | 193.25 / 194.36 / 2.42 [10] | 56.13 / 56.86 / 0.83 [10] | -71.0% |
| packaged/host.status.rtt | ms | 0.844 / 1.144 / 0.348 [10] | 0.676 / 0.752 / 0.112 [10] | -19.9% |
| packaged/sessions.list.rtt | ms | 0.247 / 0.258 / 0.034 [10] | 0.270 / 0.306 / 0.049 [10] | 9.5% |
| packaged/sessions.create.wall | ms | 95.860 / 107.116 / 14.154 [10] | 39.120 / 50.025 / 11.857 [10] | -59.2% |
| packaged/sessions.create.rss | MiB | 198.36 / 199.36 / 2.30 [10] | 69.07 / 70.14 / 1.28 [10] | -65.2% |
| packaged/attach.empty.wall | ms | 5.168 / 5.485 / 0.595 [10] | 1.157 / 1.547 / 0.508 [10] | -77.6% |
| packaged/attach.empty.snapshot | B | 31964 / 31964 / 0 [10] | 31964 / 31964 / 0 [10] | 0.0% |
| packaged/e2e.prompt.ack | ms | 4.945 / 5.443 / 0.717 [10] | 1.738 / 1.887 / 0.310 [10] | -64.9% |
| packaged/e2e.prompt.first | ms | 15.317 / 16.667 / 3.168 [10] | 11.172 / 11.718 / 2.228 [10] | -27.1% |
| packaged/e2e.prompt.provider-to-wire | ms | 0.234 / 0.448 / 0.229 [10] | 0.115 / 0.124 / 0.012 [10] | -50.9% |
| packaged/set_thinking.rtt | ms | 2.844 / 4.087 / 1.502 [10] | 1.359 / 1.584 / 0.467 [10] | -52.2% |
| packaged/attach.after-three-turns.wall | ms | 4.520 / 5.131 / 1.129 [10] | 1.197 / 1.335 / 0.350 [10] | -73.5% |
| packaged/attach.after-three-turns.snapshot | B | 36133 / 36133 / 0 [10] | 36133 / 36133 / 0 [10] | 0.0% |
| packaged/stream.long.wall | ms | 420.679 / 433.375 / 19.987 [10] | 494.633 / 535.662 / 155.798 [10] | 17.6% |
| packaged/stream.long.cpu | s | 0.530 / 0.560 / 0.040 [10] | 0.200 / 0.210 / 0.030 [10] | -62.3% |
| packaged/stream.long.frames | frames | 21.5 / 53 / 48 [10] | 1831.5 / 1847 / 57 [10] | 8418.6% |
| packaged/stream.long.rss | MiB | 237.15 / 238.25 / 2.39 [10] | 76.53 / 77.56 / 1.30 [10] | -67.7% |
| packaged/stream.fanout.wall | ms | 463.303 / 511.676 / 60.215 [10] | 515.768 / 526.229 / 69.583 [10] | 11.3% |
| packaged/stream.fanout.cpu | s | 0.540 / 0.600 / 0.070 [10] | 0.220 / 0.240 / 0.040 [10] | -59.3% |
| packaged/stream.fanout.frames | frames | 32 / 40 / 16 [10] | 7384 / 7420 / 140 [10] | 22975.0% |
| packaged/stream.burst.wall | ms | 442.342 / 548.445 / 113.360 [10] | 192.239 / 201.847 / 15.549 [10] | -56.5% |
| packaged/stream.burst.cpu | s | 0.500 / 0.670 / 0.180 [10] | 0.185 / 0.190 / 0.010 [10] | -63.0% |
| packaged/stream.burst.frames | frames | 2.5 / 3 / 1 [10] | 1697 / 1698 / 2 [10] | 67780.0% |
| packaged/stream.concurrent-1.wall | ms | 54.066 / 77.121 / 25.229 [10] | 42.238 / 48.898 / 13.759 [10] | -21.9% |
| packaged/stream.concurrent-1.cpu | s | 0.060 / 0.090 / 0.040 [10] | 0.030 / 0.030 / 0.010 [10] | -50.0% |
| packaged/stream.concurrent-1.frames | frames | 12 / 16 / 11 [10] | 144 / 147 / 6 [10] | 1100.0% |
| packaged/stream.concurrent-4.wall | ms | 286.456 / 358.360 / 106.223 [10] | 167.582 / 170.435 / 6.376 [10] | -41.5% |
| packaged/stream.concurrent-4.cpu | s | 0.335 / 0.400 / 0.120 [10] | 0.160 / 0.160 / 0.010 [10] | -52.2% |
| packaged/stream.concurrent-4.frames | frames | 6 / 7 / 1 [10] | 2177.5 / 2180 / 10 [10] | 36191.7% |
| packaged/stream.concurrent-16.wall | ms | 2879.520 / 3180.821 / 665.385 [10] | 1494.358 / 1690.274 / 397.803 [10] | -48.1% |
| packaged/stream.concurrent-16.cpu | s | 2.920 / 3.300 / 0.550 [10] | 0.960 / 1.030 / 0.090 [10] | -67.1% |
| packaged/stream.concurrent-16.frames | frames | 18 / 18 / 0 [10] | 16967.5 / 17147 / 204 [10] | 94163.9% |
| packaged/tools.many.wall | ms | 105.894 / 120.563 / 41.098 [10] | 32.156 / 34.158 / 3.901 [10] | -69.6% |
| packaged/tools.many.cpu | s | 0.120 / 0.140 / 0.060 [10] | 0.040 / 0.050 / 0.010 [10] | -66.7% |
| packaged/attach.short.wall | ms | 93.529 / 136.794 / 52.378 [10] | 34.352 / 41.457 / 8.946 [10] | -63.3% |
| packaged/attach.short.snapshot | B | 41147 / 41175 / 28 [10] | 41147 / 41147 / 0 [10] | 0.0% |
| packaged/attach.long.wall | ms | 98.340 / 162.857 / 67.293 [10] | 58.055 / 62.078 / 7.892 [10] | -41.0% |
| packaged/attach.long.snapshot | B | 224478 / 224506 / 28 [10] | 224478 / 224478 / 0 [10] | 0.0% |
| packaged/fork.large.wall | ms | 93.449 / 280.416 / 189.435 [10] | 54.106 / 58.250 / 5.433 [10] | -42.1% |
| packaged/resume.large.reload | ms | 71.593 / 85.030 / 14.161 [10] | 49.166 / 56.882 / 9.970 [10] | -31.3% |
| packaged/resume.large.attach | ms | 23.841 / 34.086 / 11.518 [10] | 5.565 / 5.959 / 0.852 [10] | -76.7% |
| packaged/compact.wall | ms | 53.226 / 57.592 / 5.376 [10] | 6.660 / 10.009 / 4.119 [10] | -87.5% |
| packaged/compact.cpu | s | 0.065 / 0.080 / 0.020 [10] | 0.010 / 0.020 / 0.010 [10] | -84.6% |
| packaged/daemon.peak-rss.peak | MiB | 386.16 / 393.64 / 44.45 [10] | 159.76 / 163.80 / 5.88 [10] | -58.6% |
| m1/hello.wall | ms | 566.645 / 682.236 / 121.227 [10] | 59.316 / 75.098 / 17.937 [10] | -89.5% |
| m1/hello.rss | MiB | 181.01 / 183.16 / 2.92 [10] | 56.02 / 56.13 / 0.17 [10] | -69.0% |
| m1/host.status.rtt | ms | 0.768 / 1.091 / 0.394 [10] | 0.682 / 0.717 / 0.075 [10] | -11.2% |
| m1/sessions.list.rtt | ms | 0.277 / 0.517 / 0.272 [10] | 0.265 / 0.289 / 0.031 [10] | -4.4% |
| m1/sessions.create.wall | ms | 46.211 / 66.431 / 21.131 [10] | 21.938 / 25.316 / 5.520 [10] | -52.5% |
| m1/sessions.create.rss | MiB | 182.98 / 185.39 / 3.25 [10] | 63.02 / 63.16 / 0.19 [10] | -65.6% |
| m1/attach.empty.wall | ms | 4.024 / 4.824 / 1.111 [10] | 0.849 / 0.987 / 0.280 [10] | -78.9% |
| m1/attach.empty.snapshot | B | 18860 / 18860 / 0 [10] | 18860 / 18860 / 0 [10] | 0.0% |
| m1/e2e.prompt.ack | ms | 4.840 / 5.272 / 0.828 [10] | 1.779 / 2.005 / 0.557 [10] | -63.2% |
| m1/e2e.prompt.first | ms | 14.692 / 15.704 / 1.906 [10] | 9.981 / 10.705 / 1.385 [10] | -32.1% |
| m1/e2e.prompt.provider-to-wire | ms | 0.219 / 0.373 / 0.165 [10] | 0.117 / 0.127 / 0.016 [10] | -46.4% |
| m1/set_thinking.rtt | ms | 2.737 / 3.247 / 0.886 [10] | 1.297 / 1.462 / 0.416 [10] | -52.6% |
| m1/attach.after-three-turns.wall | ms | 3.485 / 3.922 / 1.067 [10] | 0.961 / 1.119 / 0.309 [10] | -72.4% |
| m1/attach.after-three-turns.snapshot | B | 22801 / 22801 / 0 [10] | 22801 / 22801 / 0 [10] | 0.0% |
| m1/stream.long.wall | ms | 375.317 / 402.006 / 31.334 [10] | 473.146 / 572.556 / 172.431 [10] | 26.1% |
| m1/stream.long.cpu | s | 0.485 / 0.530 / 0.060 [10] | 0.185 / 0.200 / 0.030 [10] | -61.9% |
| m1/stream.long.frames | frames | 178.5 / 194 / 124 [10] | 1824.5 / 1865 / 70 [10] | 922.1% |
| m1/stream.long.rss | MiB | 218.67 / 221.86 / 4.25 [10] | 67.45 / 67.55 / 0.17 [10] | -69.2% |
| m1/stream.fanout.wall | ms | 403.098 / 411.727 / 14.013 [10] | 515.008 / 545.487 / 166.877 [10] | 27.8% |
| m1/stream.fanout.cpu | s | 0.480 / 0.490 / 0.020 [10] | 0.210 / 0.220 / 0.040 [10] | -56.3% |
| m1/stream.fanout.frames | frames | 258 / 440 / 292 [10] | 7380 / 7436 / 276 [10] | 2760.5% |
| m1/stream.burst.wall | ms | 354.352 / 390.925 / 41.762 [10] | 176.492 / 183.544 / 9.547 [10] | -50.2% |
| m1/stream.burst.cpu | s | 0.380 / 0.420 / 0.050 [10] | 0.160 / 0.160 / 0.010 [10] | -57.9% |
| m1/stream.burst.frames | frames | 3 / 3 / 0 [10] | 1696 / 1696 / 0 [10] | 56433.3% |
| m1/stream.concurrent-1.wall | ms | 38.213 / 40.379 / 3.305 [10] | 40.084 / 41.974 / 8.109 [10] | 4.9% |
| m1/stream.concurrent-1.cpu | s | 0.040 / 0.060 / 0.030 [10] | 0.020 / 0.020 / 0.010 [10] | -50.0% |
| m1/stream.concurrent-1.frames | frames | 21 / 24 / 9 [10] | 143.5 / 145 / 3 [10] | 583.3% |
| m1/stream.concurrent-4.wall | ms | 141.226 / 149.283 / 10.278 [10] | 70.881 / 75.601 / 6.668 [10] | -49.8% |
| m1/stream.concurrent-4.cpu | s | 0.160 / 0.180 / 0.030 [10] | 0.070 / 0.070 / 0.000 [10] | -56.2% |
| m1/stream.concurrent-4.frames | frames | 8 / 9 / 2 [10] | 2169 / 2169 / 0 [10] | 27012.5% |
| m1/stream.concurrent-16.wall | ms | 567.108 / 674.204 / 115.723 [10] | 329.862 / 344.320 / 17.298 [10] | -41.8% |
| m1/stream.concurrent-16.cpu | s | 0.670 / 0.730 / 0.130 [10] | 0.310 / 0.330 / 0.020 [10] | -53.7% |
| m1/stream.concurrent-16.frames | frames | 22 / 23 / 2 [10] | 17092.5 / 17103 / 29 [10] | 77593.2% |
| m1/tools.many.wall | ms | 40.844 / 65.338 / 25.371 [10] | 21.821 / 25.854 / 4.893 [10] | -46.6% |
| m1/tools.many.cpu | s | 0.050 / 0.070 / 0.030 [10] | 0.030 / 0.040 / 0.010 [10] | -40.0% |
| m1/attach.short.wall | ms | 20.647 / 34.092 / 14.371 [10] | 13.554 / 15.961 / 3.436 [10] | -34.4% |
| m1/attach.short.snapshot | B | 27833 / 27833 / 0 [10] | 27833 / 27833 / 0 [10] | 0.0% |
| m1/attach.long.wall | ms | 53.876 / 68.992 / 16.904 [10] | 29.205 / 35.405 / 7.423 [10] | -45.8% |
| m1/attach.long.snapshot | B | 211164 / 211164 / 0 [10] | 211164 / 211164 / 0 [10] | 0.0% |
| m1/fork.large.wall | ms | 36.799 / 48.597 / 12.461 [10] | 26.679 / 30.945 / 5.747 [10] | -27.5% |
| m1/resume.large.reload | ms | 34.509 / 43.058 / 9.787 [10] | 27.054 / 41.237 / 15.665 [10] | -21.6% |
| m1/resume.large.attach | ms | 21.121 / 21.948 / 1.299 [10] | 5.282 / 7.612 / 2.702 [10] | -75.0% |
| m1/compact.wall | ms | 6.003 / 6.713 / 0.906 [10] | 3.208 / 4.287 / 1.309 [10] | -46.6% |
| m1/compact.cpu | s | 0.010 / 0.010 / 0.010 [10] | 0.005 / 0.010 / 0.010 [10] | -50.0% |
| m1/daemon.peak-rss.peak | MiB | 319.23 / 327.38 / 59.86 [10] | 127.81 / 128.03 / 1.64 [10] | -60.0% |
| packaged/idle.cpu | s | 0.260 / 0.280 / 0.040 [10] | 0.070 / 0.080 / 0.010 [10] | -73.1% |
| packaged/idle.cpu-percent | % core | 0.866 / 0.933 / 0.133 [10] | 0.233 / 0.267 / 0.033 [10] | -73.1% |
| packaged/idle.rss | MiB | 165.59 / 168.45 / 3.39 [10] | 68.95 / 69.17 / 0.39 [10] | -58.4% |
| packaged/idle.window | s | 30.010 / 30.012 / 0.004 [10] | 30.010 / 30.013 / 0.005 [10] | -0.0% |
| m1/idle.cpu | s | 0.260 / 0.260 / 0.010 [10] | 0.080 / 0.080 / 0.010 [10] | -69.2% |
| m1/idle.cpu-percent | % core | 0.866 / 0.866 / 0.033 [10] | 0.267 / 0.267 / 0.033 [10] | -69.2% |
| m1/idle.rss | MiB | 146.49 / 146.81 / 0.72 [10] | 62.88 / 63.16 / 0.47 [10] | -57.1% |
| m1/idle.window | s | 30.011 / 30.012 / 0.004 [10] | 30.010 / 30.011 / 0.004 [10] | -0.0% |

## Install size

Node: 107.77 MiB. TypeScript packages: 176.11 MiB across 211 package directories. TypeScript total: 283.88 MiB. Rust binary: 79.14 MiB.

## Outcomes

Recorded 46 TypeScript cases. 460 Rust observations matched. 0 cases failed. 0 successful observations had no matching TypeScript result.

No unsuccessful or unmatched cases.

## Rust profiles

Apple sample thread-stack hits. Known waits are excluded from the shares. These are sample counts, not measured CPU durations. An active but unclassified stack is counted as other.

### m1/long

122 working samples, 2462 known wait samples. Raw profile: [m1-long.sample.txt.gz](m1-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 78 | 63.9% |
| other | 29 | 23.8% |
| JSON writing | 11 | 9.0% |
| cloning messages | 2 | 1.6% |
| socket writes | 1 | 0.8% |
| extension hooks | 1 | 0.8% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _xzm_free  (in libsystem_malloc.dylib) | 19 |
| _platform_memmove  (in libsystem_platform.dylib) | 12 |
| <indexmap::map::IndexMap<alloc::string::String, serde_json::value::Value>>::insert_full  (in felan-daemon) | 6 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 5 |
| lstat  (in libsystem_kernel.dylib) | 5 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 4 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 4 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&str>  (in felan-daemon) | 3 |
| felan_protocol::json_writer::visit_fields::<felan_protocol::ProtocolValidationError, felan_protocol::wire::schema::assert_json::visit::{closure#0}>  (in felan-daemon) | 3 |
| _platform_memcmp  (in libsystem_platform.dylib) | 2 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 2 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 2 |

### m1/concurrent-16

256 working samples, 17638 known wait samples. Raw profile: [m1-concurrent-16.sample.txt.gz](m1-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 129 | 50.4% |
| other | 66 | 25.8% |
| JSON writing | 43 | 16.8% |
| cloning messages | 10 | 3.9% |
| socket writes | 4 | 1.6% |
| SQLite | 2 | 0.8% |
| extension hooks | 2 | 0.8% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 37 |
| _platform_memmove  (in libsystem_platform.dylib) | 23 |
| _xzm_free  (in libsystem_malloc.dylib) | 14 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 12 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 8 |
| ryu_js::pretty::format64  (in felan-daemon) | 7 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 6 |
| mach_absolute_time  (in libsystem_kernel.dylib) | 5 |
| felan_json::write_literal::<alloc::string::String>::{closure#1}  (in felan-daemon) | 5 |
| _platform_memset  (in libsystem_platform.dylib) | 4 |
| felan_json::write_literal::<alloc::string::String>  (in felan-daemon) | 4 |
| __sendto  (in libsystem_kernel.dylib) | 4 |

### packaged/long

130 working samples, 6935 known wait samples. Raw profile: [packaged-long.sample.txt.gz](packaged-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 74 | 56.9% |
| other | 43 | 33.1% |
| JSON writing | 5 | 3.8% |
| extension hooks | 4 | 3.1% |
| cloning messages | 2 | 1.5% |
| socket writes | 2 | 1.5% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _xzm_free  (in libsystem_malloc.dylib) | 18 |
| _platform_memmove  (in libsystem_platform.dylib) | 8 |
| lstat  (in libsystem_kernel.dylib) | 7 |
| __recvfrom  (in libsystem_kernel.dylib) | 7 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 6 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&str>  (in felan-daemon) | 5 |
| _platform_memcmp  (in libsystem_platform.dylib) | 5 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 4 |
| DYLD-STUB$$free  (in felan-daemon) | 4 |
| pthread_mutex_lock  (in libsystem_pthread.dylib) | 3 |
| _platform_memset  (in libsystem_platform.dylib) | 3 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 3 |

### packaged/concurrent-16

388 working samples, 22233 known wait samples. Raw profile: [packaged-concurrent-16.sample.txt.gz](packaged-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 183 | 47.2% |
| other | 113 | 29.1% |
| extension hooks | 62 | 16.0% |
| JSON writing | 22 | 5.7% |
| socket writes | 4 | 1.0% |
| cloning messages | 2 | 0.5% |
| SQLite | 2 | 0.5% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 56 |
| _xzm_free  (in libsystem_malloc.dylib) | 33 |
| _platform_memmove  (in libsystem_platform.dylib) | 20 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 16 |
| __open  (in libsystem_kernel.dylib) | 16 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 14 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 10 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 9 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 9 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 6 |
| _free  (in libsystem_malloc.dylib) | 6 |
| mkdir  (in libsystem_kernel.dylib) | 6 |

