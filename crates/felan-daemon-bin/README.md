# Daemon entry point checks

Record startup failures from the pinned original with Node.js 22.23.4, then check that a second recording is identical.

```sh
node crates/felan-daemon-bin/tests/start-failure-record.mjs --write
node crates/felan-daemon-bin/tests/start-failure-record.mjs
```

The recorder uses a fresh temporary home and runtime, denies dependency installs and supplies stand-ins for model CLIs. It removes its fixture after both cases finish. The Rust test replays the exit status and exact output without Node or the original checkout.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k60 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo
cargo-fmt fmt -p felan-daemon-bin --check
cargo-clippy clippy --locked -p felan-daemon-bin --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-daemon-bin --no-fail-fast
```
