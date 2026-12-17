# Felan TUI dialogs

This crate owns the dialog lifetime, keybinding definitions, command help, theme picker, settings menu, setup dialogs, session picker and tree picker. It does not own the terminal application, settings files, daemon requests, browser links or the clipboard.

## Record

Run this from the repository root with Node.js 22.23.4 and the existing built TypeScript packages linked to pi-tui 1.10.0. The recorder imports the original components. It sends raw keys through pi-tui with a scripted terminal and captures the mounted component lines after each step, before terminal compositing. Both Felan themes run at widths 40, 80 and 120. The recorder drives the timeout and loader callbacks itself and fixes the clock and time zone. The session and tree cases use generated data and results from `migration/session-cases/reference*`.

```sh
scratch=$(mktemp -d /tmp/felan-v2a-record.XXXXXX)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/home" "$scratch/agent"
env -i PATH="$PATH" HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" \
  PI_CODING_AGENT_DIR="$scratch/agent" TMPDIR="$scratch" PI_HYPERLINKS=0 \
  FORCE_COLOR=1 LANG=en_US.UTF-8 TZ=UTC node crates/felan-tui-dialogs/cases/record.mjs
```

Pass a copy of the previous `inputs.json` as the first argument to keep the session and tree fixtures unchanged while re-recording the UI.

Without that argument, the recorder reads the current checked-in session references. Regenerate its inputs and recordings when those references change. Their IDs, paths and timestamps stay fixed across recorder runs with an unchanged reference corpus.

The recorder does not run a Felan process or connect to a daemon. The URLs, masked values and clipboard contents in the cases are fixtures. Edit `cases/scenarios.mjs` and rerun the recorder to add a case. Do not edit the recordings by hand.

## Check

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/v2a CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-dialogs --check
cargo-clippy clippy -p felan-tui-dialogs --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui-dialogs -- --nocapture
```

Rust replays the recordings without Node. Set `FELAN_DIALOG_CASE` to a scenario name prefix to narrow the UI replay. The `tree-search-utf16` scenario keeps the original unpaired UTF-16 unit and the bytes Node emits for that line. The replay counts the raw line mismatch and checks the emitted UTF-8 separately.

## Use from the application

- Create `TuiDialogs` with a shared theme function. `set_inline` installs an application mount function that returns an unmount function. Without it, or if an overlay is visible, the crate opens an overlay.
- Use `TuiDialogHost` for select, input and confirm. Use `TuiDialogs` for editor, settings and custom components. A result callback receives the answer, cancellation, or error. `DialogFinish` can be called from a component without borrowing the application or the screen.
- Run `reconcile` after input dispatch and before rendering. Also run it after a task calls `DialogFinish` outside input dispatch. It removes the component before it calls the result callback. Callbacks that need the application can send a message to its event loop.
- Read `take_timers` after opens, closes and dispatch. Schedule `DialogTimer::Start` and clear `DialogTimer::Cancel`. Call `timeout` on expiry, and call `cancel` if the dialog's abort source fires. Pass the initial abort state when opening a dialog. Call `dispose` before stopping the screen. `subscribe` reports the secret-input state.
- Use `begin_custom` for a component that is not immediately available. Later call `mount_custom` or `fail_custom`. Rust components can release resources in `Drop`. Use `CustomOptions::on_dispose` for cleanup that must run even when the application retains a component handle.
- Parse only the keybindings object with `parse_client_keybindings`. Install the result of `create_client_keybindings` as the shared pi-tui manager. Reload via `set_user_bindings` and read the effective bindings via `get_resolved_bindings`. Preferences and their store belong to the application.
- Build `CommandHelp` with `command_help`. Give `ThemePicker` and `SettingsMenu` the terminal appearance, preview and save callbacks. A settings save must invoke `SettingsSaved` once, with the saved value or an error. When saving asynchronously, deliver the completion on the TUI thread.
- Use `TerminalSetupUi` for the provider picker, login, checklist and progress dialog. Use `TuiDialogs` for the generic setup prompts. Drive the progress spinner via `ProgressDialog::timer` and `tick`. The app starts jobs and opens links.
- Use `pick_session` with the first page. Feed later pages through `SessionPicker::add_page` and call `finish_pages` on completion or error. Stop fetching when the picker closes. Handle resume, rename and delete in the application.
- Use `pick_tree_entry` to open a tree. Supply the live viewport height for the navigators, the current time, and the tree's local-date converter and clipboard callback. Apply selected entries, labels and the saved `TreeViewState` in the application.
