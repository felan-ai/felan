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
    FELAN_SKIP_VERSION_CHECK=1 node crates/felan-tui/cases/record.mjs
)
```

Pass an output path to record without replacing `cases/application.json`. The Rust tests replay the settings and remote command text cases without Node. Do not edit the recording to fix a mismatch.

Run `crates/felan-tui/cases/record-mounts.mjs` in the same isolated Node environment to record `cases/mounts.json`. The script drives the original preference store, supplies canned responses to the remote command, submits Prewalk feedback, and renders a PNG tool result with and without a terminal image protocol. Pass an output path to keep the checked-in file unchanged. `cargo test -p felan-tui` replays the cases without Node.

To record `cases/capabilities.jsonl`, use the same isolated Node environment and run `crates/felan-tui/cases/record-capabilities.mjs`. The script runs Pi's detector with fixture terminal variables and a stub tmux result. It never runs tmux. Pass an output path to keep the checked-in file unchanged. Run `cargo test -p felan-tui terminal_startup_capabilities_match_pi` from the repository root to replay the cases without Node.

Run `crates/felan-tui/cases/record-thinking-models.mjs` in the same Node environment. The recorder passes canned `/models` and `/props` replies to Pi's llama.cpp provider. It does not open a socket. The tmux scenarios load the recorded thinking maps into the scripted provider, so they check the terminal client without running llama.cpp.

## Check

Run these from the repository root:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/v2 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui -p felan-cli --check
cargo-clippy clippy -p felan-tui -p felan-cli --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui -p felan-cli
/opt/homebrew/bin/cargo build --release -p felan-cli
```

For the end-to-end check, follow [the tmux comparison README](../../migration/tools/tui-compare/README.md). Check for an active comparison and the fixed fixture directories before each run. Set `FELAN_TUI_RUST_CLIENT` to the release `felan` and `FELAN_TUI_RUST_DAEMON` to an isolated release daemon. Run with `--clients ts,rust`. Use `--pair ts,ts` to test the Rust client with the TypeScript daemon and `--pair ts,rust` to test with the Rust daemon. Each run captures the original TypeScript screen again.

Record the startup warning, effective bindings, thinking options and provider login method with the command below. It opens the login method picker and cancels without starting OAuth. Run it twice before comparing the Rust client. Change `--clients ts,ts` to `--clients ts,rust` for the Rust client comparison.

```sh
node --import ./crates/felan-tui/cases/terminal-scenarios.mjs \
  migration/tools/tui-compare/run.mjs --clients ts,ts --pair ts,ts \
  --scenario legacy-keybindings-trailing-comma --scenario legacy-keybindings-array \
  --scenario template-thinking-options --scenario provider-oauth-method-label
```

The Prewalk scenarios use `--host-config migration/session-cases/tui/host.k4.json` and `--scenario prewalk-review-approve --scenario prewalk-review-feedback --scenario prewalk-review-cancel`. The runner captures the entry and review panels and waits for each decision to reach the transcript. Use `--clients ts,ts --pair ts,ts` twice before checking the Rust client. Set `FELAN_TUI_RUST_DAEMON=self` with `--clients ts,rust --pair ts,rust` to use the daemon in the Rust release binary. The tmux fixture does not test terminal image drawing or remote pairing.

The queue and shortcut scenarios use the default M1 host. Run this from the worktree root to record both TypeScript panes. Repeat it once to check that the original reproduces the same screens.

```sh
node migration/tools/tui-compare/run.mjs --clients ts,ts --pair ts,ts \
  --scenario v8-dequeue --scenario v8-interrupt-queue --scenario v8-follow-up \
  --scenario v8-queued-submit --scenario v8-thinking-toggle
```

The runner writes each checkpoint's ANSI bytes, text and comparison result to its reported artifact directory. Keep the scenarios as the recording recipe. For the Rust comparison, set `FELAN_TUI_RUST_CLIENT` to the release `felan` and change `--clients ts,ts` to `--clients ts,rust`. Start with `--pair ts,ts` so both clients use the original daemon. Set `FELAN_TUI_RUST_DAEMON=self` and use `--pair ts,rust` to check the unified Rust binary. The format, lint and test commands above also apply to these changes.

The tmux runner captures pane text, not the terminal title, color query replies or Herdr reports. It does not configure a daemon build mismatch. The Rust tests check the title, late color callback, mismatch and restart text, and Herdr state decision without starting a client or daemon.

For idle CPU, terminal writes during a stream, and the startup and tool workloads, follow [the client performance README](../../migration/tools/client-perf/README.md). Check the process list before starting either comparison. Run them one at a time.

## Voice

`/voice` starts a call focused on the attached session. `/voice stop` connects only to an existing owner. `/voice setup` selects a model, voice, language, standalone shortcut and update timing. Constructing the adapter does not connect to an owner or intercept keys. Terminal cleanup closes its connection without ending an independent call.

The standalone terminal uses the existing input parser, screen driver and client themes. It forwards focus reports before view input, ignores key repeats, tracks a held shortcut through settings changes, and releases it before terminal cleanup. The main terminal draws a dim voice status line above its footer only when that status is nonempty. Inline dialogs reserve its height.

Record the offline original cases from the repository root with Node 22.23.4. These scripts use the built `original/` checkout and isolated temporary directories. They do not open audio devices or contact a service.

```sh
node crates/felan-tui/tests/voice-view-record.mjs
node crates/felan-tui/tests/voice-input-record.mjs
node crates/felan-tui/tests/terminal-voice-record.mjs
```

Rust replays the rendered lines, input commands and all 83 recorded terminal-voice cases without Node. `original_complete_terminal_writes` also compares every write of all 28 standalone-terminal scripts, including theme escapes, focus reporting, redraws and exit. It forces draws at the same startup and status-update barriers as the original recorder. It runs through the production input driver and does not wait for a draw timer. Both recorder and replay use a synthetic raw terminal whose startup, shutdown and cursor methods are no-ops. These recordings do not check raw PTY negotiation.

The ten setup replays use real dialogs with scripted keys and a mock request transport. They compare dialog titles, choice order, defaults, retry input, configuration requests, notices, status and cleanup. The setup recordings use Linux. On macOS, the shortcut replay retains the native Right Option choice and checks the recorded function-key choices without the Linux default label.

Check that the original still reproduces both recordings without replacing them:

```sh
node crates/felan-tui/tests/voice-input-record.mjs --check
node crates/felan-tui/tests/terminal-voice-record.mjs --check
```

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo8b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo
cargo-fmt fmt -p felan-tui -- --check
cargo-clippy clippy --locked -p felan-tui --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-tui --no-fail-fast --test-threads 2
/opt/homebrew/bin/cargo build --locked --release -p felan-cli -p felan-daemon-bin
export FELAN_COMPARE_SLOT=7 FELAN_TUI_RUST_CLIENT=/tmp/felan-rust-target/vo8b/release/felan FELAN_TUI_RUST_DAEMON=/tmp/felan-rust-target/vo8b/release/felan-daemon
node migration/tools/tui-compare/run.mjs --clients ts,rust --pair ts,ts --scenario v21-voice-setup-without-login
node migration/tools/tui-compare/run.mjs --clients ts,rust --pair ts,rust --scenario v21-voice-setup-without-login
```

That scenario opens and cancels setup without a speech-service login. It never starts an owner. Check `/bin/ps` after each run before removing its fixture artifacts.
