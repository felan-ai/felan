# Felan TUI forms

The ask-user component renders one question or a wizard. The generic driver uses one selector for a short plain-text form with actions and no fields. Repeated action labels get numbers. Longer forms and forms with Markdown or fields still use the scrollable reader. Neither component starts a daemon or waits for input on the terminal thread.

## Record

Run this from the repository root with Node.js 22.23.4 and the already built TypeScript packages.

```sh
scratch=$(mktemp -d /tmp/felan-v1b-record.XXXXXX)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/home" "$scratch/agent"
env -i PATH="$PATH" HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" \
  PI_CODING_AGENT_DIR="$scratch/agent" TMPDIR="$scratch" PI_HYPERLINKS=0 \
  FORCE_COLOR=1 LANG=en_US.UTF-8 node crates/felan-tui-forms/cases/record.mjs
```

The script uses the original `TuiDialogs`, `createPresentationUi` and pi-tui main screen with a fake terminal. It measures the custom component at widths 40, 80 and 120 rather than taking terminal screenshots. It records inline and overlay layouts, focus and hide changes, the answer, and wizard progress. The timeout case advances Node's test clock. Two cases read actual forms from the `s04` and `execution-steer` server frames. The script does not open a terminal, start a daemon or connect to a service.

Pass `--decisions` to record only `cases/decisions.jsonl`. It covers one-selector decisions at the same widths and records Chrome consent using the original form with a stub port.

The Rust replay compares raw custom component lines, including ANSI and cursor markers. For `select`, `input` and `editor`, the original key script drives the TypeScript dialogs and records each dialog call, its result and the original dialog lines in `hostRenders`. Rust verifies the calls and feeds those results into the driver. This crate does not compare the lines of the dialog components owned by the application. The transcript test reads the existing `execution-steer/final` recording directly. Edit the script to cover a new case rather than editing the recordings by hand.

The form replay also reads `cases/hyperlinks.jsonl`. To record it, follow [Record Markdown links](../felan-tui-view/README.md#record-markdown-links) and run `crates/felan-tui-forms/cases/record-hyperlinks.mjs`. Mount the form with the current `TerminalImagesHandle` in `FormEnvironment.terminal_images`.

## Check

Run these from the repository root. The tests do not need Node.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/v1b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-forms --check
cargo-clippy clippy -p felan-tui-forms --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui-forms -- --nocapture
```

Set `FELAN_FORMS_CASE` to a script name prefix to narrow the form replay.

## Browser consent in tmux

Run the four consent cases from the repository root with Node.js 22.23.4 and tmux. Use the `FELAN_TUI_RUST_CLIENT` environment variable to give the runner an absolute path to the release `felan` executable. Run one comparison at a time.

```sh
consent() {
  node migration/tools/tui-compare/run.mjs \
    --host-config migration/session-cases/tui/host.k4.json \
    --scenario v10-browser-deny --scenario v10-browser-dismiss \
    --scenario v10-browser-cancel-action --scenario v10-browser-scroll --keep "$@"
}
consent --pair ts,ts
consent --pair ts,ts
consent --clients ts,rust --pair ts,ts
FELAN_TUI_RUST_DAEMON=self consent --clients ts,rust --pair ts,rust
```

Each run prints the directory containing the text and ANSI panes. The `.a` files are the TypeScript reference. The `.b` files are the second client. `v10-browser-deny` captures the selector at 76 and 120 columns, then checks the arrow keys and the filter before selecting Deny. The cases use the full tool display so the transcript shows the actual `cancelled` result without comparing elapsed wall time. They never accept Chrome access. The fixture also disables Chrome discovery.

Set `FELAN_TUI_BROWSER_PAGE_KEYS=1` to also record the page keys in `v10-browser-scroll`. Those two checkpoints differ on the alternate screen because the original sends the keys to the transcript instead of the reader. `generic_reader_pages_on_the_alternate_screen` checks the Rust reader against the original's main-screen component recording, where it receives both keys.

## Use from the application

- Implement `FormHost::custom`, `select`, `input`, `editor` and `notify` on the dialog host. Its futures are `Send` so `felan-client` can use the driver. Send requests to the terminal thread if it owns non-`Send` components. Do not retain a TUI borrow while a dialog is open.
- Call `CustomDialog::mount` on the terminal thread. Give `FormEnvironment` the TUI host handle, current theme, the same keybindings installed for the editor, the application version and the terminal hyperlink setting.
- Use the returned overlay options if present. Otherwise mount inline or use the application's default overlay if inline is unavailable. Focus the component. When there is an `OverlayToggle`, offer it input before the component. If it returns a change, consume the key, update the overlay handle, and show its optional notice at the `Info` level. Keep the listener active when the overlay is hidden.
- Wait on `DialogResult::wait(signal)` for the callback, deadline or cancellation. Run unmount and listener cleanup on the terminal thread if the wait completes, the operation cancels or the caller drops the future. Return `None` when custom dialogs are unavailable, so the ask-user presenter can use ordinary dialogs instead.
- Use `present_ask_user_form` for form interactions. It uses the ask-user codec when the hint and field layout match and otherwise calls `felan_client::ui::present_ui_form`. Apply the outer interaction's deadline and validation. Use `create_tui_ask_user_presenter` for a typed ask-user request, such as a multiple-choice select. Use `create_generic_tui_driver` for other presentation elements.
- Prepend `ask_user_tool_presentation` to the transcript's tool dispatch, before `terminal_tool_presentation`.
