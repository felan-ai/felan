# TypeScript compaction test mapping

`compact-oracle.mjs` runs both original TypeScript test files against the built extension. It checks their assertions and records the input and result of each call. The Rust tests replay those calls and compare complete serialized results, including metadata field order.

Re-record from the worktree root with isolated `HOME`, `FELAN_AGENT_DIR`, and `TMPDIR`:

```sh
scratch=$(mktemp -d /tmp/felan-compact-oracle.XXXXXX)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/home" "$scratch/agent" "$scratch/tmp"
env -i PATH="$(dirname "$(command -v node)"):/usr/bin:/bin" \
  HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" TMPDIR="$scratch/tmp" \
  LANG=en_US.UTF-8 node rust/crates/felan-ext-rtk-optimizer/tests/compact-oracle.mjs --check
```

Remove `--check` to refresh `compact-oracle.json` from the built TypeScript code.

## `output-compactor.test.ts`

| TypeScript test name | Rust test |
| --- | --- |
| compacts ordinary command output and records metadata | `compact::replay::command_metadata` |
| preserves the Codex envelope while compacting only its Output payload | `compact::replay::codex_envelope` |
| uses an originating Codex command for write_stdin chunks | `compact::replay::stdin_origin` |
| keeps reads exact by default and when a range is explicit | `compact::replay::exact_read_default_or_range` |
| preserves Windows-runtime skill reads on a non-Windows controller | `compact::replay::windows_skill` |
| marks opt-in lossy read truncation with a banner | `compact::replay::read_banner` |
| never cuts through anchored read lines | `compact::replay::anchor_boundaries` |
| groups grep output by file | `compact::replay::grep_by_file` |
| retains both ends of a large command result | `compact::replay::command_head_and_tail` |
| does not turn failed output into a synthetic success | `compact::replay::failed_command` |
| preserves complete JSON instead of cutting it | `compact::replay::complete_json` |
| leaves unrelated tools untouched | `compact::replay::unrelated_tool` |
| preserves non-text blocks beside compacted Codex output | `compact::replay::non_text` |

## `techniques.test.ts`

| TypeScript test name | Rust test |
| --- | --- |
| strips CSI and OSC ANSI sequences without copying plain text | `compact::replay::ansi` |
| normalizes environment-prefixed command chains for detection | `compact::replay::command_detection` |
| detects and compacts build output | `compact::replay::build` |
| summarizes test runs and retains failure details | `compact::replay::test_output` |
| compacts raw git diff, status, and log output only for matching commands | `compact::replay::git` |
| aggregates linter issues by rule and file | `compact::replay::linter` |
| groups search results and shortens long paths | `compact::replay::search` |
| detects languages and filters source at minimal and aggressive levels | `compact::replay::source` |
| applies smart line truncation and hard head-tail character truncation | `compact::replay::truncation` |

## Additional TypeScript recordings

| TypeScript test name | Rust test |
| --- | --- |
| records mixed content counts, failure truncation, and per-block technique order | `compact::replay::mixed_content` |
| records anchor-preserving transforms and guarded read filters | `compact::replay::anchor_transforms` |
| records Unicode-safe truncation and preserved source directives | `compact::replay::unicode_and_directives` |
