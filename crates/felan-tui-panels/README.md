# Felan TUI panels

These components render ANSI lines. The application opens and closes panels, schedules redraws, runs searches, and sends actions. The components do not run a client or a daemon.

## Check the port

From the repository root:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/v1c
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-panels --check
cargo-clippy clippy -p felan-tui-panels --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui-panels
```

The tests do not need Node. To print the case and frame counts for each panel, add `-- --nocapture` to `cargo test`.

The plan review test reads `cases/hyperlinks.jsonl`. To record it, follow [Record Markdown links](../felan-tui-view/README.md#record-markdown-links) and run `crates/felan-tui-panels/cases/record-hyperlinks.mjs`. Pass the current `TerminalImagesHandle` to `PlanReview::with_terminal_images` when mounting the view.

## Record the TypeScript output

Use Node.js 22.23.4 and the existing `apps/felan/dist`. The recorder reads the session references and calls the built panel classes with a terminal stub. It does not start a client or a daemon. The clock and locale are fixed. From the repository root:

```sh
(
  scratch=$(mktemp -d /tmp/felan-v1c-node.XXXXXX) || exit 1
  trap 'rm -rf "$scratch"' EXIT
  mkdir "$scratch/home" "$scratch/agent" "$scratch/tmp" || exit 1
  HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" TMPDIR="$scratch/tmp" \
    LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 node crates/felan-tui-panels/cases/record.mjs
)
```

The optional argument is an output path. By default the script writes `cases/panels.jsonl`. Within each case, a frame stores indexes into a pool of original ANSI lines. Replay compares the expanded lines and action results in order, without stripping ANSI or normalizing JSON.

Reference-derived inputs retain generated element and session IDs, temporary working and project paths, timestamps and durations, which can also change the rendered line pool. These values come from the checked-in session references, not the current recorder run. An unchanged reference corpus reproduces byte for byte. After regenerating `cases/panels.jsonl`, run `node crates/felan-tui-panels/tests/navigation/record.mjs` to update the navigation cases that read it.

## Use from the application

- Call `felan_tui_view::client::powerline_presenter::powerline_inputs` when the attachment changes. Build `powerline::Config` with the ordered `lines` value and the chosen `Display`. Call `PowerlineFooter::update` with `None` when no footer data is available. The caller owns the revision. Change it when the data, settings, theme, extra rows or displayed subscription countdown change. Use `render_powerline` for pre-rendered segments.
- Build `TasksPanel::from_element` with the validated view or document. Keep `TasksNavigation` across presentations of the same element. `TasksPanel::local` takes a task snapshot through `update_local`. The caller supplies loading state and the refresh message and handles any local refresh or detail request.
- Build `ProcessesPanel::from_element` with the saved `ProcessNavigation`. Call `update_element` for a new revision of the same open element. The `local` constructor uses a process view request and emits the corresponding process view action. Supply the timestamp and update it with `set_now` on normal redraws. Install `processes::completion_presentation()` with `AgentTranscript::set_message_presentation`.
- For tasks, processes and prompt history, `ActionSink` receives an action ID and optional item ID. A missing action ID opens the generic action menu. Filter named actions against the current element before closing or sending an action. `panel_actions::element_action` and `checked_action` build requests. The caller collects any required action fields.
- Build `PlanReview` with a `TuiHostHandle`, theme, shared keybindings and plan text. The application chooses the full-size overlay, uses `prepare_prewalk` to read the form and `prewalk_answer` to validate and build the answer, and passes feedback validation to the component. Use the same keybindings manager for the embedded editor. Cancel and dispose the component when the interaction ends.
- Build `PromptHistoryPicker` with `PromptOptions` and the saved `PromptNavigation`. Schedule the newest `SearchRequest` after its `delay_ms`. For local searches, call `start_search` after opening and pass results back with `update_search` and the request generation. When handling a document, use `felan_tui_view::renderers::prompt_history::PromptHistoryPages` to collect pages before using the full prompt. Supply a local timestamp formatter in `PromptOptions::date`. `format_date_utc` is the recorded en-US, UTC formatter.
- Build `InsightsPanel` and `SavingsPanel` with a document, theme and `TuiHostHandle`. Keep the returned state across refreshes. An `InsightsOutcome::Search` means the application should collect a query initialized with `sessions_query()`. Set `InsightsPanel::set_start_formatter` if the session table needs local-time display. Both panels render the document Markdown if they cannot read its structured data.
