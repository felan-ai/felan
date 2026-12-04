# Local packaging results

These runs built `felan-cli` at `53b605171e6d027894c1bd062b64f20266c18157`. They did not build the changing worktree. The archived lockfile was missing the workspace entries for `felan-models-bedrock`, `felan-tui-agents`, `felan-tui-dialogs`, `felan-tui-forms` and `felan-tui-panels`. For these runs Cargo updated the lockfile in the archive only. No registry dependency changed in that diff. Release builds still require `--locked`.

The host was Apple Silicon, macOS 26.6.2, with 18 logical CPUs and 48 GiB of RAM. The Linux VM had 8,215,052,288 bytes of RAM. Linux builds used Rust 1.100.0 on Debian 12, with two jobs. macOS used Rust 1.100.1, with two jobs. macOS used the installed Rust `x86_64-apple-darwin` target for the cross-build. Linux produced amd64 with the existing builder's GNU cross-toolchain. Linux amd64 execution used Docker emulation.

## Release profile

| Target and profile | LTO | Codegen units | Strip | Panic | Binary bytes | Build wall s | `--version` median ms | Launch to `hello` median ms |
| --- | --- | ---: | --- | --- | ---: | ---: | ---: | ---: |
| macOS arm64 baseline | Cargo default | 16 | none | unwind | 76,076,088 | 472.533 | 9.63 | 213.56 |
| macOS arm64 thin | thin | 1 | symbols | unwind | 52,644,008 | 356.530 | 9.79 | 218.87 |
| macOS arm64 fat | fat | 1 | symbols | unwind | 48,475,048 | 478.762 | 9.45 | 241.13 |
| macOS arm64 abort | thin | 1 | symbols | abort | 41,414,840 | 312.314 | 8.66 | 585.20 |
| macOS x64 thin | thin | 1 | symbols | unwind | 55,943,992 | 352.090 | 38.43 | 233.07 |
| Linux arm64 thin | thin | 1 | symbols | unwind | 44,553,584 | 397.306 | 10.65 | Not run |
| Linux x64 thin | thin | 1 | symbols | unwind | 50,332,472 | 319.366 | 38.57 | Not run |
| Linux arm64 thin, static OpenSSL | thin | 1 | symbols | unwind | 48,705,192 | 239.182 | 8.12 | Not run |

Wall time covers `cargo build`, not source extraction, registry seeding, license collection, or packing. The targets shared warmed registry caches but had different dependency caches. The static OpenSSL build reused part of the Linux thin build. Other tasks were compiling while these ran. Do not compare cross-architecture build times or treat these numbers as a controlled throughput benchmark.

Each startup entry is the median of nine isolated invocations. macOS `hello` uses the real `rust/tools/perf-compare` launcher and an `exec felan --internal-daemon` adapter. It includes the launcher, sandbox and each new fixture. That launcher uses macOS `sandbox-exec` and `time -l`, so Linux measures only `--version`. Docker amd64 and Rosetta timings are not native timings. The abort trials varied from 452.94 ms to 11,654.09 ms for `hello`, so they do not establish an effect from panic strategy. The optimized macOS builds were started before the `DYLD_FALLBACK_LIBRARY_PATH` workaround in `build.sh`. They emitted `stripping debug info with rust-objcopy failed` because the official toolchain's `rust-objcopy` could not find `@rpath/libLLVM.dylib`. The table gives the executable sizes measured after that warning. With the new fallback path, `rust-objcopy --version` ran and a small Rust Mach-O binary built with `-C strip=symbols` without warnings. The full size measurements were not repeated with the workaround.

Use `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, and `panic = "unwind"` for the first candidate release. Thin produced smaller binaries than baseline, with similar measured startup. Fat saved more space but did not improve launch to `hello` in this run. Keep unwind because Rust currently catches panics in logging and task subscribers, `rust/crates/felan-runtime/src/logger.rs:136` and `rust/crates/felan-ext-tasks/src/store.rs:183,280`. Repeat the session throughput workload before claiming a runtime gain or switching to fat LTO. This directory does not change the workspace release profile.

### Throughput of the thin profile

Measured later by the coordinating session, on 2026-12-04 at `622d8e88`: the daemon built with the default release profile and with thin LTO, one codegen unit and stripped symbols, both through `rust/tools/perf-compare`, ten trials per workload, one run after the other. The load average was 13 falling to 4 during the default run and 4 to 6 during the thin run. The daemon binary is 73.7 MB by default and 44.6 MB thin, and a build from an empty target directory took 71 and 110 seconds.

| Workload, median | Packaged host, default | Packaged host, thin | Three-extension host, default | Three-extension host, thin |
| --- | ---: | ---: | ---: | ---: |
| Long stream, daemon CPU | 0.190 s | 0.175 s | 0.170 s | 0.170 s |
| 16 concurrent streams, daemon CPU | 1.030 s | 1.005 s | 0.345 s | 0.315 s |
| Attach with a 300-turn history | 72.9 ms | 80.0 ms | 36.9 ms | 38.0 ms |
| Fork of a large session | 70.1 ms | 77.1 ms | 33.8 ms | 39.2 ms |
| Reload of a large session | 67.0 ms | 72.8 ms | 33.8 ms | 35.8 ms |
| Manual compaction | 7.2 ms | 8.1 ms | 4.0 ms | 4.2 ms |
| Session create | 191.0 ms | 196.9 ms | 23.1 ms | 23.8 ms |

The thin profile is not faster. Streaming CPU is equal within the spread. The large-session workloads are 3 to 16 percent slower in the medians, although the thin run had the quieter machine, and their spreads are wide (the p95 of the thin attach is 276 ms against 85 ms). One pair of runs does not settle whether that is the profile or noise. What the profile buys is size: 39 percent less. The recommendation above was made from startup time alone. With run time first and size second, keep the default profile until a repeated measurement shows that thin costs nothing, and measure `codegen-units = 1` and LTO apart when that is done.

## Linked libraries and OS minimums

| Target | Minimum identified | Dynamic libraries |
| --- | --- | --- |
| macOS arm64 and x64 | macOS 11.0 | `Security.framework`, `CoreFoundation.framework`, `libiconv.2.dylib`, `libSystem.B.dylib` |
| Linux arm64 | glibc 2.34 | `linux-vdso.so.1`, `libssl.so.3`, `libcrypto.so.3`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-aarch64.so.1` |
| Linux x64 | glibc 2.34 | `libssl.so.3`, `libcrypto.so.3`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2` under Docker emulation |
| Linux arm64, static OpenSSL | glibc 2.34 | `linux-vdso.so.1`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-aarch64.so.1` |

`vtool` reports the Mach-O deployment target. `readelf -V` reports the highest required glibc symbol version, which does not by itself prove the entire binary on that glibc release. `otool -L` and `ldd` showed no other libraries. A fixture with a non-system dylib failed the macOS link check with `Unexpected dynamic library:`. No test ran on macOS 11 itself.

## Linux TLS

System OpenSSL works where both glibc and OpenSSL 3 runtime packages are available. Debian 12 with `libssl3` was tested. Ubuntu 22.04 with `libssl3` and newer glibc distributions with OpenSSL 3 are candidates, not tested here. A base image that omits `libssl.so.3` and `libcrypto.so.3` cannot start the dynamic build. The disposable Bookworm smoke container produced `not found` for both libraries after removing those files. In the same fixture the static OpenSSL binary ran `--version`. Debian 11 and Ubuntu 20.04 are below the observed glibc floor and ship an older OpenSSL. Alpine uses musl and remains unsupported by either glibc build.

The static OpenSSL arm64 `felan` was 4,151,608 bytes larger than the system OpenSSL build. It still uses glibc and the Linux certificate store. Releasing it would require redistributing the additional OpenSSL license terms, tracking OpenSSL updates and rebuilding Felan when OpenSSL needs a security fix. The experiment used the distribution's OpenSSL `.a` files. It did not vendor OpenSSL source.

The standalone `tls.sh` probe uses the same reqwest 0.13.5 API for both TLS implementations. Each candidate made 31 fresh HTTPS requests and 31 requests on one reused connection, with an independent check that it rejected an untrusted CA. The server measured TCP accept to secure connection; the client measured send to receipt of the complete body. The reused request median excludes the first connection. The server was a loopback fixture in a networkless Linux arm64 container, not a provider.

| TLS probe | Probe bytes | Fresh handshake median ms | Fresh request median ms | Reused request median ms |
| --- | ---: | ---: | ---: | ---: |
| System OpenSSL | 1,513,528 | 0.786 | 1.475 | 0.049 |
| Static OpenSSL | 5,665,128 | 0.751 | 1.359 | 0.046 |
| Rustls 0.23.40 with ring 0.17.14 | 2,758,680 | 0.431 | 0.931 | 0.082 |

All three variants rejected the synthetic CA with default trust and accepted it through `SSL_CERT_FILE`. Reqwest's Rustls verifier uses platform roots, via `rustls-platform-verifier` and `rustls-native-certs` on Linux. It does not silently substitute a Mozilla root list. The probe did not exercise enterprise trust stores, proxies, WebSockets, or provider traffic. The Rustls byte count is for the isolated probe, not the full `felan` executable. The full binary still selects native TLS in its committed manifests.

Prefer Rustls with ring for the Linux release once the adapters are updated. The probe removes the OpenSSL dynamic requirement, makes smaller files than the static OpenSSL probe, and had the lowest fresh handshake and request median. Check WebSocket compatibility and the full binary size before switching. Until then keep the system OpenSSL build and document the runtime packages rather than quietly bundling OpenSSL. Leave macOS on system TLS.

Switch the non-macOS reqwest features to `rustls-no-provider` in `felan-auth`, `felan-daemon-bin`, `felan-ext-codex`, `felan-ext-mcp`, `felan-ext-web-access`, `felan-models`, `felan-models-anthropic`, `felan-models-bedrock`, `felan-models-google`, `felan-models-responses` and `felan-remote`. Also check new adapters, including Mistral when it joins the daemon. Select native roots for the Rustls WebSocket dependencies in `felan-models-responses` and `felan-remote`. Install ring's Rustls crypto provider before constructing the first client in each daemon entry point. Target-specific feature selection must leave no active native-TLS edge on Linux. Recheck `cargo tree`, `ldd`, system trust and provider WebSockets.

## Install checks

The recorder captured `--version`, `--help`, and `daemon status --json` from the built TypeScript CLI under Node 22.23.4. The second recording matched byte for byte. The isolated status case has no daemon. All four platform packages matched all three cases, for 12 matching runs. Intel macOS installed using Intel Node under Rosetta. Linux installed offline in networkless containers. The launcher unit suite has four passing tests, covering PID, argument/environment and exit behavior plus unsupported, omitted and mismatched platform packages. Bash and Node syntax, Rust formatting and Clippy for the probe, ShellCheck 0.11.0, and actionlint 1.7.11 passed. The workflow was not dispatched and no package or archive was published or uploaded.

| Package suffix | Tarball bytes |
| --- | ---: |
| Main | 5,647 |
| `darwin-arm64` | 19,929,947 |
| `darwin-x64` | 20,863,657 |
| `linux-arm64` | 19,256,514 |
| `linux-x64` | 20,348,228 |

Known release gaps are listed in [install-assets.md](install-assets.md) and [update.md](update.md). The Cargo license inventory found source notices for 279 of 287 packages on macOS and 281 of 289 on Linux. The release owner still needs to supply or verify the eight missing standalone license texts and review the full package against the repository's license gate.
