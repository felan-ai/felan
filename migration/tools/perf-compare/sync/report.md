# Daemon performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Load averages at start: 15.80, 8.37, 6.93. At end: 3.69, 3.69, 4.84.
These numbers are indicative. Concurrent builds, scheduling, and disk cache state can affect measurements.

Cells show median / p95 / spread [successful measured samples]. Spread is max minus min. Each daemon and host drops its first trial.
Frame counts are separate observations. Stream checks require contiguous offsets and identical complete text, not identical frame boundaries.

| Metric | Unit | TypeScript | Rust | Median change |
| --- | --- | ---: | ---: | ---: |
| packaged/hello.wall | ms | 639.751 / 713.851 / 88.306 [10] | 58.751 / 67.830 / 11.961 [10] | -90.8% |
| packaged/hello.rss | MiB | 193.21 / 194.47 / 2.08 [10] | 55.73 / 56.55 / 0.95 [10] | -71.2% |
| packaged/host.status.rtt | ms | 0.866 / 1.005 / 0.195 [10] | 0.674 / 0.694 / 0.055 [10] | -22.2% |
| packaged/sessions.list.rtt | ms | 0.231 / 0.257 / 0.034 [10] | 0.264 / 0.276 / 0.023 [10] | 14.0% |
| packaged/sessions.create.wall | ms | 93.213 / 99.853 / 8.684 [10] | 42.319 / 49.773 / 10.805 [10] | -54.6% |
| packaged/sessions.create.rss | MiB | 198.18 / 199.47 / 2.05 [10] | 72.13 / 74.97 / 2.92 [10] | -63.6% |
| packaged/attach.empty.wall | ms | 5.248 / 5.813 / 0.777 [10] | 1.080 / 1.190 / 0.192 [10] | -79.4% |
| packaged/attach.empty.snapshot | B | 31964 / 31964 / 0 [10] | 31964 / 31964 / 0 [10] | 0.0% |
| packaged/e2e.prompt.ack | ms | 4.930 / 5.252 / 0.563 [10] | 1.776 / 1.986 / 0.338 [10] | -64.0% |
| packaged/e2e.prompt.first | ms | 14.749 / 15.980 / 1.998 [10] | 10.823 / 11.533 / 1.513 [10] | -26.6% |
| packaged/e2e.prompt.provider-to-wire | ms | 0.219 / 0.237 / 0.034 [10] | 0.113 / 0.117 / 0.013 [10] | -48.3% |
| packaged/set_thinking.rtt | ms | 2.920 / 3.501 / 0.702 [10] | 1.305 / 1.530 / 0.560 [10] | -55.3% |
| packaged/attach.after-three-turns.wall | ms | 4.623 / 6.965 / 2.775 [10] | 1.255 / 1.364 / 0.384 [10] | -72.9% |
| packaged/attach.after-three-turns.snapshot | B | 36133 / 36133 / 0 [10] | 36133 / 36133 / 0 [10] | 0.0% |
| packaged/stream.long.wall | ms | 418.860 / 428.453 / 14.985 [10] | 473.098 / 556.832 / 165.088 [10] | 12.9% |
| packaged/stream.long.cpu | s | 0.530 / 0.580 / 0.060 [10] | 0.190 / 0.220 / 0.030 [10] | -64.2% |
| packaged/stream.long.frames | frames | 50.5 / 72 / 56 [10] | 1822.5 / 1854 / 63 [10] | 3508.9% |
| packaged/stream.long.rss | MiB | 237.29 / 238.17 / 1.38 [10] | 81.19 / 84.03 / 3.28 [10] | -65.8% |
| packaged/stream.fanout.wall | ms | 457.498 / 470.084 / 20.408 [10] | 508.943 / 524.196 / 77.615 [10] | 11.2% |
| packaged/stream.fanout.cpu | s | 0.530 / 0.600 / 0.080 [10] | 0.215 / 0.230 / 0.020 [10] | -59.4% |
| packaged/stream.fanout.frames | frames | 32 / 44 / 20 [10] | 7364 / 7396 / 136 [10] | 22912.5% |
| packaged/stream.burst.wall | ms | 434.606 / 453.733 / 21.017 [10] | 191.940 / 195.277 / 9.614 [10] | -55.8% |
| packaged/stream.burst.cpu | s | 0.490 / 0.560 / 0.070 [10] | 0.180 / 0.190 / 0.020 [10] | -63.3% |
| packaged/stream.burst.frames | frames | 2.5 / 3 / 1 [10] | 1697 / 1698 / 1 [10] | 67780.0% |
| packaged/stream.concurrent-1.wall | ms | 53.702 / 57.075 / 5.764 [10] | 44.744 / 47.432 / 8.787 [10] | -16.7% |
| packaged/stream.concurrent-1.cpu | s | 0.060 / 0.080 / 0.030 [10] | 0.020 / 0.030 / 0.010 [10] | -66.7% |
| packaged/stream.concurrent-1.frames | frames | 12.5 / 17 / 9 [10] | 144 / 145 / 3 [10] | 1052.0% |
| packaged/stream.concurrent-4.wall | ms | 288.055 / 379.338 / 99.230 [10] | 166.827 / 171.767 / 11.208 [10] | -42.1% |
| packaged/stream.concurrent-4.cpu | s | 0.330 / 0.450 / 0.130 [10] | 0.160 / 0.160 / 0.010 [10] | -51.5% |
| packaged/stream.concurrent-4.frames | frames | 7 / 7 / 1 [10] | 2177 / 2179 / 9 [10] | 31000.0% |
| packaged/stream.concurrent-16.wall | ms | 2752.261 / 3107.479 / 580.566 [10] | 1695.896 / 1715.575 / 225.139 [10] | -38.4% |
| packaged/stream.concurrent-16.cpu | s | 2.895 / 3.220 / 0.450 [10] | 0.950 / 0.960 / 0.030 [10] | -67.2% |
| packaged/stream.concurrent-16.frames | frames | 18 / 18 / 1 [10] | 16957 / 17155 / 232 [10] | 94105.6% |
| packaged/tools.many.wall | ms | 82.807 / 116.932 / 37.637 [10] | 31.751 / 32.615 / 1.734 [10] | -61.7% |
| packaged/tools.many.cpu | s | 0.095 / 0.160 / 0.070 [10] | 0.040 / 0.050 / 0.010 [10] | -57.9% |
| packaged/attach.short.wall | ms | 93.099 / 102.231 / 17.446 [10] | 41.866 / 47.507 / 10.502 [10] | -55.0% |
| packaged/attach.short.snapshot | B | 41161 / 41175 / 28 [10] | 41147 / 41147 / 0 [10] | -0.0% |
| packaged/attach.long.wall | ms | 108.226 / 206.885 / 111.821 [10] | 61.663 / 69.396 / 12.635 [10] | -43.0% |
| packaged/attach.long.snapshot | B | 224478 / 224506 / 236 [10] | 224478 / 224478 / 0 [10] | 0.0% |
| packaged/fork.large.wall | ms | 96.031 / 146.907 / 56.346 [10] | 57.154 / 73.498 / 18.487 [10] | -40.5% |
| packaged/resume.large.reload | ms | 72.035 / 76.920 / 6.681 [10] | 53.466 / 69.861 / 18.929 [10] | -25.8% |
| packaged/resume.large.attach | ms | 23.930 / 66.832 / 44.049 [10] | 6.009 / 6.671 / 0.968 [10] | -74.9% |
| packaged/compact.wall | ms | 54.377 / 61.387 / 8.647 [10] | 6.796 / 7.308 / 0.991 [10] | -87.5% |
| packaged/compact.cpu | s | 0.070 / 0.080 / 0.020 [10] | 0.020 / 0.020 / 0.010 [10] | -71.4% |
| packaged/daemon.peak-rss.peak | MiB | 390.08 / 398.52 / 87.11 [10] | 215.15 / 220.31 / 7.09 [10] | -44.8% |
| m1/hello.wall | ms | 556.394 / 571.608 / 28.964 [10] | 57.936 / 61.856 / 7.940 [10] | -89.6% |
| m1/hello.rss | MiB | 180.66 / 183.16 / 3.25 [10] | 55.65 / 55.69 / 0.20 [10] | -69.2% |
| m1/host.status.rtt | ms | 0.717 / 0.834 / 0.147 [10] | 0.659 / 0.718 / 0.069 [10] | -8.1% |
| m1/sessions.list.rtt | ms | 0.267 / 0.328 / 0.080 [10] | 0.268 / 0.278 / 0.023 [10] | 0.5% |
| m1/sessions.create.wall | ms | 45.538 / 52.011 / 8.508 [10] | 22.124 / 27.082 / 6.403 [10] | -51.4% |
| m1/sessions.create.rss | MiB | 182.72 / 184.98 / 3.08 [10] | 64.28 / 64.47 / 0.25 [10] | -64.8% |
| m1/attach.empty.wall | ms | 3.908 / 4.399 / 0.601 [10] | 0.866 / 0.940 / 0.143 [10] | -77.8% |
| m1/attach.empty.snapshot | B | 18860 / 18860 / 0 [10] | 18860 / 18860 / 0 [10] | 0.0% |
| m1/e2e.prompt.ack | ms | 4.663 / 5.325 / 0.908 [10] | 1.765 / 2.058 / 0.647 [10] | -62.1% |
| m1/e2e.prompt.first | ms | 14.519 / 15.067 / 1.469 [10] | 10.090 / 10.798 / 1.531 [10] | -30.5% |
| m1/e2e.prompt.provider-to-wire | ms | 0.213 / 0.264 / 0.055 [10] | 0.110 / 0.129 / 0.023 [10] | -48.3% |
| m1/set_thinking.rtt | ms | 2.657 / 3.068 / 0.701 [10] | 1.270 / 1.373 / 0.292 [10] | -52.2% |
| m1/attach.after-three-turns.wall | ms | 3.281 / 4.031 / 1.159 [10] | 0.910 / 1.022 / 0.235 [10] | -72.3% |
| m1/attach.after-three-turns.snapshot | B | 22801 / 22801 / 0 [10] | 22801 / 22801 / 0 [10] | 0.0% |
| m1/stream.long.wall | ms | 374.849 / 383.144 / 14.955 [10] | 419.518 / 495.292 / 102.675 [10] | 11.9% |
| m1/stream.long.cpu | s | 0.485 / 0.500 / 0.030 [10] | 0.180 / 0.190 / 0.020 [10] | -62.9% |
| m1/stream.long.frames | frames | 187.5 / 214 / 47 [10] | 1803 / 1830 / 36 [10] | 861.6% |
| m1/stream.long.rss | MiB | 218.23 / 219.03 / 2.14 [10] | 70.23 / 70.52 / 0.41 [10] | -67.8% |
| m1/stream.fanout.wall | ms | 396.652 / 402.318 / 9.545 [10] | 468.448 / 532.774 / 135.299 [10] | 18.1% |
| m1/stream.fanout.cpu | s | 0.470 / 0.480 / 0.020 [10] | 0.195 / 0.210 / 0.030 [10] | -58.5% |
| m1/stream.fanout.frames | frames | 372 / 484 / 192 [10] | 7292 / 7412 / 224 [10] | 1860.2% |
| m1/stream.burst.wall | ms | 350.510 / 362.302 / 15.670 [10] | 175.268 / 180.544 / 8.305 [10] | -50.0% |
| m1/stream.burst.cpu | s | 0.370 / 0.390 / 0.020 [10] | 0.155 / 0.160 / 0.010 [10] | -58.1% |
| m1/stream.burst.frames | frames | 3 / 3 / 0 [10] | 1696 / 1696 / 0 [10] | 56433.3% |
| m1/stream.concurrent-1.wall | ms | 37.247 / 38.379 / 1.744 [10] | 41.053 / 43.950 / 6.908 [10] | 10.2% |
| m1/stream.concurrent-1.cpu | s | 0.040 / 0.040 / 0.000 [10] | 0.020 / 0.020 / 0.000 [10] | -50.0% |
| m1/stream.concurrent-1.frames | frames | 21.5 / 23 / 11 [10] | 144 / 145 / 2 [10] | 569.8% |
| m1/stream.concurrent-4.wall | ms | 142.350 / 143.659 / 4.442 [10] | 71.689 / 73.885 / 3.756 [10] | -49.6% |
| m1/stream.concurrent-4.cpu | s | 0.160 / 0.160 / 0.010 [10] | 0.070 / 0.080 / 0.010 [10] | -56.2% |
| m1/stream.concurrent-4.frames | frames | 8 / 9 / 2 [10] | 2169 / 2169 / 0 [10] | 27012.5% |
| m1/stream.concurrent-16.wall | ms | 556.358 / 567.585 / 19.159 [10] | 327.592 / 335.549 / 11.534 [10] | -41.1% |
| m1/stream.concurrent-16.cpu | s | 0.600 / 0.610 / 0.020 [10] | 0.310 / 0.320 / 0.020 [10] | -48.3% |
| m1/stream.concurrent-16.frames | frames | 22 / 23 / 3 [10] | 17087 / 17095 / 15 [10] | 77568.2% |
| m1/tools.many.wall | ms | 40.609 / 47.079 / 7.449 [10] | 21.823 / 26.632 / 5.715 [10] | -46.3% |
| m1/tools.many.cpu | s | 0.050 / 0.050 / 0.010 [10] | 0.030 / 0.040 / 0.020 [10] | -40.0% |
| m1/attach.short.wall | ms | 20.470 / 21.285 / 1.842 [10] | 16.835 / 19.626 / 5.903 [10] | -17.8% |
| m1/attach.short.snapshot | B | 27833 / 27833 / 0 [10] | 27833 / 27833 / 0 [10] | 0.0% |
| m1/attach.long.wall | ms | 53.437 / 55.062 / 3.044 [10] | 34.397 / 38.787 / 8.602 [10] | -35.6% |
| m1/attach.long.snapshot | B | 211164 / 211164 / 0 [10] | 211164 / 211164 / 0 [10] | 0.0% |
| m1/fork.large.wall | ms | 37.482 / 39.089 / 3.052 [10] | 28.833 / 32.629 / 5.904 [10] | -23.1% |
| m1/resume.large.reload | ms | 34.621 / 38.273 / 4.068 [10] | 32.037 / 36.330 / 9.805 [10] | -7.5% |
| m1/resume.large.attach | ms | 21.230 / 22.091 / 1.376 [10] | 5.731 / 6.113 / 0.837 [10] | -73.0% |
| m1/compact.wall | ms | 6.231 / 6.923 / 1.389 [10] | 3.321 / 3.631 / 0.558 [10] | -46.7% |
| m1/compact.cpu | s | 0.010 / 0.010 / 0.010 [10] | 0.000 / 0.010 / 0.010 [10] | -100.0% |
| m1/daemon.peak-rss.peak | MiB | 323.75 / 325.36 / 2.50 [10] | 180.63 / 181.81 / 2.20 [10] | -44.2% |
| packaged/idle.cpu | s | 0.270 / 0.340 / 0.090 [10] | 0.070 / 0.090 / 0.020 [10] | -74.1% |
| packaged/idle.cpu-percent | % core | 0.900 / 1.133 / 0.300 [10] | 0.233 / 0.300 / 0.067 [10] | -74.1% |
| packaged/idle.rss | MiB | 165.48 / 167.58 / 31.22 [10] | 72.04 / 72.23 / 28.39 [10] | -56.5% |
| packaged/idle.window | s | 30.010 / 30.016 / 0.008 [10] | 30.010 / 30.015 / 0.007 [10] | -0.0% |
| m1/idle.cpu | s | 0.260 / 0.330 / 0.080 [10] | 0.075 / 0.090 / 0.020 [10] | -71.2% |
| m1/idle.cpu-percent | % core | 0.866 / 1.100 / 0.267 [10] | 0.250 / 0.300 / 0.067 [10] | -71.2% |
| m1/idle.rss | MiB | 146.34 / 146.98 / 17.08 [10] | 63.93 / 64.09 / 25.34 [10] | -56.3% |
| m1/idle.window | s | 30.009 / 30.017 / 0.009 [10] | 30.010 / 30.016 / 0.008 [10] | 0.0% |

## Install size

Node: 107.77 MiB. TypeScript packages: 176.10 MiB across 211 package directories. TypeScript total: 283.87 MiB. Rust binary: 78.41 MiB.

## Outcomes

Recorded 46 TypeScript cases. 460 Rust observations matched. 0 cases failed. 0 successful observations had no matching TypeScript result.

No unsuccessful or unmatched cases.

## Rust profiles

Apple sample thread-stack hits. Known waits are excluded from the shares. These are sample counts, not measured CPU durations. An active but unclassified stack is counted as other.

### m1/long

126 working samples, 2598 known wait samples. Raw profile: [m1-long.sample.txt.gz](m1-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 90 | 71.4% |
| other | 22 | 17.5% |
| JSON writing | 6 | 4.8% |
| socket writes | 4 | 3.2% |
| cloning messages | 2 | 1.6% |
| extension hooks | 2 | 1.6% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _xzm_free  (in libsystem_malloc.dylib) | 13 |
| _platform_memmove  (in libsystem_platform.dylib) | 12 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 9 |
| lstat  (in libsystem_kernel.dylib) | 6 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 5 |
| DYLD-STUB$$free  (in felan-daemon) | 4 |
| pthread_mutex_lock  (in libsystem_pthread.dylib) | 4 |
| __sendto  (in libsystem_kernel.dylib) | 4 |
| ryu_js::pretty::format64  (in felan-daemon) | 4 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 3 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 3 |
| <hashbrown::raw::RawTable<usize>>::reserve_rehash::<indexmap::inner::get_hash<alloc::string::String, serde_json::value::Value>::{closure#0}>  (in felan-daemon) | 3 |

### m1/concurrent-16

261 working samples, 16203 known wait samples. Raw profile: [m1-concurrent-16.sample.txt.gz](m1-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 110 | 42.1% |
| other | 91 | 34.9% |
| JSON writing | 50 | 19.2% |
| socket writes | 4 | 1.5% |
| extension hooks | 3 | 1.1% |
| SQLite | 2 | 0.8% |
| cloning messages | 1 | 0.4% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 30 |
| _xzm_free  (in libsystem_malloc.dylib) | 20 |
| _platform_memmove  (in libsystem_platform.dylib) | 19 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 9 |
| felan_protocol::json_writer::visit_fields::<felan_protocol::ProtocolValidationError, felan_protocol::wire::schema::assert_json::visit::{closure#0}>  (in felan-daemon) | 8 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&str>  (in felan-daemon) | 8 |
| felan_json::write_literal::<alloc::string::String>::{closure#1}  (in felan-daemon) | 7 |
| felan_json::write_literal::<alloc::string::String>  (in felan-daemon) | 6 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 6 |
| _free  (in libsystem_malloc.dylib) | 5 |
| ryu_js::pretty::format64  (in felan-daemon) | 5 |
| xzm_malloc_zone_size  (in libsystem_malloc.dylib) | 4 |

### packaged/long

126 working samples, 5362 known wait samples. Raw profile: [packaged-long.sample.txt.gz](packaged-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 71 | 56.3% |
| other | 35 | 27.8% |
| extension hooks | 9 | 7.1% |
| JSON writing | 6 | 4.8% |
| cloning messages | 4 | 3.2% |
| socket writes | 1 | 0.8% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _platform_memmove  (in libsystem_platform.dylib) | 14 |
| _xzm_free  (in libsystem_malloc.dylib) | 9 |
| lstat  (in libsystem_kernel.dylib) | 7 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 6 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 6 |
| __recvfrom  (in libsystem_kernel.dylib) | 6 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 5 |
| pthread_mutex_unlock  (in libsystem_pthread.dylib) | 4 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 3 |
| <serde_json::map::Entry>::or_insert  (in felan-daemon) | 2 |
| <str as serde_json::value::index::Index>::index_or_insert  (in felan-daemon) | 2 |
| <indexmap::map::IndexMap<alloc::string::String, serde_json::value::Value>>::get_index_of::<str>  (in felan-daemon) | 2 |

### packaged/concurrent-16

372 working samples, 13791 known wait samples. Raw profile: [packaged-concurrent-16.sample.txt.gz](packaged-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 181 | 48.7% |
| other | 97 | 26.1% |
| extension hooks | 65 | 17.5% |
| JSON writing | 17 | 4.6% |
| socket writes | 5 | 1.3% |
| cloning messages | 4 | 1.1% |
| SQLite | 3 | 0.8% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 53 |
| _platform_memmove  (in libsystem_platform.dylib) | 23 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 21 |
| _xzm_free  (in libsystem_malloc.dylib) | 20 |
| _platform_memset  (in libsystem_platform.dylib) | 9 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 9 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 8 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 8 |
| felan_json::write_literal::<alloc::string::String>  (in felan-daemon) | 8 |
| __getattrlist  (in libsystem_kernel.dylib) | 6 |
| __rename  (in libsystem_kernel.dylib) | 6 |
| __open  (in libsystem_kernel.dylib) | 6 |

