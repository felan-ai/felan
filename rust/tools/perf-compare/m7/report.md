# Daemon performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Load averages at start: 2.50, 3.81, 3.82. At end: 3.75, 3.58, 3.57.
These numbers are indicative. Concurrent builds, scheduling, and disk cache state can affect measurements.

Cells show median / p95 / spread [successful measured samples]. Spread is max minus min. Each daemon and host drops its first trial.
Frame counts are separate observations. Stream checks require contiguous offsets and identical complete text, not identical frame boundaries.

| Metric | Unit | TypeScript | Rust | Median change |
| --- | --- | ---: | ---: | ---: |
| packaged/hello.wall | ms | 617.041 / 680.721 / 71.854 [10] | 55.938 / 57.723 / 2.918 [10] | -90.9% |
| packaged/hello.rss | MiB | 192.72 / 193.75 / 2.16 [10] | 46.38 / 46.47 / 0.17 [10] | -75.9% |
| packaged/host.status.rtt | ms | 0.814 / 0.910 / 0.137 [10] | 0.674 / 0.706 / 0.066 [10] | -17.1% |
| packaged/sessions.list.rtt | ms | 0.247 / 0.263 / 0.039 [10] | 0.264 / 0.291 / 0.039 [10] | 6.7% |
| packaged/sessions.create.wall | ms | 237.548 / 376.359 / 151.629 [10] | 184.954 / 329.805 / 153.834 [10] | -22.1% |
| packaged/sessions.create.rss | MiB | 197.77 / 198.64 / 2.14 [10] | 62.97 / 63.09 / 0.25 [10] | -68.2% |
| packaged/attach.empty.wall | ms | 5.331 / 6.282 / 1.286 [10] | 1.498 / 1.971 / 0.702 [10] | -71.9% |
| packaged/attach.empty.snapshot | B | 31928 / 31928 / 0 [10] | 31928 / 31928 / 0 [10] | 0.0% |
| packaged/e2e.prompt.ack | ms | 5.096 / 5.635 / 0.899 [10] | 2.616 / 2.865 / 0.988 [10] | -48.7% |
| packaged/e2e.prompt.first | ms | 15.868 / 17.336 / 2.499 [10] | 13.325 / 14.568 / 2.974 [10] | -16.0% |
| packaged/e2e.prompt.provider-to-wire | ms | 0.242 / 0.263 / 0.040 [10] | 0.139 / 0.155 / 0.028 [10] | -42.4% |
| packaged/set_thinking.rtt | ms | 3.304 / 3.613 / 1.124 [10] | 2.006 / 2.304 / 1.262 [10] | -39.3% |
| packaged/attach.after-three-turns.wall | ms | 5.168 / 5.495 / 1.404 [10] | 1.680 / 2.095 / 1.143 [10] | -67.5% |
| packaged/attach.after-three-turns.snapshot | B | 36097 / 36097 / 0 [10] | 36097 / 36097 / 0 [10] | 0.0% |
| packaged/stream.long.wall | ms | 413.098 / 419.663 / 11.583 [10] | 501.509 / 525.177 / 57.441 [10] | 21.4% |
| packaged/stream.long.cpu | s | 0.520 / 0.540 / 0.020 [10] | 0.225 / 0.240 / 0.040 [10] | -56.7% |
| packaged/stream.long.frames | frames | 80.5 / 99 / 57 [10] | 1851 / 1862 / 26 [10] | 2199.4% |
| packaged/stream.long.rss | MiB | 236.79 / 237.31 / 1.41 [10] | 72.91 / 73.33 / 0.56 [10] | -69.2% |
| packaged/stream.fanout.wall | ms | 451.461 / 458.242 / 12.144 [10] | 497.166 / 518.694 / 43.771 [10] | 10.1% |
| packaged/stream.fanout.cpu | s | 0.520 / 0.530 / 0.010 [10] | 0.230 / 0.240 / 0.030 [10] | -55.8% |
| packaged/stream.fanout.frames | frames | 36 / 48 / 20 [10] | 7388 / 7432 / 84 [10] | 20422.2% |
| packaged/stream.burst.wall | ms | 437.141 / 451.934 / 24.171 [10] | 191.608 / 199.851 / 11.910 [10] | -56.2% |
| packaged/stream.burst.cpu | s | 0.490 / 0.550 / 0.070 [10] | 0.180 / 0.190 / 0.010 [10] | -63.3% |
| packaged/stream.burst.frames | frames | 2 / 3 / 1 [10] | 1698 / 1698 / 1 [10] | 84800.0% |
| packaged/stream.concurrent-1.wall | ms | 52.263 / 56.308 / 5.254 [10] | 43.010 / 46.885 / 8.556 [10] | -17.7% |
| packaged/stream.concurrent-1.cpu | s | 0.060 / 0.080 / 0.030 [10] | 0.030 / 0.030 / 0.010 [10] | -50.0% |
| packaged/stream.concurrent-1.frames | frames | 16 / 18 / 7 [10] | 144 / 146 / 3 [10] | 800.0% |
| packaged/stream.concurrent-4.wall | ms | 280.285 / 290.728 / 36.988 [10] | 164.200 / 168.342 / 5.420 [10] | -41.4% |
| packaged/stream.concurrent-4.cpu | s | 0.320 / 0.330 / 0.040 [10] | 0.155 / 0.160 / 0.010 [10] | -51.6% |
| packaged/stream.concurrent-4.frames | frames | 7 / 8 / 2 [10] | 2177 / 2180 / 9 [10] | 31000.0% |
| packaged/stream.concurrent-16.wall | ms | 2896.699 / 3067.100 / 566.877 [10] | 1536.121 / 1700.575 / 227.244 [10] | -47.0% |
| packaged/stream.concurrent-16.cpu | s | 2.870 / 3.020 / 0.290 [10] | 0.995 / 1.000 / 0.040 [10] | -65.3% |
| packaged/stream.concurrent-16.frames | frames | 18 / 18 / 0 [10] | 16986 / 17166 / 217 [10] | 94266.7% |
| packaged/tools.many.wall | ms | 79.078 / 89.540 / 12.436 [10] | 31.512 / 33.993 / 3.871 [10] | -60.2% |
| packaged/tools.many.cpu | s | 0.090 / 0.100 / 0.020 [10] | 0.040 / 0.050 / 0.010 [10] | -55.6% |
| packaged/attach.short.wall | ms | 86.177 / 138.509 / 54.863 [10] | 36.765 / 39.894 / 3.962 [10] | -57.3% |
| packaged/attach.short.snapshot | B | 41111 / 41139 / 28 [10] | 41111 / 41111 / 0 [10] | 0.0% |
| packaged/attach.long.wall | ms | 95.908 / 187.980 / 94.834 [10] | 57.383 / 60.609 / 4.690 [10] | -40.2% |
| packaged/attach.long.snapshot | B | 224452 / 224480 / 236 [10] | 224452 / 224452 / 0 [10] | 0.0% |
| packaged/fork.large.wall | ms | 89.953 / 153.885 / 64.919 [10] | 54.721 / 60.991 / 8.313 [10] | -39.2% |
| packaged/resume.large.reload | ms | 70.325 / 77.074 / 7.738 [10] | 49.149 / 52.572 / 4.295 [10] | -30.1% |
| packaged/resume.large.attach | ms | 23.908 / 25.188 / 2.705 [10] | 5.785 / 6.237 / 0.696 [10] | -75.8% |
| packaged/compact.wall | ms | 53.879 / 66.023 / 14.335 [10] | 6.715 / 7.514 / 1.578 [10] | -87.5% |
| packaged/compact.cpu | s | 0.070 / 0.080 / 0.020 [10] | 0.020 / 0.020 / 0.010 [10] | -71.4% |
| packaged/daemon.peak-rss.peak | MiB | 391.55 / 394.67 / 16.08 [10] | 214.19 / 215.63 / 3.14 [10] | -45.3% |
| m1/hello.wall | ms | 539.422 / 576.069 / 44.667 [10] | 55.334 / 66.859 / 12.733 [10] | -89.7% |
| m1/hello.rss | MiB | 181.90 / 182.27 / 1.86 [10] | 46.32 / 52.83 / 6.64 [10] | -74.5% |
| m1/host.status.rtt | ms | 0.723 / 0.763 / 0.078 [10] | 0.657 / 0.753 / 0.124 [10] | -9.1% |
| m1/sessions.list.rtt | ms | 0.265 / 0.289 / 0.047 [10] | 0.263 / 0.278 / 0.024 [10] | -0.8% |
| m1/sessions.create.wall | ms | 39.800 / 43.356 / 4.510 [10] | 16.523 / 17.409 / 1.929 [10] | -58.5% |
| m1/sessions.create.rss | MiB | 183.85 / 184.34 / 2.03 [10] | 56.81 / 62.22 / 5.52 [10] | -69.1% |
| m1/attach.empty.wall | ms | 3.919 / 4.209 / 0.475 [10] | 0.818 / 0.897 / 0.129 [10] | -79.1% |
| m1/attach.empty.snapshot | B | 18824 / 18824 / 0 [10] | 18824 / 18824 / 0 [10] | 0.0% |
| m1/e2e.prompt.ack | ms | 5.347 / 5.671 / 1.381 [10] | 2.113 / 3.197 / 1.777 [10] | -60.5% |
| m1/e2e.prompt.first | ms | 15.748 / 19.646 / 6.240 [10] | 10.993 / 12.103 / 3.358 [10] | -30.2% |
| m1/e2e.prompt.provider-to-wire | ms | 0.249 / 0.278 / 0.066 [10] | 0.137 / 0.178 / 0.061 [10] | -45.0% |
| m1/set_thinking.rtt | ms | 3.858 / 5.053 / 2.693 [10] | 2.260 / 2.734 / 1.201 [10] | -41.4% |
| m1/attach.after-three-turns.wall | ms | 4.323 / 9.942 / 6.869 [10] | 1.570 / 1.785 / 0.745 [10] | -63.7% |
| m1/attach.after-three-turns.snapshot | B | 22765 / 22765 / 0 [10] | 22765 / 22765 / 0 [10] | 0.0% |
| m1/stream.long.wall | ms | 368.605 / 387.404 / 21.135 [10] | 506.233 / 553.286 / 95.758 [10] | 37.3% |
| m1/stream.long.cpu | s | 0.480 / 0.500 / 0.030 [10] | 0.230 / 0.240 / 0.060 [10] | -52.1% |
| m1/stream.long.frames | frames | 208 / 225 / 32 [10] | 1867 / 1873 / 57 [10] | 797.6% |
| m1/stream.long.rss | MiB | 217.52 / 218.00 / 1.19 [10] | 62.96 / 68.00 / 5.36 [10] | -71.1% |
| m1/stream.fanout.wall | ms | 392.946 / 397.859 / 6.929 [10] | 476.942 / 508.258 / 56.134 [10] | 21.4% |
| m1/stream.fanout.cpu | s | 0.460 / 0.470 / 0.010 [10] | 0.225 / 0.250 / 0.050 [10] | -51.1% |
| m1/stream.fanout.frames | frames | 432 / 480 / 96 [10] | 7418 / 7452 / 164 [10] | 1617.1% |
| m1/stream.burst.wall | ms | 349.178 / 357.683 / 11.760 [10] | 175.341 / 180.400 / 8.618 [10] | -49.8% |
| m1/stream.burst.cpu | s | 0.370 / 0.380 / 0.020 [10] | 0.155 / 0.170 / 0.020 [10] | -58.1% |
| m1/stream.burst.frames | frames | 3 / 3 / 0 [10] | 1696 / 1696 / 0 [10] | 56433.3% |
| m1/stream.concurrent-1.wall | ms | 36.705 / 39.121 / 3.836 [10] | 40.849 / 42.877 / 4.290 [10] | 11.3% |
| m1/stream.concurrent-1.cpu | s | 0.040 / 0.040 / 0.010 [10] | 0.020 / 0.020 / 0.000 [10] | -50.0% |
| m1/stream.concurrent-1.frames | frames | 22 / 24 / 3 [10] | 144 / 145 / 2 [10] | 554.5% |
| m1/stream.concurrent-4.wall | ms | 139.367 / 154.424 / 16.499 [10] | 70.229 / 72.041 / 2.894 [10] | -49.6% |
| m1/stream.concurrent-4.cpu | s | 0.160 / 0.170 / 0.020 [10] | 0.070 / 0.070 / 0.000 [10] | -56.2% |
| m1/stream.concurrent-4.frames | frames | 8 / 8 / 0 [10] | 2169 / 2170 / 1 [10] | 27012.5% |
| m1/stream.concurrent-16.wall | ms | 551.551 / 568.287 / 23.011 [10] | 321.072 / 333.251 / 19.707 [10] | -41.8% |
| m1/stream.concurrent-16.cpu | s | 0.605 / 0.690 / 0.110 [10] | 0.305 / 0.320 / 0.020 [10] | -49.6% |
| m1/stream.concurrent-16.frames | frames | 21.5 / 22 / 2 [10] | 17088.5 / 17098 / 11 [10] | 79381.4% |
| m1/tools.many.wall | ms | 39.152 / 42.720 / 4.720 [10] | 21.398 / 23.153 / 2.689 [10] | -45.3% |
| m1/tools.many.cpu | s | 0.050 / 0.090 / 0.050 [10] | 0.030 / 0.030 / 0.010 [10] | -40.0% |
| m1/attach.short.wall | ms | 19.889 / 21.416 / 2.278 [10] | 13.572 / 14.538 / 1.620 [10] | -31.8% |
| m1/attach.short.snapshot | B | 27797 / 27797 / 0 [10] | 27797 / 27797 / 0 [10] | 0.0% |
| m1/attach.long.wall | ms | 52.300 / 53.218 / 3.948 [10] | 31.468 / 33.680 / 3.088 [10] | -39.8% |
| m1/attach.long.snapshot | B | 211136 / 211136 / 0 [10] | 211136 / 211136 / 0 [10] | 0.0% |
| m1/fork.large.wall | ms | 36.141 / 38.227 / 2.738 [10] | 27.611 / 29.194 / 2.435 [10] | -23.6% |
| m1/resume.large.reload | ms | 33.354 / 34.146 / 1.110 [10] | 27.922 / 38.411 / 11.275 [10] | -16.3% |
| m1/resume.large.attach | ms | 20.761 / 21.390 / 1.026 [10] | 5.388 / 5.816 / 0.634 [10] | -74.0% |
| m1/compact.wall | ms | 5.942 / 6.236 / 0.790 [10] | 3.449 / 4.121 / 0.974 [10] | -42.0% |
| m1/compact.cpu | s | 0.010 / 0.010 / 0.010 [10] | 0.000 / 0.010 / 0.010 [10] | -100.0% |
| m1/daemon.peak-rss.peak | MiB | 322.43 / 323.88 / 46.83 [10] | 182.21 / 182.77 / 0.91 [10] | -43.5% |
| packaged/idle.cpu | s | 0.455 / 0.510 / 0.100 [10] | 0.120 / 0.120 / 0.010 [10] | -73.6% |
| packaged/idle.cpu-percent | % core | 1.516 / 1.699 / 0.333 [10] | 0.400 / 0.400 / 0.033 [10] | -73.6% |
| packaged/idle.rss | MiB | 166.75 / 167.92 / 3.16 [10] | 62.99 / 68.28 / 5.55 [10] | -62.2% |
| packaged/idle.window | s | 30.017 / 30.021 / 0.010 [10] | 30.018 / 30.021 / 0.009 [10] | 0.0% |
| m1/idle.cpu | s | 0.450 / 0.480 / 0.070 [10] | 0.110 / 0.120 / 0.010 [10] | -75.6% |
| m1/idle.cpu-percent | % core | 1.499 / 1.599 / 0.234 [10] | 0.366 / 0.400 / 0.033 [10] | -75.6% |
| m1/idle.rss | MiB | 146.20 / 147.00 / 1.00 [10] | 56.48 / 57.08 / 0.75 [10] | -61.4% |
| m1/idle.window | s | 30.019 / 30.028 / 0.019 [10] | 30.018 / 30.027 / 0.017 [10] | -0.0% |

## Install size

Node: 107.77 MiB. TypeScript packages: 175.46 MiB across 209 package directories. TypeScript total: 283.23 MiB. Rust binary: 70.24 MiB.

## Outcomes

Recorded 46 TypeScript cases. 460 Rust observations matched. 0 cases failed. 0 successful observations had no matching TypeScript result.

No unsuccessful or unmatched cases.

## Rust profiles

Apple sample thread-stack hits. Known waits are excluded from the shares. These are sample counts, not measured CPU durations. An active but unclassified stack is counted as other.

### m1/long

117 working samples, 3023 known wait samples. Raw profile: [m1-long.sample.txt.gz](m1-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 75 | 64.1% |
| other | 31 | 26.5% |
| JSON writing | 6 | 5.1% |
| cloning messages | 3 | 2.6% |
| socket writes | 1 | 0.9% |
| extension hooks | 1 | 0.9% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _xzm_free  (in libsystem_malloc.dylib) | 11 |
| _platform_memmove  (in libsystem_platform.dylib) | 8 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 8 |
| lstat  (in libsystem_kernel.dylib) | 7 |
| __recvfrom  (in libsystem_kernel.dylib) | 7 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 6 |
| <indexmap::map::IndexMap<alloc::string::String, serde_json::value::Value>>::get_index_of::<str>  (in felan-daemon) | 4 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&str>  (in felan-daemon) | 4 |
| _free  (in libsystem_malloc.dylib) | 4 |
| _platform_memset  (in libsystem_platform.dylib) | 4 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 3 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 3 |

### m1/concurrent-16

244 working samples, 16115 known wait samples. Raw profile: [m1-concurrent-16.sample.txt.gz](m1-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 126 | 51.6% |
| other | 61 | 25.0% |
| JSON writing | 42 | 17.2% |
| cloning messages | 7 | 2.9% |
| socket writes | 4 | 1.6% |
| extension hooks | 3 | 1.2% |
| SQLite | 1 | 0.4% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 33 |
| _platform_memmove  (in libsystem_platform.dylib) | 20 |
| _xzm_free  (in libsystem_malloc.dylib) | 17 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 11 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 9 |
| felan_json::write_literal::<alloc::string::String>::{closure#1}  (in felan-daemon) | 8 |
| ryu_js::pretty::format64  (in felan-daemon) | 8 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 6 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 5 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 4 |
| _platform_memset  (in libsystem_platform.dylib) | 4 |
| __sendto  (in libsystem_kernel.dylib) | 4 |

### packaged/long

155 working samples, 4507 known wait samples. Raw profile: [packaged-long.sample.txt.gz](packaged-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 83 | 53.5% |
| other | 41 | 26.5% |
| JSON writing | 13 | 8.4% |
| extension hooks | 10 | 6.5% |
| cloning messages | 6 | 3.9% |
| socket writes | 2 | 1.3% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 10 |
| _xzm_free  (in libsystem_malloc.dylib) | 8 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 7 |
| _free  (in libsystem_malloc.dylib) | 7 |
| _platform_memmove  (in libsystem_platform.dylib) | 7 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 5 |
| pthread_mutex_unlock  (in libsystem_pthread.dylib) | 5 |
| __recvfrom  (in libsystem_kernel.dylib) | 5 |
| pthread_mutex_lock  (in libsystem_pthread.dylib) | 4 |
| lstat  (in libsystem_kernel.dylib) | 4 |
| felan_protocol::json_writer::visit_fields::<felan_protocol::ProtocolValidationError, felan_protocol::wire::schema::assert_json::visit::{closure#0}>  (in felan-daemon) | 3 |
| _platform_memset  (in libsystem_platform.dylib) | 3 |

### packaged/concurrent-16

429 working samples, 14485 known wait samples. Raw profile: [packaged-concurrent-16.sample.txt.gz](packaged-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 177 | 41.3% |
| other | 160 | 37.3% |
| extension hooks | 55 | 12.8% |
| JSON writing | 16 | 3.7% |
| cloning messages | 14 | 3.3% |
| socket writes | 5 | 1.2% |
| SQLite | 2 | 0.5% |

| Function | Self samples |
| --- | ---: |
| read  (in libsystem_kernel.dylib) | 62 |
| lstat  (in libsystem_kernel.dylib) | 44 |
| _platform_memmove  (in libsystem_platform.dylib) | 41 |
| __open  (in libsystem_kernel.dylib) | 20 |
| _xzm_free  (in libsystem_malloc.dylib) | 15 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 12 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 10 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 9 |
| _free  (in libsystem_malloc.dylib) | 8 |
| felan_json::write_literal::<alloc::string::String>  (in felan-daemon) | 6 |
| eventsource_stream::parser::line  (in felan-daemon) | 5 |
| __sendto  (in libsystem_kernel.dylib) | 5 |

