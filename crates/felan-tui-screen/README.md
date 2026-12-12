# Felan TUI screen

This crate ports the pi-tui 1.10.0 main and alternate screens. `Tui` owns components, focus and overlays for both modes. `MainScreen` writes changes to the main screen and reuses prepared rows that remain above the viewport. The alternate screen uses the layout frame from `felan-tui-widgets` and writes only changed rows, except when an image placement needs a redraw. View-only requests reuse component output. Both modes share line text with the components and the previous frame.

## Record

Run this from the repository root with Node.js 22.23.4 and the installed pi-tui 1.10.0 files. The script runs the original against a fake terminal. It records each write and the component events for each step. The alternate-screen cases use a controlled clock for wheel events, flash expiry, scrollbar expiry and selection autoscroll. The script does not open a terminal, start a daemon or start a Felan client.

```sh
scratch=$(mktemp -d /tmp/felan-screen-record.XXXXXX)
trap 'rm -rf "$scratch"' EXIT
node_path=$(command -v node)
mkdir -p "$scratch/home" "$scratch/agent" "$scratch/bin"
for app in claude agy; do
  printf '#!/bin/sh\nexit 127\n' > "$scratch/bin/$app"
  chmod +x "$scratch/bin/$app"
done
env -i HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" TMPDIR="$scratch" \
  FELAN_DEPENDENCY_INSTALLS=deny PATH="$scratch/bin" \
  "$node_path" crates/felan-tui-screen/cases/record.mjs
```

The script writes `screen.jsonl`, `protocol.jsonl`, `alternate.jsonl`, `wheel.jsonl` and `search.jsonl` beside itself. Pass `--alternate-only` to write the last three files only. Edit the scenario scripts and rerun Node to add a case. Do not edit the recorded values.

## Check

Run these from the repository root:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/screen-check CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
cargo-fmt fmt -p felan-tui-screen --check
cargo-clippy clippy --locked -p felan-tui-screen --all-targets -- -D warnings
/opt/homebrew/bin/cargo test --locked -p felan-tui-screen -- --nocapture
/opt/homebrew/bin/cargo build --locked -p felan-tui-screen --example alternate
```

The test `edited_tail_does_not_prepare_unchanged_scrollback` prints how many text rows it prepares during 200 frames of a 5,000-row transcript. It checks that editing the tail never prepares a row above the viewport again.

For the Unix terminal check, make a fresh `/tmp` directory named by `$scratch`. Create `home` and `agent` subdirectories and export `HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" TMPDIR="$scratch"`. Start a private tmux shell with `tmux -S "$scratch/tmux.sock" -f /dev/null new-session`. Run `stty -g > "$TMPDIR/before"`, then run `$CARGO_TARGET_DIR/debug/examples/alternate`. The last transcript row should be 48. Press Page Up, then Page Down. Press `q` to return to the original screen and run `stty -g > "$TMPDIR/after"`. Use `cmp` to check the terminal modes. Exit the shell and remove its scratch directory. The example uses no daemon.

## Use the runtime

- Use `Tui::new(terminal, options)` for the main screen or `Tui::new_alternate(terminal, options, alt_options)` for the alternate screen. Both use `ProcessTerminal::new()`, `UnixInput::open()` and `drive_unix` on Unix. The reader opens the same terminal as stdin without changing the shell's nonblocking flag.
- Use `Tui::host()` when a component needs a `TuiHostHandle`. It schedules a frame without borrowing the TUI. Share `Tui::terminal_images()` with image widgets. Supply image and Termux capabilities in `TuiOptions` for the main screen. For the alternate screen, pass known terminal capabilities in `AltScreenOptions` or use the environment defaults.
- Use `set_layout_root` with a `LayoutComponent` for an explicit alternate-screen layout. A growing, primary `ScrollView` with `ScrollFollow::End` keeps the transcript above fixed-height entries in a `VStack`. Without a layout root, the alternate screen scrolls the children added with `add_child`. A content change needs `request_render`. A scroll position change can use `request_view_render` and reuse prior component output.
- Use `start`, `feed_input`, `resize`, `flush_render` and `stop` to drive a synchronous test. Use `handle_terminal_input_at`, `flash_at` and `flush_render_at` to supply a test clock. Service `next_viewport_deadline`, the terminal deadline and the color query deadline explicitly when not using the driver. `render_now` bypasses the scheduler.
- Use `run_local` with `drive` or `drive_unix` for async use. The drivers merge pending render requests and space ordinary frames at least 16 ms apart. Input and forced renders can preempt the timer. The drivers service the viewport timers and `drive_unix` listens for SIGWINCH. The application and components stay on one thread. Do not hold a `RefCell` borrow of the TUI across an `await`. Handlers that run while TUI is borrowed can use the host handle or signal the app to act after the callback returns.
- Use `drive_unix_with_prepare` if the application builds its view from pending updates. Its callback runs once before each requested frame, outside the mutable borrow of `Tui`.
- Use `stop(true)` before suspending and `start()` after resuming. `stop(true)` leaves the main screen intact. `stop(false)` writes the alternate-screen document to the main screen after leaving the alternate screen. The host chooses how to handle job-control signals and can call `dispatch_suspend_signal` to invoke its registered callback.
- The alternate screen parses SGR mouse events and legacy wheel sequences after input framing. The main screen does not enable mouse tracking or parse mouse escapes. Use `set_component_containment` if focus or mouse routing needs to find children inside an opaque component. Use `dispatch_mouse_to_overlay` to distinguish a miss from an overlay that consumes the hit without forwarding it.
- The default selection copy path writes OSC 52. `AltScreenOptions::copy_selection` accepts a synchronous clipboard callback that should return without waiting on I/O. The optional `open_url` callback receives the OSC 8 link text. The host decides which URLs it can open.
- `take_program_resume_token` removes the token from the supplied environment map. Apply that filtered map to every child environment with `env_clear().envs(...)`. The crate does not mutate the process environment.
