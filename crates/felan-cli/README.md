# Felan CLI

This crate builds the `felan` binary. It parses the Felan command line, runs headless sessions and daemon commands, and reads savings for an isolated agent directory. The binary starts its own daemon by default. It dispatches `--internal-daemon` before it opens a runtime so the daemon can adopt readiness descriptor 3. If an isolated client has an executable at the absolute `FELAN_DAEMON_COMMAND` path, it uses that executable instead.

For daemon and client tests, use a fresh, owner-only directory below `/tmp`. Put `HOME` and `FELAN_AGENT_DIR` in that fixture. Pass `--daemon-runtime` to commands that contact the daemon. The runtime directory must contain the `agent` directory before launch. The binary refuses the production daemon. Its savings command reads only the agent directory selected through the isolated environment.

The development build refuses to reinstall the linked checkout. Update checks and installation are offline stubs. The release packaging task must choose how to identify the installed distribution, check releases, and upgrade the executable through the manager that installed it.

## Installed build identity

The TUI captures its executable path before an upgrade can replace that file. On a build mismatch it runs that path with `--internal-client-build` and the serialized isolated or trial target. The child prints `InstalledClientBuild` as JSON without starting a daemon or loading credentials. A five-second deadline, a 16 KiB output limit and protocol validation bound the probe. A missing executable, failed read or invalid response keeps the daemon restart warning.

The probe takes the packaged host configuration and the identities of the providers that the build serves itself from `felan-daemon-bin` (`default_host`, `provider_identities`), so there is one copy of each. An unknown provider fails the probe rather than causing a relaunch.

The daemon version, manager package/version and provider digest decide whether only the client is stale. Configuration digest differences do not. Client-only relaunch resumes the session and cwd and removes `FELAN_RESTART_DAEMON`. Explicit `/restart` still passes the daemon identity to replace.

Check the terminal scenarios with two client builds that implement the internal probe and differ in a build identity field:

```sh
export FELAN_COMPARE_SLOT=7
node migration/tools/tui-compare/scenarios/v19.mjs --client-old /tmp/old/felan --client-new /tmp/new/felan
node migration/tools/tui-compare/scenarios/v19.mjs --original-only
```

The runner stages isolated installations and keeps the original's references in memory. Its automatic scratch-binary patch is only usable when the reported identity changes. Optimized builds can embed version strings as machine-code immediates, so the runner rejects a patch that does not change the probe's output. Supply two separately compiled builds in that case.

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

## Voice

`felan voice` runs the standalone terminal or attaches to an existing owner. `--background` runs without a terminal, `--call` starts a call, and `--focus <session-id>` selects a session. `--daemon-runtime <dir>` selects the same isolated daemon as other client commands.

The executable dispatches `--internal-voice-helper` and `--internal-voice-keys` before the ordinary client runtime. Each mode creates its own current-thread runtime. The media crate owns the native key run loop. A detached owner starts this executable through `--internal-voice-owner`, creates a new Unix session before creating its runtime, and runs `voice --background`. Its checked log file and configuration root come from `felan-voice-runtime`.

Voice owners and clients use the CLI version, daemon version, manager package/version and provider digest reported by this build. The identity ends in `-window`. Configuration changes alone do not change it.

On builds without the native helper, the internal helper modes do not exist. The command reports "This build has no voice helper; set FELAN_VOICE_HELPER to an external helper executable." unless that variable names an external helper. This is I-046. The launcher uses the current executable rather than JavaScript's `FELAN_CLI` override, as ADR-051 requires.

Record the voice command cases and check them against the release build from the repository root:

```sh
export FELAN_COMPARE_SLOT=7
node migration/tools/cli-compare/run.mjs record --only voice-help --only voice-unknown-option --only voice-mistyped
node migration/tools/cli-compare/run.mjs compare --client ts --only voice-help --only voice-unknown-option --only voice-mistyped
node migration/tools/cli-compare/run.mjs compare --client-cmd /tmp/felan-rust-target/vo8/release/felan --daemon ts --only voice-help --only voice-unknown-option --only voice-mistyped
```
