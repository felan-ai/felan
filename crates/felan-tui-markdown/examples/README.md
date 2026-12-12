# Markdown rendering benchmark

Use the Cargo environment in `crates/AGENTS.md` and run this command from the repository root:

```sh
/usr/bin/perl -e 'alarm shift; exec @ARGV' 90 cargo run --locked --release -p felan-tui-markdown --example changing_tail
```
 The benchmark renders 400 blocks, then appends one character to the last block and renders again, 500 times at 80 columns. It measures direct rendering, streaming with settled blocks, and streaming that renders the whole document because it contains display math.

Compare the elapsed times on the same machine and build profile. Follow the [crate check instructions](../README.md#check) to compare the rendered lines against the recordings. The benchmark has no timing assertions.
