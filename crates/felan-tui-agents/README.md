# Agent navigator

This crate ports the navigator and the editor's active agent rail. The navigator shows execution status, usage and the selected transcript. It preserves catalog order, including descendants. The TypeScript navigator does not add a root row, indent descendants or fold branches. Closing the overlay returns to the root transcript.

## Integrate

- Wrap the main `Editor` with `AgentRailEditor`. Configure the wrapped editor through `editor_mut()`. Give the wrapper the current execution catalog with `set_records` and each running child's activity with `set_activity`. If `render_rail_in_editor` is false, mount a separate component that calls `render_rail`. Use `rail_len()` to budget other panels and `is_rail_focused()` before intercepting the interrupt key in the application. Queue the open callback until the editor input handler returns.
- Register `/agents` and `AGENT_NAVIGATOR_SHORTCUT` in the application. Mount `AgentNavigator` as a capturing overlay with `navigator_overlay_options()`. Set the shared application keybindings globally through `felan_tui_input::set_keybindings` so `Editor`, `Input` and the navigator use the same bindings.
- Queue `NavigatorEvent`s and handle them after terminal input or rendering returns. `Select(Some(id))` tells the controller which child transcript to provide. `Select(None)` releases the selection. If Escape is intercepted ahead of component dispatch, call `close()` only when this overlay has focus. On close or session teardown, remove the overlay and call `dispose()`.
- Call `set_records` when the catalog changes. Keep `Execution` and `AgentViewTranscript` values shared and pass the same `Rc` when unchanged. Call `set_activity` for changes to a row's activity, `set_transcript` for selected-child projections or loading states and `set_status` for host notices. The navigator ignores transcripts for a child that is no longer selected. Use the same `AgentTranscript` tool renderer dispatch used by the root view. Pass image or message renderers through `setup_transcript` if needed.
- Route `Control` events to the controller's steer or cancel operation. Apply authoritative catalog changes before calling `complete_control` with the matching token and the error message, if any. The component owns the draft and allows one pending operation. The controller owns remote errors, subscriptions and child attach, history and detach operations.
- `Clock` returns Unix milliseconds. The caller can request a repaint to advance durations in the absence of updates. The crate does not start timers or refresh the catalog to measure time. Invalidate the overlay when changing themes outside the normal close and reopen path.

## Record

The reference-derived cases retain execution and session IDs, root and parent IDs, creation and completion timestamps, working directories and the resulting rendered lines from the recording run. These values come from the checked-in session references, not the current recorder run. Regenerate this recording when those references change. An unchanged reference corpus reproduces byte for byte.

Run this from the repository root with Node.js 22.23.4 and the existing TypeScript build. The recorder imports the real navigator, creates a pi-tui alternate screen with a fake terminal and reads checked-in reference frames. It does not start a client, daemon or terminal. The test scripts use a fixed clock, controlled replies and no waits.

```sh
scratch=$(mktemp -d /tmp/felan-v2b-record.XXXXXX)
trap 'rm -rf "$scratch"' EXIT
mkdir "$scratch/home" "$scratch/agent"
env -i PATH="$PATH" HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" \
  PI_CODING_AGENT_DIR="$scratch/agent" TMPDIR="$scratch" PI_HYPERLINKS=0 \
  FORCE_COLOR=1 LANG=en_US.UTF-8 TERM=xterm-256color SSH_CONNECTION=fixture \
  node crates/felan-tui-agents/cases/record.mjs
```

`cases/navigator.jsonl` includes component lines, terminal writes and the final control, selection and close events for each run. Each script runs at widths 40, 80 and 120 with both themes in 256-color mode. The per-script string table stores repeated lines and writes once. Edit the script, not its recording, to add coverage.

## Check

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/v2b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-agents --check
cargo-clippy clippy -p felan-tui-agents --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui-agents -- --nocapture
```

Tests replay all steps without Node. Set `FELAN_AGENTS_CASE` to a script name prefix to narrow the replay. The test compares complete lines and terminal writes first. For the two cases below it checks the exact steps that differ and checks that every changed component line is inside the transcript. The final events must match in every case.

- `reference-k4/execution-cancel-tree` includes an `ask_user` tool in the child transcript. The TypeScript caller supplies the form's tool renderer. This crate uses the view crate's fallback in replay because it does not depend on the forms crate. That changes the tool block, transcript scroll position and resulting terminal writes. The application supplies the forms renderer through `tool_presentation`.
- `scroll-and-follow-shared-timestamp` has a streamed and a completed assistant message with the same timestamp, provider and model. The TypeScript view replaces the completed text with the stream. The Rust view retains both. The companion `scroll-and-follow` script uses distinct timestamps and matches through all scroll, resize and update steps.
