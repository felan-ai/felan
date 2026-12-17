# Felan TUI view

This crate renders Felan's terminal theme, tool activity and transcripts. It owns no running session, terminal, preferences store or dialog. The caller supplies the theme, keybindings and terminal capabilities, delivers projections or events, and mounts the resulting components.

## Record

Reference-derived inputs retain generated interaction, run, message and entry IDs, session and root IDs, timestamps and temporary working directories; the transcript's expected messages retain the corresponding timestamps and working directory. These values come from the checked-in session references, not the current recorder run. Regenerate the activity and transcript recordings when those references change. An unchanged reference corpus reproduces byte for byte.

Run this from the repository root with Node.js 22.23.4 and the existing built TypeScript packages. The scripts do not start a client, daemon or terminal. They use a temporary home and agent directory and read only the checked-in session references. Run the scripts in order because the presenter recorder uses the hint inventory collected by the transcript recorder.

```sh
scratch=$(mktemp -d /tmp/felan-v1-record.XXXXXX)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/home" "$scratch/agent"
for name in theme activity transcript presenters; do
  env -i PATH="$PATH" HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" \
    PI_CODING_AGENT_DIR="$scratch/agent" TMPDIR="$scratch" PI_HYPERLINKS=0 \
    FORCE_COLOR=1 LANG=en_US.UTF-8 node "crates/felan-tui-view/cases/record-$name.mjs"
done
```

The theme recorder also copies the bundled theme JSON and extracts the rule table from Pi's system theme. Both activity and transcript recorders read the server frames under `migration/session-cases/reference*` through the TypeScript reducer. Activity replay checks the original state after each input. A frame without an activity change refers to the previous state. Render recordings cover widths 40, 80 and 120, both Felan themes and both Pi terminal color modes. The Rust tests read the fixtures without Node. Change a recorder to add a case; do not edit the recorded output by hand.

## Record Markdown links

The link recorders run the original components against a stub terminal. They set Pi's hyperlink capability for each frame and invalidate the original component before reading its lines. The Rust replay changes the capability on the mounted component's handle without an explicit invalidate. Fusion uses bare URL and email autolinks because the presentation protocol rejects angle-bracket autolinks and explicit `mailto:` destinations in documents.

From the repository root, with Node.js 22.23.4 and the existing TypeScript build:

```sh
(
  scratch=$(mktemp -d /tmp/felan-links.XXXXXX) || exit 1
  trap 'rmdir "$scratch/agent" "$scratch/home" "$scratch"' EXIT
  mkdir "$scratch/home" "$scratch/agent" || exit 1
  for crate in view panels forms; do
    env -i PATH="$PATH" HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" \
      PI_CODING_AGENT_DIR="$scratch/agent" TMPDIR="$scratch" FORCE_COLOR=1 \
      LANG=en_US.UTF-8 node "crates/felan-tui-$crate/cases/record-hyperlinks.mjs" || exit 1
  done
)
```

Each recorder writes only its crate's `cases/hyperlinks.jsonl`. Pass an output path to compare a fresh recording without replacing the checked-in file. The ordinary crate tests replay the cases.

## Check

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/v1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-view --check
cargo-clippy clippy -p felan-tui-view --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui-view -- --nocapture
```

`reference-k4/execution-steer/final` records the original `ask_user` tool renderer. This crate has only the generic fallback for that tool. The replay verifies that the transcript before and after the differing block matches in all 24 outputs. It fails if the mismatch moves outside that block. The forms crate supplies the real renderer through `AgentToolPresentation`.

## Use from the application

- Construct `theme::config::ClientThemes` with the saved theme, override, appearance and color mode. Pass it already checked theme files with `load_files`. The application owns directory and file safety checks, settings load and save, and terminal capability detection. Use `Theme::terminal_write` to apply the canvas to direct terminal writes and reset with `\x1b[0m` when stopping the terminal.
- Share `Rc<Theme>` through a `ThemeSource` callback. Use `client_markdown_theme` and `client_select_list_theme` to build the styles used in widgets. Invalidate components after the caller changes keybindings or option-dependent styles.
- Keep a `TranscriptProjector` per attachment. Pass the snapshot, the loaded history, settings, notes and prompt echoes to `project`, then give the result to `AgentTranscript::show_projection`. The application owns the client subscription. Give the transcript the shared `ImageContext` only when terminal images are available. The transcript uses the context's transcoder rather than starting an image worker.
- Use `ToolActivityState` for original-style message and tool events, snapshots, and tool projections. Supply milliseconds since the epoch for events without timestamps. `ToolActivityGroupComponent` reads a shared state and caches lines by group revision and width.
- `renderers::tools::terminal_tool_presentation` supplies the built-in call renderers in this crate. Prepend the forms crate's `ask_user` dispatch. Use `AgentTranscript::set_message_presentation` for process completion messages. This crate lists but does not draw the full process panel.
- Use `client::presenters::prepare_interaction` and `InteractionDialog::finish` around the application's dialog or form. This crate validates the answer and returns cancellation, but it does not wait on a dialog or a cancellation token.
- Use `presenters::terminal_hint` to dispatch versioned hints. `UiHintRenderers` registers handlers, and `ActivePresentation` retains the last update for an open dialog. The application owns the active dialog and its lifetime.
- The panels crate owns `powerline/`, `insights/`, `savings/`, `tasks/`, `prewalk/`, `processes/` and `prompt-history/`. It can use `powerline_inputs`, `panel_actions`, `prepare_prewalk`, `prewalk_answer` and `PromptHistoryPages` to connect its displays. The terminal application owns opening and closing panels and navigators.

## Limits

The Rust view takes projections, not a local Pi `AgentSession`. Rust keeps time, terminal styling and rendering callbacks explicit instead of using Pi's global objects and JavaScript proxy wrappers. The Mermaid callback is optional, so a client without a Mermaid renderer displays the source fence as Markdown code. The built-in transcript tool fallback can only reproduce valid UTF-8. If an original UTF-16 cut splits a surrogate pair, the port displays U+FFFD. Rust uses RFC 3339 when a tool timestamp is a string, ICU4X for sentence boundaries and collation, and comma-separated token counts for the recorded `en-US` locale.
