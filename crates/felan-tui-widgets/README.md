# Felan TUI widgets

This crate ports the line-rendered widgets and layout engine in pi-tui 1.8.0. It uses `ComponentHandle` for shared components and `Lines` for shared render output.

## Record

Run this from the repository root with Node.js 22.23.4 and the existing TypeScript dependencies. The script imports pi-tui directly. It supplies a fake host, terminal capabilities and timers. It does not open a terminal or start a client or daemon.

```sh
HOME=/home/example node crates/felan-tui-widgets/cases/record.mjs
```

Each row in `cases/widgets.jsonl` holds a scenario name, a terminal width, an optional viewport height, the actions, and the original's output after each action. The replay compares rendered bytes, callback and mouse results, widget state, and layout geometry. The test names the scenario, width, and action on mismatch. Use `FELAN_WIDGET_CASE` with `--nocapture` to replay only scenarios with that name prefix.

The recorder fixes `HOME` to `/home/example` before importing the components. Image fallback rows therefore abbreviate `/home/example/界 image.png` with `~/` on every recording. It does not read or create that home directory.

## Check

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/u5 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-widgets --check
cargo-clippy clippy -p felan-tui-widgets --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui-widgets -- --nocapture
```

The tests read the recording. They do not need Node or the TypeScript dependencies.

## Use from the screen

Keep typed handles for `VStack`, `HStack` and `ScrollView`. Convert them with `LayoutComponent::from` before passing them to a layout or stack. For plain components, use `felan_tui_core::erase_component` and convert the resulting handle. Erasing a stack or scroll view first makes it a leaf: it still renders, but layout cannot inspect its children or scroll state through `Component`.

Pass one shared `TerminalImagesHandle` to `render_layout_frame` and `ImageContext::new`. Supply the terminal environment and home directory to `ImageContext`. Register the transcoder on that context and share the context among images. Reuse a frame's `render_cache` only if no component output changed. Scrolling alone is safe. A render request callback should schedule a frame, rather than render synchronously while a component is borrowed.

The screen owns the timers. Reconcile `Loader::timer` after updates. Stop or replace the timer when the returned value changes, and call `tick` only for the current timer revision. Reconcile `ScrollView::scrollbar_hide_timer` the same way, then pass the fired revision to `expire_scrollbar`. `AltScreenFlashContainer::flash` returns a timer ID and delay; pass the ID to `expire` when it fires. Cancel outstanding flash timers when disposing of the container.
