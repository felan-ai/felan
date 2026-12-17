# Felan TUI Markdown

This crate ports the pi-tui 1.10.0 line renderer and LaTeX renderer and Felan's `StreamingMarkdown` component. It ports the Marked 18.0.11 block and inline grammar directly, with the emphasis rules from marked-cjk-friendly 0.1.2 and pi-tui's math, URL, and strikethrough rules. The ANSI wrapping, display widths, OSC 8 links, and terminal image line detection come from `felan-tui-core`. The renderer does not open files, make requests, or run a highlighter.

## Use

Construct `Markdown` with a shared `Rc<MarkdownTheme>`, horizontal and vertical padding, an optional `DefaultTextStyle`, and `MarkdownOptions`. Construct `StreamingMarkdown` with horizontal padding and no default style. Both implement `felan_tui_core::Component`. Call `set_text` to update the source and `invalidate` after changing the state read by theme or transform callbacks. Set `MarkdownOptions::hyperlinks` from terminal capabilities, or call `set_hyperlinks` if the capability changes later. `render_latex` returns `None` for unsupported or malformed expressions.

The caller supplies syntax highlighting through `MarkdownTheme::highlight_code`. The Markdown transform takes the original source and the available content width, before tab expansion and line ending normalization. Felan's Mermaid adapter belongs in that callback. This crate does not implement the diagram renderer. Markdown image syntax displays its alt text, as pi-tui does. Lines with existing Kitty or iTerm2 image escapes use the core image line handling instead of wrapping or padding.

## Record

Run these commands from the repository root with Node.js 22.23.4, the installed dependencies and the built Felan TypeScript files. The scripts do not start a client or daemon.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/markdown CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
node crates/felan-tui-markdown/cases/generate-rules.mjs
node crates/felan-tui-markdown/cases/latex-data.mjs --write
cargo-fmt fmt -p felan-tui-markdown
sh crates/felan-tui-markdown/cases/record.sh
```

The first two scripts read the pinned JavaScript grammar and math tables. The LaTeX generator requires `rustfmt` on `PATH` and formats its generated Rust before writing it. The last script runs on macOS and blocks network connections and subprocesses. It records ANSI lines and LaTeX text from the installed original. It tests streamed prefixes at every Unicode scalar boundary and applies edit sequences to both direct and streaming components without recreating them. It records the first 900 Unicode scalars of each Markdown file under `docs/` and distinct assistant text parts from the session comparison transcripts. Pass a copy of the previous `markdown.jsonl` as the recorder's first argument to replay the same docs and transcript inputs after a Pi update. The recorder reads only their inputs from that file. The lifecycle recording checks repeated renders, a width change, a source change, invalidation, and calls to the highlighting callback.

## Check

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/markdown CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
cargo-fmt fmt -p felan-tui-markdown --check
cargo-clippy clippy --locked -p felan-tui-markdown --all-targets -- -D warnings
/usr/bin/perl -e 'alarm shift; exec @ARGV' 60 cargo test --locked -p felan-tui-markdown -- --nocapture
```

Replay uses the local recordings and does not need Node. The tests compare the rendered strings byte for byte through `felan_json`. Set `FELAN_TUI_MARKDOWN_DIFFS=1` to print every mismatched case instead of the first eight. To measure repeated tail updates, see [the benchmark](examples/README.md).

## Differences

- Markdown renders excessive nesting as text after 128 parser levels. LaTeX returns `None` at its parser or layout depth limit. The original does not set these limits and can exhaust the JavaScript stack on deeper inputs.
- Rust accepts valid UTF-8 only. JavaScript accepts lone UTF-16 surrogates, and a JavaScript rule without the `u` flag can match half a surrogate pair. Rust uses UTF-16 offsets when moving between original and masked text but cannot emit a lone code unit.
- Core rejects control characters in OSC 8 targets. Pi's hyperlink wrapper checks length but does not reject those characters.
- Rust keeps rendered blocks and reusable inline tokens from the previous render while the component is alive. Pi keeps weak references to cached tokens and rendered blocks. Rust streaming shares settled line strings with the caller rather than copying their contents on an update.
- The Rust regex engine bounds backtracking and treats a rule that exceeds its limit as a non-match. Marked's JavaScript regex calls do not expose that limit.

The adapted Marked and marked-cjk-friendly licenses are in `LICENSE.marked` and `LICENSE.marked-cjk-friendly`.
