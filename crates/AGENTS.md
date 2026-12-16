# Rust workspace

The Cargo workspace is at the repository root: `Cargo.toml`, `Cargo.lock`, the crates under `crates/` and the protocol contract under `contract/`. `docs/rust/DECISIONS.md` and `docs/rust/GLOSSARY.md` are binding. `cargo build` and `cargo test` need only Rust.

## What belongs here

- A crate holds its source, its tests and the recorded data those tests replay.
- Nothing under `crates/` or `contract/` may need the TypeScript build to compile.
- A test that runs the TypeScript original, starts Node, or reads a file under `original/` or `migration/` carries `#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]`, and its crate declares the feature `migration`. A plain `cargo test` skips it. `cargo test --workspace --features migration` runs it and needs Node 22.23.4 and `original/`, the built checkout of the original that `node migration/tools/original/setup.mjs` makes (ADR-050). A path into the original starts at the repository root with `original/`.
- A script that records or generates test data from the TypeScript original is migration material even when it sits beside the data it writes. Do not add a product dependency on it.

## Rules for Rust code

- `unsafe` is denied workspace-wide. Use a safe wrapper from `nix` or `rustix` for system calls. If no safe wrapper exists, do not add an obscure crate to hide the `unsafe`. Stop and describe the need in your result. ADR-018 and ADR-019 list the two approved exceptions.
- A new third-party crate must be widely used and actively maintained. Check its download count and repository on crates.io before adding it, and name it in your result.
- The shipped binaries link system libraries only. Do not add a normal dependency that links another dynamic library, such as the `openssl` crate, which links Homebrew's OpenSSL on macOS. Sign and verify with `ring`. A test may use `openssl` as a dev-dependency to check a result with a second implementation.
- Build every HTTP client with `felan_tls::http_client_builder()` and every WebSocket connection with `felan_tls::connect_websocket()`, and never enable a TLS feature on a crate's own `reqwest` or `tokio-tungstenite` (ADR-044). `felan-tls` selects the system's TLS on macOS and Windows and rustls with ring elsewhere. `clippy.toml` rejects the direct constructors.
- Keep an HTTP client that outlives one request in a `felan_tls::PerRuntime`, not in a `static` or a `OnceLock` of its own. The daemon can run sessions on several worker threads, each with its own runtime (ADR-045), and a pooled connection is driven by the runtime that opened it.
- Return errors where the original returns or throws. `unwrap`, `expect` and `panic!` are only for states the original also treats as impossible.
- Default to no comments. Add one only when the reason is not obvious from the code. Never mention a task or ticket in a comment. Write prose in plain sentences without em dashes.
- Write output that is compared with the original through the JSON writer in `felan-protocol`. Parse compared JSON with `felan_json::parse` and write it with `felan_json::to_string`.
- A test that pauses or advances the Tokio clock must not assume that code under test reads the same clock: file times and `OffsetDateTime::now_utc` stay on the wall clock, and timers that normally fire seconds apart fire at once.

## Commands

Run these from the repository root. Use your own target directory so parallel builds do not block each other.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/<your-task-key>
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo
cargo-fmt fmt -p <crate>
cargo-clippy clippy --locked -p <crate> --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p <crate> --no-fail-fast
```

Set every variable of the second line in every cargo command. Without the first two, one target directory grows to 60 GB (30 GB of incremental data, the rest debug information), and a command that omits them rebuilds everything a second time. `CARGO` makes nextest's own cargo calls use the same toolchain. Delete your target directory when your task is done, but never `/tmp/felan-rust-target/parent`, which the verification shares.

`cargo nextest run` replaces `cargo test`. It runs each test in its own process and many at once, with the settings in `.config/nextest.toml`, which has no retries. Add `--features migration` for a crate that declares the feature to run the tests that compare with the TypeScript original. The workspace has no doctests, so nextest covers every test. `migration/AGENTS.md` says which verification tier to run for a port change.

On the port's development machine, use `cargo-fmt fmt` and `cargo-clippy clippy`, not `cargo fmt` and `cargo clippy`, because the subcommand form resolves to an older rustup toolchain there. If cargo output looks summarized or cut off, call `/opt/homebrew/bin/cargo` by its absolute path.
