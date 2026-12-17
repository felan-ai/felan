# Felan TUI core

This crate ports the shared line renderer code in pi-tui 1.10.0. It does not open a terminal, start tmux, or read the process environment. The screen supplies environment values and the tmux hyperlink result through `TerminalEnvironment` and shares one `TerminalImagesHandle` with the widgets that render images.

## Record

Run these commands from the repository root with Node.js 22.23.4, an `en-US` locale, and the existing TypeScript dependencies. The scripts import the installed pi-tui 1.10.0 files. They do not start a client or daemon.

```sh
node crates/felan-tui-core/cases/record-component.mjs
node crates/felan-tui-core/cases/record-text.mjs
node crates/felan-tui-core/cases/record-colors.mjs
HOME=/home/example node crates/felan-tui-core/cases/record-images.mjs
```

To regenerate Unicode data, save the Unicode 17.0 [`emoji-test.txt`](https://www.unicode.org/Public/17.0.0/emoji/emoji-test.txt) to a temporary file and pass its path to `unicode.mjs`. The script uses it to enumerate candidate sequences. The Node 22 regex decides which candidates are RGI emoji. Node records the expected width of every Unicode scalar from pi-tui. The script stores adjacent scalars of equal width as ranges.

```sh
node crates/felan-tui-core/cases/unicode.mjs /tmp/emoji-test-17.txt
```

The recorder runner's manifest expects the same Unicode 17.0 input at `migration/tools/recorders/inputs/emoji-test-17.txt`. Supply that file before running `--only felan-tui-core/cases/unicode`. The runner does not download it. A missing input fails the recorder rather than substituting candidates from its expected output.

## Check

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/u1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-core --check
cargo-clippy clippy -p felan-tui-core --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui-core -- --nocapture
```

The tests read the recorded JSONL with `felan_json` and compare the serialized results. Each `*.differences.jsonl` row contains the exact case identifier, operation or field, and observed Rust result. Color and image identifiers are 1-based line numbers in their recording. Text identifiers are the first field in the corresponding recording row. The comparator fails if it finds an unlisted difference, if the observed Rust result changes, or if a listed case starts matching. Set `FELAN_TUI_CORE_REPORT_DIFFS=1` and pass `--nocapture` to print the differences the comparator sees. The reports do not replace the original outputs.

## Differences

- `cases/text.differences.jsonl` lists the word boundaries that differ under the ICU4X dictionaries instead of Node's ICU 78.3 word break rules and dictionaries. Both the cursor operations and the two direct segmentation cases are listed. Text width, grapheme segmentation, ANSI handling, wrapping and column slicing match the recordings.
- Text cases `23` through `26` record lone UTF-16 surrogates as code units. The Rust text API uses `str` and skips these cases. `extract_ansi_code` and the word navigation functions take UTF-16 offsets. `grapheme_indices` yields UTF-8 byte offsets, and `get_grapheme_segmenter` yields borrowed strings. If a word navigation cursor splits a surrogate pair, the segmentation input uses U+FFFD for the lone code unit. The original passes the code unit through to callbacks.
- The color difference report lists the raw floating-point conversions that differ from V8's math. The rounded RGB channels, style strings, and terminal color codes match the cases.
- `images#905` rejects an OSC 8 URL with BEL. The Rust URL and image encoding functions do not let callers embed escape terminators in their control strings. Image fallback sanitizes control characters in displayed filenames and MIME labels. File URL generation follows the target platform. `ImageLineExtent::end_col` uses `None` for the original's `Infinity`.
- Numeric inputs that represent cells, IDs, or pixel sizes use Rust integer types. Negative, fractional, and out-of-range values are not accepted by those APIs. Kitty payload chunks never split a Unicode scalar. A valid Base64 payload is ASCII and has the same chunk boundaries as the original.
- Components retain shared line strings with `Rc`. A one-child container can use its child's line array directly. Do not compare identity between a child array and its parent array.
