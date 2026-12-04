# Mermaid rendering

This crate ports the terminal renderer in `lovely-mermaid` 0.3.3 and the token transformation in Pi coding agent 1.7.0. It draws all nine diagram types. The renderer returns plain rows, styled spans, width, class definitions and parse warnings. `to_ansi` colors the spans. `source_box` frames the original source for callers that need that fallback. Pi's Markdown transformer does not use it.

## Record and check

Run from the worktree root with Node 22 and Felan's existing TypeScript build. The recorder imports the installed packages and the built Felan themes. It does not start a client or daemon.

```sh
scratch=$(mktemp -d /tmp/felan-mermaid-record.XXXXXXXX)
node rust/crates/felan-tui-mermaid/cases/record.mjs "$scratch/first.jsonl"
node rust/crates/felan-tui-mermaid/cases/record.mjs "$scratch/second.jsonl"
cmp "$scratch/first.jsonl" "$scratch/second.jsonl"
cmp "$scratch/first.jsonl" rust/crates/felan-tui-mermaid/cases/recorded.jsonl
rm "$scratch/first.jsonl" "$scratch/second.jsonl"
rmdir "$scratch"
```

Edit `cases/inputs.mjs` to add inputs. Record with no output argument to write `cases/recorded.jsonl` when inputs or the upstream version change. Keep the results the original produced. The npm package ships no tests. The recorder reads README render examples from the package. `inputs.mjs` includes the statement examples from the changelog.

From `rust/`:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/v4 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-mermaid -- --check
cargo-clippy clippy -p felan-tui-mermaid --all-targets -- -D warnings
cargo test -p felan-tui-mermaid -- --nocapture
cargo test --release -p felan-tui-mermaid benchmark_30_node_flowchart -- --nocapture
```

The Rust tests check rendered JSON, ANSI strings, widths, source boxes and transformed Markdown against Node. Transformer inputs include original top-level Marked tokens so the test covers the transformation separately from the Rust lexer. The cases include both Felan themes, both Pi themes and the system theme. Width measurement uses the core grapheme iterator and the upstream width table. Core width rules do not match several of the recorded labels.

## Integration

Keep one `Transformer` per Markdown document. Where `Context::applies` is true, pass only the Markdown lexer's top-level tokens with the original raw text for each token. Do not descend into lists or quotes. Where the context does not apply, the transformer returns the original Markdown. The cache keeps art for unchanged blocks, even when width, theme or streaming status changes. It drops a replaced prefix at the next applicable transform and caches the themed code spans while their colors and hyperlink settings stay the same. The upstream transformer calls `render` on every applicable pass and does not cache blocks.

The Rust TUI does not call this crate yet. `felan-tui-markdown` needs a public helper that returns top-level raw tokens and the language and body of code tokens. Its lexer is private. The `mermaid` tmux scenario checks both the partial reply and the completed reply once the TUI calls the transformer.

The renderer and width and color data derive from `lovely-mermaid` by Alexey Zaytsev. See `LICENSE.lovely-mermaid`. Its layout derives from the terminal Mermaid renderer in Grok CLI, Copyright 2023-2026 SpaceXAI, also under Apache-2.0.
