# RTK optimizer

`RtkOptimizerExtension` ports `@felan-ai/ext-rtk-optimizer`. It registers `/rtk`, the `rtkOptimizer` configuration, and nine hooks. It registers no model tools or capabilities. It inspects RTK and asks it to rewrite commands with literal arguments through `AgentRuntime::exec`. Installation starts only on an explicit `/rtk install` and depends on the optional `felan.runtime.dependencies` service.

A host dependency provider can use `RtkOptimizerExtension::inspect_runtime` and `RtkOptimizerExtension::install_managed_rtk`. The installer pins RTK and verifies the reviewed installer digest before it runs a script.

## Verification

```sh
node rust/crates/felan-ext-rtk-optimizer/tests/generate.mjs
node rust/crates/felan-ext-rtk-optimizer/tests/generate.mjs --write
cd rust
CARGO_TARGET_DIR=/tmp/felan-rust-target/X13 /opt/homebrew/bin/cargo test -p felan-ext-rtk-optimizer
```

The generator loads the built TypeScript package in a recording host. The Rust test loads the extension through `felan-extension` and replays the same calls, checking literal exec arguments, processed hooks, command completions, notifications, recovery writes and savings records. Neither fixture invokes the real RTK program or starts a daemon. The comparison normalizes generated recovery file names and gain timestamps. Changes to path punctuation, file contents and token estimates still fail the test.

## TypeScript test map

The host case names refer to `replay_typescript_host_cases` and `tests/oracle.jsonl`. The compaction and runtime helper tests replay separate recordings from `tests/compact-oracle.mjs` and `tests/runtime-record.mjs`. Run those scripts with isolated `HOME`, `FELAN_AGENT_DIR` and `TMPDIR` under a fresh `/tmp` directory.

### `config.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| resolves declarative defaults to the documented runtime config | `configuration_matches_typescript` |
| resolves flat overrides into the runtime config shape | `configuration_matches_typescript` |
| rejects invalid legacy runtime-shaped values | Not ported. The Rust host loads the declarative schema and never calls the old nested validator. `configuration_matches_typescript` checks malformed flat overrides. |

### `extension.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| rewrites both ordinary Bash and Codex exec_command calls | `rewrite` |
| shows rewrite notifications only when explicitly enabled | `rewrite`, `rewrite-notice` |
| preserves Codex envelopes and carries commands across write_stdin sessions | `codex-results` |
| sanitizes streamed output from Codex command tools | `stream-and-abort` |
| stores a recovery copy before returning truncated output | `recovery-and-savings`, with the minimum valid `truncateMaxChars` and enough input to exceed it |
| does not support the former metric subcommands | `commands` |
| does not report savings for unchanged $toolName results | `unchanged-savings`, all five tools |
| does not report changed payloads with equal token estimates | `unchanged-savings` |
| reports final post-tool payloads through the Felan savings reporter | `recovery-and-savings` |
| reports added cost when a compacted payload includes a recovery note | `recovery-and-savings` |
| reports session RTK command-output savings separately at shutdown | `gain-one` |
| combines savings for multiple rewritten commands in a session | `gain-combined` |
| keeps shutdown aggregates attributed to their model shards | `gain-model-shards` |
| waits for the final Codex write_stdin result and reports RTK savings once | `gain-codex` |
| tracks an aborted Codex process from its partial session details | `stream-and-abort` |
| guards both command tool families when RTK is unavailable | `missing` |
| suggests Codex rewrites without mutating the command | `suggest` |
| registers the /rtk command and reports runtime verification | `commands` |

### `package.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| has public package metadata and exact upstream attribution | `package_metadata_and_attribution`. npm entry points and peer dependency metadata do not apply to a Rust crate. |

### `service.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| requires no setup provider for normal inspection but disables install when absent | `commands`, `missing` |
| delegates explicit setup and refreshes the running optimizer status after host installation | `install` |
| does not probe or install after a %s decision | `rejected-install`, both cancelled and unavailable |
| retains setup until host settlement (abort rejection: %s) | `shutdown_cancels_setup_and_waits_for_host_settlement`, both provider outcomes |
| releases setup admission after a provider failure without invoking an installer | `rejected-install` |

### `output-compactor.test.ts`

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

### `techniques.test.ts`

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

### Additional TypeScript recordings

| TypeScript test name | Rust test |
| --- | --- |
| records mixed content counts, failure truncation, and per-block technique order | `compact::replay::mixed_content` |
| records anchor-preserving transforms and guarded read filters | `compact::replay::anchor_transforms` |
| records Unicode-safe truncation and preserved source directives | `compact::replay::unicode_and_directives` |

### Runtime helpers

| TypeScript test | Rust replay |
| --- | --- |
| `runtime-path.test.ts`: joins POSIX and Windows runtime roots without controller-OS reinterpretation | `runtime_path_matches_node`, cases 1 to 3 |
| `runtime-path.test.ts`: normalizes and compares Windows paths case-insensitively | `runtime_path_matches_node`, cases 4 and 5 |
| `runtime-path.test.ts`: normalizes POSIX traversal without escaping the root | `runtime_path_matches_node`, case 6 |
| `command-rewriter.test.ts`: delegates the complete command to rtk rewrite | `rewrite_decisions_match_node`, case 1 |
| `command-rewriter.test.ts`: qualifies rewrites from a managed RTK executable that is not on PATH | `rewrite_decisions_match_node`, cases 2 to 6 |
| `command-rewriter.test.ts`: does not probe empty or already-RTK commands | `rewrite_decisions_match_node`, cases 7 to 9 |
| `command-rewriter.test.ts`: preserves RTK denial and unexpected-exit diagnostics | `rewrite_decisions_match_node`, cases 11 and 12 |
| `command-rewriter.test.ts`: checks availability through the same runtime | `runtime_inspection_matches_node`, cases 1 to 3 |
| `rtk-gain.test.ts`: reuses one database per model and safely wraps rewrites | `gain_creation_and_quoting_match_node` |
| `rtk-gain.test.ts`: quotes apostrophes in the database path | `gain_creation_and_quoting_match_node` |
| `rtk-gain.test.ts`: does not attempt POSIX capture on Windows runtimes | `gain_creation_and_quoting_match_node` |
| `rtk-gain.test.ts`: reads only the session database with bounded literal argv and leaves cleanup explicit | `gain_reads_and_explicit_cleanup_match_node`, case 1 |
| `rtk-gain.test.ts`: discovers persisted valid segments and removes malformed or orphaned entries | `gain_discovery_and_pruning_match_node` |
| `rtk-gain.test.ts`: rejects malformed or inconsistent summaries | `gain_summary_validation_matches_node`, cases 1 to 8 |
| `rtk-gain.test.ts`: fails open and cleans up when gain execution fails or is truncated | `gain_reads_and_explicit_cleanup_match_node`, cases 2 to 4 |
| `rtk-gain.test.ts`: prunes stale capture files without touching recent or unrelated entries | `gain_discovery_and_pruning_match_node` |
| `installer.test.ts`: uses runtime-portable managed executable paths | `installer_paths_and_refusals_match_node` |
| `installer.test.ts`: runs the reviewed official installer with a pinned version and agent-storage destination | `installer_verifies_digest_and_version_and_delegates_cancellation`. This Rust-only test substitutes a fixture digest and checks the downloaded bytes with real SHA-256. It does not execute the installer. |
| `installer.test.ts`: refuses changed installer content and unsupported Windows runtimes | `installer_paths_and_refusals_match_node` |

The rewrite replay compares the extension's projected result and the exact exec calls. `Ok(None)` covers the original's `empty`, `already_rtk` and `no_match` cases when there is no warning. The replay does not compare the underlying helper's reason or exit code as separate return fields.

Rust-only tests also cover savings reporting and retention when a report fails, wrong installed version, the installer size limit, cancellation through `ExecOptions`, recovery retention, and cleanup after a partial recovery write.

## Not ported

- `validateRtkOptimizerConfig` validates a legacy nested settings object. The Rust host uses the declarative schema instead.
- `injectGuidelineIntoPrompt` has no caller in the original extension. The `before_agent_start` hook edits prompt guidelines directly.
- `refreshActiveRtkRuntime` has no caller in the TypeScript workspace. `/rtk install` refreshes its current instance after successful setup.

## Differences

- The Rust `tool_execution_update` and `tool_execution_end` hooks mutate the event in place. The engine currently discards those mutations after dispatch, so streaming clients can see raw ANSI. The `tool_result` hook still strips ANSI in the result sent to the model. The engine must apply the hook changes to frames it emits.
- Native Rust extension commands always have an `ExtensionUi` binding. The TypeScript-only fallback to Pi's command context UI does not apply. In particular `/rtk install` does not publish the Pi fallback `rtk-install` status.
- Savings reports that do not block tool completion can start after the Rust hook returns. If the wall clock moves backwards past the last probe, the runtime status is stale and the next guarded operation probes again.
