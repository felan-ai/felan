# Felan terminal application

`felan-tui` connects the terminal widgets and client to an isolated daemon. `run_daemon_terminal` takes a `SessionClient` and `TerminalOptions`. It owns the terminal and closes the client when it exits. `felan-cli` resolves the target and launch command before running it.

## Record

Run this from the worktree root with Node 22.23.4 and the existing TypeScript build. The recorder reads and writes temporary settings. It does not open a terminal, start a daemon or contact a service.

```sh
(
  scratch=$(mktemp -d /tmp/felan-v2-record.XXXXXX) || exit 1
  trap 'rm -rf "$scratch"' EXIT
  mkdir -m 700 "$scratch/home" "$scratch/agent" "$scratch/tmp"
  env -i PATH="$PATH" HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" \
    PI_CODING_AGENT_DIR="$scratch/agent" TMPDIR="$scratch/tmp" PI_OFFLINE=1 \
    FELAN_SKIP_VERSION_CHECK=1 node rust/crates/felan-tui/cases/record.mjs
)
```

Pass an output path to record without replacing `cases/application.json`. The Rust tests replay the settings and remote command text cases without Node. Do not edit the recording to fix a mismatch.

Run `rust/crates/felan-tui/cases/record-mounts.mjs` in the same isolated Node environment to record `cases/mounts.json`. The script drives the original preference store, supplies canned responses to the remote command, submits Prewalk feedback, and renders a PNG tool result with and without a terminal image protocol. Pass an output path to keep the checked-in file unchanged. `cargo test -p felan-tui` replays the cases without Node.

To record `cases/capabilities.jsonl`, use the same isolated Node environment and run `rust/crates/felan-tui/cases/record-capabilities.mjs`. The script runs Pi's detector with fixture terminal variables and a stub tmux result. It never runs tmux. Pass an output path to keep the checked-in file unchanged. Run `cargo test -p felan-tui terminal_startup_capabilities_match_pi` from `rust/` to replay the cases without Node.

## Check

Run these from `rust/`:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/v2 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui -p felan-cli --check
cargo-clippy clippy -p felan-tui -p felan-cli --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui -p felan-cli
/opt/homebrew/bin/cargo build --release -p felan-cli
```

For the end-to-end check, follow [the tmux comparison README](../../tools/tui-compare/README.md). Check for an active comparison and the fixed fixture directories before each run. Set `FELAN_TUI_RUST_CLIENT` to the release `felan` and `FELAN_TUI_RUST_DAEMON` to an isolated release daemon. Run with `--clients ts,rust`. Use `--pair ts,ts` to test the Rust client with the TypeScript daemon and `--pair ts,rust` to test with the Rust daemon. Each run captures the original TypeScript screen again.

The Prewalk scenarios use `--host-config rust/session-cases/tui/host.k4.json` and `--scenario prewalk-review-approve --scenario prewalk-review-feedback --scenario prewalk-review-cancel`. The runner captures the entry and review panels and waits for each decision to reach the transcript. Use `--clients ts,ts --pair ts,ts` twice before checking the Rust client. Set `FELAN_TUI_RUST_DAEMON=self` with `--clients ts,rust --pair ts,rust` to use the daemon in the Rust release binary. The tmux fixture does not test terminal image drawing or remote pairing.

For idle CPU, terminal writes during a stream, and the startup and tool workloads, follow [the client performance README](../../tools/client-perf/README.md). Check the process list before starting either comparison. Run them one at a time.
