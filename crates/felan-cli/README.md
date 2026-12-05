# Felan CLI

This crate builds the `felan` binary. It parses the Felan command line, runs headless sessions and daemon commands, and reads savings for an isolated agent directory. The binary starts its own daemon by default. It dispatches `--internal-daemon` before it opens a runtime so the daemon can adopt readiness descriptor 3. If an isolated client has an executable at the absolute `FELAN_DAEMON_COMMAND` path, it uses that executable instead.

For daemon and client tests, use a fresh, owner-only directory below `/tmp`. Put `HOME` and `FELAN_AGENT_DIR` in that fixture. Pass `--daemon-runtime` to commands that contact the daemon. The runtime directory must contain the `agent` directory before launch. The binary refuses the production daemon. Its savings command reads only the agent directory selected through the isolated environment.

The TUI, ACP serving and ACP login entry points return errors until their crates are wired in. The development build refuses to reinstall the linked checkout. Update checks and installation are offline stubs. The release packaging task must choose how to identify the installed distribution, check releases, and upgrade the executable through the manager that installed it.

## Record

Run this from the checkout root with Node 22.23.4 and the existing TypeScript build. Do not install dependencies or rebuild TypeScript. The recorder calls the original parser with launch callbacks that never start a client or daemon. It reads a savings fixture it creates under `/tmp` and removes the fixture on exit.

```sh
node crates/felan-cli/record.mjs
```

The recorder writes argument output, launch options, the config option catalog, diagnostics, model resolution, error redaction, and savings reports. Do not edit the recordings to make a test pass.

## Check

From the repository root, run these commands one at a time:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/c2 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-cli -- --check
cargo-clippy clippy -p felan-cli --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-cli
/opt/homebrew/bin/cargo build --release -p felan-cli
/opt/homebrew/bin/cargo build --release -p felan-daemon-bin
```

Run the comparisons one at a time in the foreground from the checkout root. The runner uses `/tmp/felan-cli-compare`, starts isolated daemon processes, and removes its fixtures. Both comparisons use the existing TypeScript recordings.

```sh
node migration/tools/cli-compare/run.mjs compare --client-cmd "$CARGO_TARGET_DIR/release/felan" --daemon ts
node migration/tools/cli-compare/run.mjs compare --client-cmd "$CARGO_TARGET_DIR/release/felan" --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
```
