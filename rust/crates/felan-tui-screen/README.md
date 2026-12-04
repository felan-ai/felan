# Felan TUI screen

This crate ports the pi-tui 1.7.0 main screen. `Tui` owns components, focus and overlays. `MainScreen` compares prepared lines and writes changes. `MainScreenState` captures the previous lines and terminal position for a screen mode transition without copying the line text. The alternate screen, its mouse gesture handling, search and wheel acceleration are not part of this crate yet.

## Record

Run this from `rust/` with Node.js 22.23.4 and the installed pi-tui 1.7.0 files. The script runs the original against a fake terminal. It runs queued render callbacks only when a case flushes them. It does not open a terminal, start a daemon or start a Felan client.

```sh
scratch=$(mktemp -d /tmp/felan-screen-record.XXXXXX)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/home" "$scratch/agent"
HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" TMPDIR="$scratch" \
  node crates/felan-tui-screen/cases/record.mjs
```

The script writes `screen.jsonl` and `protocol.jsonl` beside itself. Change the script and rerun Node when adding a case. Do not edit the recorded values. Each step stores its own writes and component events, so the test reports each affected step and its operation.

## Check

Run these from `rust/`:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/u6 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-screen --check
cargo-clippy clippy -p felan-tui-screen --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui-screen -- --nocapture
/opt/homebrew/bin/cargo build -p felan-tui-screen --example raw
```

For a Unix raw-mode check, use a fresh `/tmp` directory for `scratch`. Set `HOME` and `FELAN_AGENT_DIR` to subdirectories and `TMPDIR` to `scratch`. Open a private shell with `tmux -S "$scratch/tmux.sock" -f /dev/null new-session`. Run `stty -g > "$TMPDIR/before"`, then run `$CARGO_TARGET_DIR/debug/examples/raw`. Press `q` without Enter to exit. Run `stty -g > "$TMPDIR/after"` and compare the two files with `cmp`. Exit the private tmux shell and remove its scratch directory. The example uses no daemon.

## Use the runtime

- Use `Tui::new(terminal, options)` with any `Terminal` implementation. Use `ProcessTerminal::new()` and `UnixInput::open()` on Unix. The reader opens the same terminal as stdin without changing the shell's nonblocking flag.
- Use `Tui::host()` when a component needs a `TuiHostHandle`. It schedules a frame without borrowing the TUI. Share `Tui::terminal_images()` with image widgets. Supply image and Termux capabilities in `TuiOptions`.
- Use `start`, `feed_input`, `resize`, `flush_render` and `stop` to drive a synchronous test. If needed, service the terminal and color query deadlines explicitly. `render_now` bypasses the scheduler.
- Use `run_local` with `drive` or `drive_unix` for async use. `drive_unix` listens for SIGWINCH. The application and components stay on one thread. Do not hold a `RefCell` borrow of the TUI across an `await`. Handlers that run while TUI is borrowed can use the host handle or signal the app to act after the callback returns.
- Use `set_component_containment` if focus or mouse routing needs to find nested children. `ComponentHandle` does not expose a child list. Use `dispatch_mouse_to_overlay` to distinguish a miss from an overlay that consumes the hit without forwarding it. The main screen does not enable mouse tracking or parse mouse escapes.
- `take_program_resume_token` removes the token from the supplied environment map. Apply that filtered map to every child environment with `env_clear().envs(...)`. The crate does not mutate the process environment.
