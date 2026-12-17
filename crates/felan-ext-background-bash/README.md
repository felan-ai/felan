# Background Bash

`backgroundBash.foregroundTimeoutSeconds` sets the default and maximum foreground wait for Bash commands without a PTY. The default is 120 seconds. After the wait, the same job continues in the background. The setting does not cap PTY calls or `wait_background_bash`.

## Check

From the repository root, run the Rust tests with Node 22.23.4 and the existing TypeScript build. The parity tests start the isolated `tests/reference.mjs` oracle. They compare tool declarations, prompt guidelines and tool results with the original.

To regenerate `src/tools.json`, run `node crates/felan-ext-background-bash/tests/reference.mjs definitions --template > crates/felan-ext-background-bash/src/tools.json`. Template mode loads the original with a sentinel timeout and replaces that value with `{timeout}`. The Rust extension inserts its configured timeout at registration. Plain `definitions` still records the live declarations for parity tests.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/bash CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo test -p felan-ext-background-bash --features migration -- --test-threads=2
```

To record and compare the capped wait through both daemons, see `migration/session-cases/k15/README.md`.
