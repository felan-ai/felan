# Linux checks

Run these commands from the Felan worktree root on a Docker host that can run `linux/arm64` and `linux/amd64` containers. The build runs on arm64. The final smoke test runs on amd64 through Docker's platform support. The default is two Cargo build jobs. Set `FELAN_LINUX_CHECK_JOBS=1` if the builder runs out of memory.

```sh
migration/tools/linux-check/run.sh all
migration/tools/linux-check/run.sh tests
migration/tools/linux-check/run.sh release
migration/tools/linux-check/run.sh compare
migration/tools/linux-check/run.sh amd64
```

`all` takes one snapshot and runs the four checks in order. Each standalone command takes its own snapshot. `tests` compiles and runs the workspace with one `cargo test --workspace --no-fail-fast` invocation. Cargo resolves features once for the whole workspace, so a crate that compiles only because another crate enables a feature for it passes here. The earlier loop of one `cargo test -p` per crate caught that and took about 6 minutes longer (525 s against 173 s on a warm cache). Cargo uses `FELAN_LINUX_CHECK_JOBS` build jobs, and each test binary uses two test threads. The script installs and builds the TypeScript copy first for Rust tests that need it. `release` builds the arm64 `felan-daemon`. `compare` builds that binary and the TypeScript copy, then runs the full session catalog with each daemon. `amd64` cross-builds `felan-daemon` and checks that it refuses a production target in a networkless amd64 container. The target points to a new temporary directory inside the container. The cross-build stays separate from the comparisons, so it does not add memory pressure while both daemons run.

If other work is adding crates to the checkout, name the crates whose own compiler errors may be reported as skips. The script excludes those crates from the workspace test selection and tests each one in a separate Cargo invocation. An exclusion does not remove a crate that another selected crate needs as a dependency. A compiler error still triggers the existing one-time build retry after two minutes on the same snapshot. A skipped crate prints its compiler diagnostics. The option does not skip test failures or stop checks from reporting dependency failures in other crates. Unknown crate names fail before tests start.

```sh
FELAN_LINUX_CHECK_WIP='felan-tui' \
  migration/tools/linux-check/run.sh all
```

The script prints the commit, worktree status and a checksum of the copied regular files. It copies tracked files and non-ignored untracked files from a read-only mount. It excludes `node_modules`, `dist`, `target`, Git metadata, npm configuration and `.env` files. Every subsequent command runs without the worktree mount. Only image builds and package downloads need network access. The Linux tests and both daemons run without external network access or real account data.

Before Docker starts, the script checks that `original/` is clean and built at the commit in `migration/ORIGINAL`. The snapshot includes that checkout's tracked files under `/work/original`, and its checksum covers those files. Linux installs and builds run there instead of copying the host's dependencies or build outputs.

Each check prints its elapsed seconds and exit status. The final `Linux check time total` line includes image preparation, the snapshot, downloads, all selected checks and container cleanup. The test summary counts passed, failed and skipped Cargo invocations as test groups, then reports passed, failed and ignored Rust tests across their logs. Without named work-in-progress crates there is one test group.

Run one invocation at a time. The script keeps the build image `felan-linux-check:rust1.100.0-node22.23.4`, the `felan-linux-check:amd64-smoke` image and the `felan-linux-check-cargo` volume. The volume holds Cargo's registry under `cargo-home` and build outputs under `/tmp/felan-rust-target/l0`. The script removes its containers and the source snapshot volume when it exits. Save stdout and stderr together if you need to keep the diagnostics.

`CARGO_TARGET_DIR` overrides the build path inside the container. `FELAN_COMPARE_SLOT` pins both daemon sides to one slot and runs them in sequence, including hosts that otherwise overlap.

Cargo decides by file times whether a cached build is current, and the copy keeps the file times of the checkout. A cache that another checkout filled later would look newer than a file changed before that, and Cargo would reuse the old build. The snapshot step therefore keeps a digest of every copied file in `.source-times.json` on the cache volume and gives each file the time at which the cache first saw its content. It prints how many files are new to the cache. Before 2026-12-05 the tool did not do this: a run from a second checkout left the cache newer than files edited in the first, and two later runs compared a daemon built from old engine and daemon sources.

## Recordings and counts

This tool does not write recordings. See [the session comparison README](../../session-cases/README.md) for recording commands. `compare` includes thirteen hosts. It runs all seven recorded cases on `k12` and invokes the dedicated recorders for `k19` and `k20`. The `k20` count excludes the archived `close-child-question` trial, as the recorder does. It prints counts and the first difference in each unequal artifact, or the operation that failed, for each host and daemon.

For each host, the Rust daemon uses comparison slot 1 and TypeScript uses slot 2 inside the container. The two sides run at the same time and finish before the next host starts. Hosts `k9`, `k16` and `k18` run one side at a time. This prevents overlap on the platform fixture's port 39179 and the llama fixture's port 39180. The script saves each side's output separately and prints both after they finish. These slots and their `/tmp` roots belong to the container, not the Docker host. A failed side does not stop the other side, later hosts or the final Linux capture comparison.

Pass host names to `compare` to run a subset. Set `FELAN_LINUX_CHECK_REPEATS` to run the comparisons more than once without rebuilding the snapshot. Each pass gets its own capture directory inside the container.

```sh
FELAN_LINUX_CHECK_REPEATS=5 migration/tools/linux-check/run.sh compare k16
migration/tools/linux-check/run.sh compare k16 k12
```

By default `compare` and `all` require committed references. To check a worktree before committing its recordings, run:

```sh
FELAN_LINUX_CHECK_DIRTY_REFERENCES=1 migration/tools/linux-check/run.sh compare
```

The opt-in copies the current reference files into the snapshot through the same read-only mount. No container writes to the worktree.

The `Linux pair` counts compare the Rust and TypeScript captures from the same run with the existing comparison rules. These counts help separate shared differences against the recordings from Rust-only differences. A missing capture means at least one daemon failed before saving its artifacts. The pair comparison does not change the result of either comparison against the references. A failed check exits nonzero and does not prevent independent checks from running.

See [Linux verification results](RESULTS.md) for the first run's counts and failures.

The helper tests use stand-ins for Cargo and the comparison runners. They check the command selection, compiler-error skips, failure reporting and fixed-port serialization without Docker or a daemon.

```sh
bash -n migration/tools/linux-check/run.sh
node --test migration/tools/linux-check/run.test.mjs
```

## TLS without OpenSSL

Use the existing arm64 builder image and a local `debian:bookworm-slim` image that has no `libssl3`. Docker must already have the smoke image for the selected architecture. The host Cargo registry must contain the files from `cargo fetch --locked`. `FELAN_LINUX_TLS_REGISTRY` can point at a different registry directory and `FELAN_LINUX_TLS_SMOKE_IMAGE` can name a preloaded Debian smoke image. The script does not pull an image or use the network.

```sh
migration/tools/linux-check/tls.sh arm64
migration/tools/linux-check/tls.sh amd64
```

Run one command at a time. Each command builds the release binaries for its target, collects their dependency notices, runs the native arm64 loopback probe and tests the workspace crates that depend on the HTTP or WebSocket clients. It starts the target binaries in the separate smoke image. It prints `TLS probe: 8 checks passed`, `Client-crate tests passed for 19 packages.`, both `ldd` listings and `Linux TLS smoke: both binaries ran without libssl3.`. Allow about 20 minutes per command for a cold build. This is an estimate, not a Linux measurement.
