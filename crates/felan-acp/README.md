# Felan ACP

`serve` runs one ACP connection over newline-delimited JSON. Pass buffered input, protocol output, and a `ServeOptions` with an explicit isolated daemon runtime and the Felan version. Set `launch` if the server should start an absent daemon. Send diagnostics somewhere other than the protocol output. Cancel `shutdown` to close the connection without cancelling admitted runs. Call `serve` directly on a Tokio runtime; its future does not implement `Send`.

`login` presents the daemon's authentication catalog and follows its setup job. The daemon saves credentials. The caller can supply `open_browser` for OAuth links and decide how to map cancellation to an exit code. For secret input, `tty: true` requires that the supplied input comes from the process terminal. The crate restores the terminal's input mode when the prompt exits.

The `felan-acp` binary accepts `acp --daemon-runtime <dir>` and `acp login --daemon-runtime <dir>` for the comparison runner. It uses `FELAN_DAEMON_COMMAND` as the launcher only with the explicit isolated target. It does not record its own traffic.

## Record

Run this from the checkout root with Node.js 22.23.4 and the existing TypeScript build. The recorder runs 14 original exchanges twice through the isolated comparison runner and writes `wire-cases.json` only if both exchanges agree. It does not change `migration/acp-cases/reference`.

```sh
node crates/felan-acp/record.mjs
```

## Check

Run these from the repository root:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/c3 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-acp -- --check
cargo-clippy clippy -p felan-acp --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-acp
/opt/homebrew/bin/cargo build --release -p felan-acp
/opt/homebrew/bin/cargo build --release -p felan-daemon-bin
```

Run the comparisons one at a time from the checkout root. The runner creates the private runtime and constrains network access to the scripted provider. The full catalog is in `migration/acp-cases/scenarios/catalog.mjs`.

```sh
node --test migration/tools/acp-compare/compare.test.mjs
node migration/tools/acp-compare/run.mjs compare --client ts
node migration/tools/acp-compare/run.mjs compare --client-cmd "$CARGO_TARGET_DIR/release/felan-acp" --daemon ts
node migration/tools/acp-compare/run.mjs compare --client-cmd "$CARGO_TARGET_DIR/release/felan-acp" --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
```
