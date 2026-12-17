# Felan TUI editor

This crate ports the multiline editor, single-line input, settings list, and combined autocomplete provider from pi-tui 1.10.0. The original does not select text in either editor. The multiline editor handles Escape only when its completion menu is open. The single-line input calls `on_escape`.

## Record

Run this from the repository root with Node.js 22.23.4 and the built pi-tui 1.10.0 files in `original/`. The recorder imports those files directly. It does not open a terminal or start a Felan process. It creates a temporary directory with a fixture home and a stand-in `fd` executable, then removes the directory.

```sh
LC_ALL=en_US.UTF-8 node crates/felan-tui-editor/cases/record.mjs
```

`editor.jsonl` captures each raw key or component operation, the resulting text and cursor, the callbacks and mouse response, and the lines at widths 20, 40, 80 and 120. It includes seeded random scripts. `wrap.jsonl` records the exported word wrapper. `completion.jsonl` records provider results and every application of those results. The delayed completion case advances the debounce timer and releases provider promises explicitly. The Rust replay uses a fixture for directory and process I/O. It does not need Node.

## Check

Run these from the repository root.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/u4 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-editor --check
cargo-clippy clippy -p felan-tui-editor --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui-editor -- --nocapture
```

Set `FELAN_EDITOR_CASE` to a script name prefix to narrow the replay. The test compares the serialized step with the original and prints the case, zero-based step number and changed fields on failure.

## Integrate

`Editor`, `Input` and `SettingsList` implement `Component`. Use `Focusable` for the editors. Import `EditorComponent` for `Editor` text, history, callbacks and configuration. Give `Editor::new` a `TuiHostHandle`; the host supplies the viewport height and queues render requests. The callback must not try to render while the component is borrowed.

The editors store UTF-8 and keep byte offsets for mutation. `Editor::cursor`, `Input::cursor`, word-wrap chunks and autocomplete offsets use UTF-16 code units. A UTF-16 offset inside a surrogate pair snaps to the start of that scalar. Undo and autocomplete share line strings and paste bodies. Wrapping caches unchanged line layouts at the current width. `text` returns the paste markers; `expanded_text` expands them.

Use `CombinedAutocompleteProvider::new` with the working directory and an explicit home directory. `RealAutocompleteIo` reads directories through the filesystem and answers `@` searches by walking the tree on a blocking thread of the current Tokio runtime. It runs no `fd` process. It lists what `fd --follow --hidden` lists with `.git` excluded: files and directories that `.gitignore`, `.ignore` and `.fdignore` do not hide, at most 100 for one search. It does not read `fd`'s own global ignore file. An `AutocompleteIo` whose search fails leaves `@` searches empty; direct paths and slash commands still work.

Drive `Editor::poll_autocomplete` once after dispatching input and again on its waker. It returns `Pending` while a provider is waiting. The screen owns timers. Reconcile `autocomplete_timer()` after input and other editor operations. When the current timer fires, call `fire_autocomplete_timer(revision)` and drive completions again. The editor ignores obsolete revisions. It signals cancellation immediately and waits for the old future to settle before starting the next request, like pi-tui.

For settings submenus, the factory receives the current value and a `SubmenuDone` callback. Pass `SubmenuClose` with a value, a setting ID to open next, or neither to cancel. The list applies the result after the child's input or mouse handler returns. A callback fired outside dispatch takes effect on the next render or input.
