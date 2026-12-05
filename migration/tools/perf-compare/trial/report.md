# Daemon performance comparison

darwin 25.6.0, arm64, Apple M5 Pro; Node v22.23.4.
Load averages at start: 2.69, 3.34, 3.82. At end: 2.61, 2.89, 3.38.
These numbers are indicative. Concurrent builds, scheduling, and disk cache state can affect measurements.

Cells show median / p95 / spread [successful measured samples]. Spread is max minus min. Each daemon and host drops its first trial.
Frame counts are separate observations. Stream checks require contiguous offsets and identical complete text, not identical frame boundaries.

| Metric | Unit | TypeScript | Rust | Median change |
| --- | --- | ---: | ---: | ---: |
| packaged/hello.wall | ms | 686.271 / 998.587 / 367.584 [10] | 55.948 / 56.966 / 2.487 [10] | -91.8% |
| packaged/hello.rss | MiB | 192.72 / 193.73 / 1.77 [10] | 47.02 / 48.53 / 1.72 [10] | -75.6% |
| packaged/host.status.rtt | ms | 0.831 / 0.902 / 0.104 [10] | 0.651 / 0.786 / 0.199 [10] | -21.6% |
| packaged/sessions.list.rtt | ms | 0.239 / 0.271 / 0.050 [10] | 0.261 / 0.330 / 0.075 [10] | 9.2% |
| packaged/sessions.create.wall | ms | 242.402 / 312.458 / 80.026 [10] | 185.431 / 467.465 / 289.218 [10] | -23.5% |
| packaged/sessions.create.rss | MiB | 197.80 / 198.61 / 1.42 [10] | 65.13 / 65.63 / 0.55 [10] | -67.1% |
| packaged/attach.empty.wall | ms | 5.314 / 5.681 / 0.840 [10] | 1.230 / 1.802 / 0.688 [10] | -76.9% |
| packaged/attach.empty.snapshot | B | 31928 / 31928 / 0 [10] | 31928 / 31928 / 0 [10] | 0.0% |
| packaged/e2e.prompt.ack | ms | 4.955 / 5.365 / 1.141 [10] | 2.000 / 2.474 / 0.826 [10] | -59.6% |
| packaged/e2e.prompt.first | ms | 15.051 / 16.968 / 3.212 [10] | 11.922 / 13.020 / 2.292 [10] | -20.8% |
| packaged/e2e.prompt.provider-to-wire | ms | 0.251 / 0.276 / 0.046 [10] | 0.141 / 0.155 / 0.019 [10] | -43.7% |
| packaged/set_thinking.rtt | ms | 2.878 / 3.352 / 0.889 [10] | 1.740 / 1.955 / 0.921 [10] | -39.5% |
| packaged/attach.after-three-turns.wall | ms | 4.409 / 5.069 / 1.178 [10] | 1.516 / 1.992 / 0.952 [10] | -65.6% |
| packaged/attach.after-three-turns.snapshot | B | 36097 / 36097 / 0 [10] | 36097 / 36097 / 0 [10] | 0.0% |
| packaged/stream.long.wall | ms | 417.892 / 421.513 / 8.424 [10] | 458.332 / 563.570 / 157.106 [10] | 9.7% |
| packaged/stream.long.cpu | s | 0.530 / 0.540 / 0.020 [10] | 0.190 / 0.230 / 0.050 [10] | -64.2% |
| packaged/stream.long.frames | frames | 60 / 79 / 55 [10] | 1816.5 / 1860 / 62 [10] | 2927.5% |
| packaged/stream.long.rss | MiB | 236.73 / 237.27 / 1.31 [10] | 74.94 / 75.52 / 0.69 [10] | -68.3% |
| packaged/stream.fanout.wall | ms | 462.522 / 517.226 / 62.406 [10] | 515.346 / 544.559 / 74.999 [10] | 11.4% |
| packaged/stream.fanout.cpu | s | 0.535 / 0.580 / 0.050 [10] | 0.215 / 0.230 / 0.030 [10] | -59.8% |
| packaged/stream.fanout.frames | frames | 36 / 44 / 12 [10] | 7388 / 7424 / 144 [10] | 20422.2% |
| packaged/stream.burst.wall | ms | 440.765 / 453.925 / 19.076 [10] | 192.008 / 198.447 / 9.564 [10] | -56.4% |
| packaged/stream.burst.cpu | s | 0.500 / 0.510 / 0.020 [10] | 0.180 / 0.190 / 0.020 [10] | -64.0% |
| packaged/stream.burst.frames | frames | 2 / 3 / 1 [10] | 1697.5 / 1698 / 2 [10] | 84775.0% |
| packaged/stream.concurrent-1.wall | ms | 54.041 / 59.032 / 6.724 [10] | 41.369 / 46.657 / 10.763 [10] | -23.4% |
| packaged/stream.concurrent-1.cpu | s | 0.060 / 0.060 / 0.010 [10] | 0.030 / 0.030 / 0.000 [10] | -50.0% |
| packaged/stream.concurrent-1.frames | frames | 12 / 17 / 8 [10] | 144 / 145 / 3 [10] | 1100.0% |
| packaged/stream.concurrent-4.wall | ms | 285.325 / 296.030 / 13.209 [10] | 167.272 / 170.913 / 6.471 [10] | -41.4% |
| packaged/stream.concurrent-4.cpu | s | 0.330 / 0.350 / 0.020 [10] | 0.160 / 0.170 / 0.020 [10] | -51.5% |
| packaged/stream.concurrent-4.frames | frames | 6.5 / 7 / 1 [10] | 2174.5 / 2178 / 7 [10] | 33353.8% |
| packaged/stream.concurrent-16.wall | ms | 2927.515 / 3117.994 / 449.580 [10] | 1590.930 / 1712.072 / 329.273 [10] | -45.7% |
| packaged/stream.concurrent-16.cpu | s | 2.915 / 3.020 / 0.240 [10] | 0.960 / 0.990 / 0.070 [10] | -67.1% |
| packaged/stream.concurrent-16.frames | frames | 18 / 18 / 0 [10] | 16964 / 17131 / 193 [10] | 94144.4% |
| packaged/tools.many.wall | ms | 82.644 / 113.457 / 33.484 [10] | 32.459 / 33.209 / 2.164 [10] | -60.7% |
| packaged/tools.many.cpu | s | 0.095 / 0.130 / 0.050 [10] | 0.050 / 0.050 / 0.010 [10] | -47.4% |
| packaged/attach.short.wall | ms | 95.884 / 105.090 / 19.271 [10] | 42.237 / 50.672 / 13.502 [10] | -56.0% |
| packaged/attach.short.snapshot | B | 41125 / 41139 / 28 [10] | 41111 / 41111 / 0 [10] | -0.0% |
| packaged/attach.long.wall | ms | 110.641 / 190.012 / 91.118 [10] | 60.728 / 69.815 / 11.909 [10] | -45.1% |
| packaged/attach.long.snapshot | B | 224452 / 224480 / 236 [10] | 224452 / 224452 / 0 [10] | 0.0% |
| packaged/fork.large.wall | ms | 94.572 / 146.802 / 54.044 [10] | 59.378 / 71.404 / 13.623 [10] | -37.2% |
| packaged/resume.large.reload | ms | 72.417 / 263.401 / 193.665 [10] | 55.758 / 67.354 / 17.121 [10] | -23.0% |
| packaged/resume.large.attach | ms | 24.508 / 66.226 / 43.391 [10] | 5.739 / 6.319 / 0.753 [10] | -76.6% |
| packaged/compact.wall | ms | 55.383 / 60.662 / 6.826 [10] | 6.652 / 7.543 / 1.369 [10] | -88.0% |
| packaged/compact.cpu | s | 0.070 / 0.070 / 0.010 [10] | 0.020 / 0.030 / 0.020 [10] | -71.4% |
| packaged/daemon.peak-rss.peak | MiB | 392.85 / 394.84 / 5.61 [10] | 215.25 / 219.23 / 6.36 [10] | -45.2% |
| m1/hello.wall | ms | 556.553 / 857.208 / 307.322 [10] | 57.557 / 61.910 / 6.128 [10] | -89.7% |
| m1/hello.rss | MiB | 181.82 / 182.83 / 2.80 [10] | 46.96 / 53.44 / 6.72 [10] | -74.2% |
| m1/host.status.rtt | ms | 0.739 / 0.788 / 0.068 [10] | 0.654 / 0.670 / 0.068 [10] | -11.6% |
| m1/sessions.list.rtt | ms | 0.261 / 0.281 / 0.034 [10] | 0.265 / 0.305 / 0.054 [10] | 1.6% |
| m1/sessions.create.wall | ms | 41.505 / 49.632 / 9.987 [10] | 19.076 / 26.948 / 10.136 [10] | -54.0% |
| m1/sessions.create.rss | MiB | 183.91 / 184.95 / 3.00 [10] | 57.66 / 63.00 / 5.53 [10] | -68.7% |
| m1/attach.empty.wall | ms | 4.109 / 5.347 / 1.507 [10] | 0.838 / 1.014 / 0.229 [10] | -79.6% |
| m1/attach.empty.snapshot | B | 18824 / 18824 / 0 [10] | 18824 / 18824 / 0 [10] | 0.0% |
| m1/e2e.prompt.ack | ms | 5.188 / 5.723 / 1.413 [10] | 2.137 / 2.401 / 0.915 [10] | -58.8% |
| m1/e2e.prompt.first | ms | 14.623 / 16.612 / 2.710 [10] | 10.583 / 11.220 / 1.824 [10] | -27.6% |
| m1/e2e.prompt.provider-to-wire | ms | 0.250 / 0.269 / 0.034 [10] | 0.130 / 0.142 / 0.021 [10] | -47.8% |
| m1/set_thinking.rtt | ms | 3.616 / 3.919 / 1.281 [10] | 1.460 / 2.357 / 1.355 [10] | -59.6% |
| m1/attach.after-three-turns.wall | ms | 3.975 / 4.718 / 1.113 [10] | 1.031 / 1.705 / 0.950 [10] | -74.1% |
| m1/attach.after-three-turns.snapshot | B | 22765 / 22765 / 0 [10] | 22765 / 22765 / 0 [10] | 0.0% |
| m1/stream.long.wall | ms | 373.016 / 379.741 / 11.098 [10] | 459.670 / 546.749 / 122.243 [10] | 23.2% |
| m1/stream.long.cpu | s | 0.480 / 0.500 / 0.030 [10] | 0.180 / 0.220 / 0.050 [10] | -62.5% |
| m1/stream.long.frames | frames | 192.5 / 219 / 69 [10] | 1815 / 1872 / 74 [10] | 842.9% |
| m1/stream.long.rss | MiB | 217.79 / 218.47 / 0.91 [10] | 64.41 / 68.88 / 5.44 [10] | -70.4% |
| m1/stream.fanout.wall | ms | 401.498 / 408.154 / 13.266 [10] | 482.992 / 521.247 / 76.003 [10] | 20.3% |
| m1/stream.fanout.cpu | s | 0.480 / 0.490 / 0.030 [10] | 0.200 / 0.220 / 0.040 [10] | -58.3% |
| m1/stream.fanout.frames | frames | 314 / 464 / 292 [10] | 7354 / 7468 / 212 [10] | 2242.0% |
| m1/stream.burst.wall | ms | 355.359 / 363.038 / 12.338 [10] | 177.186 / 179.420 / 4.376 [10] | -50.1% |
| m1/stream.burst.cpu | s | 0.380 / 0.380 / 0.010 [10] | 0.160 / 0.160 / 0.010 [10] | -57.9% |
| m1/stream.burst.frames | frames | 3 / 3 / 0 [10] | 1696 / 1696 / 0 [10] | 56433.3% |
| m1/stream.concurrent-1.wall | ms | 38.571 / 39.397 / 2.935 [10] | 40.342 / 44.026 / 6.110 [10] | 4.6% |
| m1/stream.concurrent-1.cpu | s | 0.040 / 0.050 / 0.010 [10] | 0.020 / 0.020 / 0.010 [10] | -50.0% |
| m1/stream.concurrent-1.frames | frames | 21.5 / 24 / 12 [10] | 144 / 145 / 2 [10] | 569.8% |
| m1/stream.concurrent-4.wall | ms | 142.428 / 149.138 / 7.773 [10] | 72.735 / 73.944 / 4.310 [10] | -48.9% |
| m1/stream.concurrent-4.cpu | s | 0.160 / 0.170 / 0.020 [10] | 0.070 / 0.080 / 0.020 [10] | -56.3% |
| m1/stream.concurrent-4.frames | frames | 8 / 8 / 0 [10] | 2169 / 2169 / 0 [10] | 27012.5% |
| m1/stream.concurrent-16.wall | ms | 561.329 / 568.258 / 15.914 [10] | 324.626 / 332.290 / 23.599 [10] | -42.2% |
| m1/stream.concurrent-16.cpu | s | 0.600 / 0.690 / 0.100 [10] | 0.310 / 0.320 / 0.020 [10] | -48.3% |
| m1/stream.concurrent-16.frames | frames | 21.5 / 22 / 1 [10] | 17088 / 17093 / 107 [10] | 79379.1% |
| m1/tools.many.wall | ms | 40.338 / 40.893 / 1.647 [10] | 21.973 / 23.887 / 2.883 [10] | -45.5% |
| m1/tools.many.cpu | s | 0.040 / 0.050 / 0.010 [10] | 0.030 / 0.040 / 0.010 [10] | -25.0% |
| m1/attach.short.wall | ms | 20.847 / 26.487 / 6.466 [10] | 14.767 / 16.620 / 2.679 [10] | -29.2% |
| m1/attach.short.snapshot | B | 27797 / 27797 / 0 [10] | 27797 / 27797 / 0 [10] | 0.0% |
| m1/attach.long.wall | ms | 54.218 / 59.158 / 6.543 [10] | 32.674 / 36.668 / 6.515 [10] | -39.7% |
| m1/attach.long.snapshot | B | 211136 / 211136 / 0 [10] | 211136 / 211136 / 0 [10] | 0.0% |
| m1/fork.large.wall | ms | 37.796 / 39.219 / 2.965 [10] | 28.534 / 30.221 / 2.957 [10] | -24.5% |
| m1/resume.large.reload | ms | 35.580 / 37.456 / 3.188 [10] | 28.762 / 30.259 / 2.484 [10] | -19.2% |
| m1/resume.large.attach | ms | 21.283 / 22.250 / 1.326 [10] | 5.620 / 6.888 / 1.318 [10] | -73.6% |
| m1/compact.wall | ms | 6.042 / 7.548 / 1.829 [10] | 3.469 / 3.688 / 0.537 [10] | -42.6% |
| m1/compact.cpu | s | 0.000 / 0.010 / 0.010 [10] | 0.000 / 0.010 / 0.010 [10] | n/a |
| m1/daemon.peak-rss.peak | MiB | 323.30 / 324.03 / 40.48 [10] | 181.80 / 182.63 / 1.61 [10] | -43.8% |
| packaged/idle.cpu | s | 0.380 / 0.390 / 0.030 [10] | 0.105 / 0.110 / 0.010 [10] | -72.4% |
| packaged/idle.cpu-percent | % core | 1.266 / 1.299 / 0.100 [10] | 0.350 / 0.367 / 0.033 [10] | -72.4% |
| packaged/idle.rss | MiB | 165.54 / 166.27 / 2.31 [10] | 65.06 / 67.33 / 2.55 [10] | -60.7% |
| packaged/idle.window | s | 30.014 / 30.020 / 0.009 [10] | 30.014 / 30.020 / 0.009 [10] | -0.0% |
| m1/idle.cpu | s | 0.380 / 0.410 / 0.050 [10] | 0.100 / 0.110 / 0.010 [10] | -73.7% |
| m1/idle.cpu-percent | % core | 1.266 / 1.366 / 0.167 [10] | 0.333 / 0.367 / 0.033 [10] | -73.7% |
| m1/idle.rss | MiB | 146.38 / 146.83 / 1.83 [10] | 57.24 / 62.58 / 5.42 [10] | -60.9% |
| m1/idle.window | s | 30.015 / 30.019 / 0.007 [10] | 30.015 / 30.019 / 0.007 [10] | -0.0% |

## Install size

Node: 107.77 MiB. TypeScript packages: 175.46 MiB across 209 package directories. TypeScript total: 283.23 MiB. Rust binary: 77.04 MiB.

## Outcomes

Recorded 46 TypeScript cases. 460 Rust observations matched. 0 cases failed. 0 successful observations had no matching TypeScript result.

No unsuccessful or unmatched cases.

## Rust profiles

Apple sample thread-stack hits. Known waits are excluded from the shares. These are sample counts, not measured CPU durations. An active but unclassified stack is counted as other.

### m1/long

126 working samples, 2498 known wait samples. Raw profile: [m1-long.sample.txt.gz](m1-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 82 | 65.1% |
| other | 32 | 25.4% |
| JSON writing | 5 | 4.0% |
| cloning messages | 4 | 3.2% |
| extension hooks | 2 | 1.6% |
| socket writes | 1 | 0.8% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _platform_memmove  (in libsystem_platform.dylib) | 14 |
| _xzm_free  (in libsystem_malloc.dylib) | 10 |
| <hashbrown::raw::RawTable<usize>>::reserve_rehash::<indexmap::inner::get_hash<alloc::string::String, serde_json::value::Value>::{closure#0}>  (in felan-daemon) | 4 |
| _platform_memset  (in libsystem_platform.dylib) | 4 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 4 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 4 |
| eventsource_stream::parser::line  (in felan-daemon) | 4 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 3 |
| <str as serde_json::value::index::Index>::index_into  (in felan-daemon) | 3 |
| core::ptr::drop_glue::<serde_json::value::Value>  (in felan-daemon) | 3 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 3 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 3 |

### m1/concurrent-16

251 working samples, 16711 known wait samples. Raw profile: [m1-concurrent-16.sample.txt.gz](m1-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 151 | 60.2% |
| other | 54 | 21.5% |
| JSON writing | 28 | 11.2% |
| cloning messages | 8 | 3.2% |
| extension hooks | 5 | 2.0% |
| socket writes | 3 | 1.2% |
| SQLite | 2 | 0.8% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 28 |
| _platform_memmove  (in libsystem_platform.dylib) | 24 |
| _xzm_free  (in libsystem_malloc.dylib) | 20 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 9 |
| _platform_memset  (in libsystem_platform.dylib) | 8 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 7 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 7 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 5 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 5 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 5 |
| ryu_js::pretty::format64  (in felan-daemon) | 5 |
| xzm_malloc_zone_size  (in libsystem_malloc.dylib) | 4 |

### packaged/long

126 working samples, 5362 known wait samples. Raw profile: [packaged-long.sample.txt.gz](packaged-long.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 86 | 68.3% |
| other | 24 | 19.0% |
| JSON writing | 9 | 7.1% |
| cloning messages | 3 | 2.4% |
| extension hooks | 3 | 2.4% |
| socket writes | 1 | 0.8% |
| SQLite | 0 | 0.0% |

| Function | Self samples |
| --- | ---: |
| _platform_memmove  (in libsystem_platform.dylib) | 14 |
| _xzm_free  (in libsystem_malloc.dylib) | 13 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 8 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 7 |
| lstat  (in libsystem_kernel.dylib) | 7 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 5 |
| <indexmap::inner::Core<alloc::string::String, serde_json::value::Value>>::push_entry  (in felan-daemon) | 4 |
| _malloc_zone_malloc  (in libsystem_malloc.dylib) | 4 |
| <std::hash::random::RandomState as core::hash::BuildHasher>::hash_one::<&alloc::string::String>  (in felan-daemon) | 4 |
| __recvfrom  (in libsystem_kernel.dylib) | 4 |
| core::ptr::drop_glue::<serde_json::value::Value>  (in felan-daemon) | 3 |
| <alloc::string::String as core::clone::Clone>::clone  (in felan-daemon) | 3 |

### packaged/concurrent-16

364 working samples, 20690 known wait samples. Raw profile: [packaged-concurrent-16.sample.txt.gz](packaged-concurrent-16.sample.txt.gz).

| Subsystem | Self samples | Share |
| --- | ---: | ---: |
| engine | 173 | 47.5% |
| other | 112 | 30.8% |
| extension hooks | 48 | 13.2% |
| JSON writing | 19 | 5.2% |
| socket writes | 6 | 1.6% |
| cloning messages | 4 | 1.1% |
| SQLite | 2 | 0.5% |

| Function | Self samples |
| --- | ---: |
| lstat  (in libsystem_kernel.dylib) | 53 |
| _platform_memmove  (in libsystem_platform.dylib) | 34 |
| _xzm_free  (in libsystem_malloc.dylib) | 20 |
| _xzm_xzone_malloc  (in libsystem_malloc.dylib) | 16 |
| <core::hash::sip::Hasher<core::hash::sip::Sip13Rounds> as core::hash::Hasher>::write  (in felan-daemon) | 12 |
| _xzm_xzone_malloc_tiny  (in libsystem_malloc.dylib) | 9 |
| <deduplicated_symbol>  (in libsystem_malloc.dylib) | 8 |
| _platform_memset  (in libsystem_platform.dylib) | 7 |
| __open  (in libsystem_kernel.dylib) | 7 |
| _platform_memcmp  (in libsystem_platform.dylib) | 6 |
| core::ptr::drop_glue::<serde_json::value::Value>  (in felan-daemon) | 6 |
| _free  (in libsystem_malloc.dylib) | 6 |

