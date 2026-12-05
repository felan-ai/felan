# Session compaction

Register `felan_ext_session_compaction::SessionCompactionExtension` with `felan_extension::Runner::load`. This crate ports `@felan-ai/ext-session-compaction`. It does not call Pi, open session files or run a daemon. The engine supplies the cut point, messages, file operations and cancellation token through `SessionBeforeCompact`.

The `summary` method sends one checkpoint request through the session's model registry. The extension prepares bounded evidence, protects unresolved work, checks the response and returns the original cut metadata with the summary. The `classifier` method calls the runtime classifier when present. It can keep, shorten or drop groups of tool evidence. The extension retains failures and split-turn evidence. If classification fails it tries the summary method. An ordinary failure before acceptance leaves a bounded, redacted custom entry and returns no replacement. An idle cache-expiry request cancels instead of handing the request to native compaction.

The only tool is `session_recall`. It searches the last 4,096 entries of the active branch and returns source IDs. It excludes custom compaction diagnostics and injected memory entries. Cursors identify both the branch and the query. The extension registers no commands, shortcuts, capabilities or services. `src/definition.json` and `src/config.json` come from the TypeScript registrations.

The configuration ID is `sessionCompaction`. The defaults are `method: "summary"`, `model: "inherit"`, `compactBeforeCacheExpiry: true` and `minContextTokens: 200000`. `model` can also name a tier. The cache timer checks current usage, idle state, pending messages, settings and model availability before it calls `SessionAccess::compact`. The engine owns the actual compaction and transcript write.

## Verification

Run `cargo test -p felan-ext-session-compaction` from the repository root. The recording scripts import the built TypeScript implementation with fixture state. They do not use a provider account or start a daemon. The Rust tests replay checked-in records, including model prompt text and tool schemas. Live oracle checks print a skip reason when Node or the built workspace is unavailable.

## Test map

The source filenames below refer to `packages/ext-session-compaction/test/`. Each Rust replay checks multiple original cases.

| TypeScript suite and cases | Rust test |
| --- | --- |
| `compaction.test.ts`: 78 hook cases with their model requests, classifier calls, notifications, diagnostics, usage and replies | `session_before_compact_matches_typescript`. [Case-by-case mapping and limits](tests/hook-coverage.md). |
| `package.test.ts`: package identity and attribution, summary/inherit defaults, expiry defaults, valid and invalid expiry minima | `package_and_configuration`, `typescript_oracle_is_current` |
| `package.test.ts`: bounded diagnostics and redaction after control and bidi removal | `recorded_presentation_and_diagnostics` |
| `recall.test.ts`: active branch and bounded sources, literal query metacharacters, out-of-lineage expansion | `recorded_active_lineage_search_expansion_and_cursors`, `recorded_registrations_and_tool_errors`. The replay also checks abort, unavailable history, paging, cursor invalidation, scan limits and the diagnostic exclusions. |
| `evidence.test.ts`: source-tagged split-turn text, structured patch/command/task/RTK results, hidden mutation payloads, successful reads versus failures, numeric tool-call order, authoritative `isError` | `recorded_evidence_continuity_and_split_prefix` |
| `evidence.test.ts`: unresolved facts require positive evidence to retire, unsupported details and bounded untrusted text | `recorded_positive_evidence_and_untrusted_text_limit` |
| `file-lists.test.ts`: sort and subtract modified paths, empty sections, merge prior details, cap after sorting, deduplicate sanitized paths, malformed and mixed inputs, strip repeated file-list markup, latest and missing compaction details | `recorded_file_lists`. The typed hook uses sets of strings for current operations. Invalid JavaScript operations have no representation there. |
| `presentation.test.ts`: bounded metadata and strict validation | `recorded_presentation_and_diagnostics` |
| `cache-state.test.ts`: cache reads/writes, misses, compaction resets, aborted/error responses, cache warmers, declared/reported tiers, invalid lifetimes and malformed entries | `cache_state_matches_typescript` |
| `expiry.test.ts`: schedule and fire in the lead window, eligibility rechecks, cache warmers, expiration, consumed and stale triggers, cancellation, overlapping attempts, exceptions and bounded diagnostics | `expiry_hooks_match_typescript` |
| `prune.test.ts`: drop/shorten/keep decisions, protected prefix and errors, command/test retention, tiny groups, multi-request batches | `pruning_matches_typescript` |

<details>
<summary>Original helper, scheduler and tool test names</summary>

| TypeScript file | Test name | Rust test |
| --- | --- | --- |
| cache-state.test.ts | tracks cache usage %j at the assistant timestamp | `cache_state_matches_typescript` |
| cache-state.test.ts | uses the latest successful reply and clears cache state for a cache miss | `cache_state_matches_typescript` |
| cache-state.test.ts | resets refresh time and reported tier at compaction | `cache_state_matches_typescript` |
| cache-state.test.ts | does not refresh or clear for %s replies | `cache_state_matches_typescript` |
| cache-state.test.ts | retains a tier reported by a failed reply without refreshing cache time | `cache_state_matches_typescript` |
| cache-state.test.ts | extends only an existing cache with cache_warm entries and never moves it backward | `cache_state_matches_typescript` |
| cache-state.test.ts | prefers declared lifetimes using the last reported tier: %j | `cache_state_matches_typescript` |
| cache-state.test.ts | uses a reported tier without a declaration: %s | `cache_state_matches_typescript` |
| cache-state.test.ts | keeps the reported tier through reads and replaces it on the next reported write | `cache_state_matches_typescript` |
| cache-state.test.ts | expires a declared zero-lifetime cache at its refresh time | `cache_state_matches_typescript` |
| cache-state.test.ts | ignores malformed entries and unrelated message or usage kinds | `cache_state_matches_typescript` |
| cache-state.test.ts | ignores invalid declared lifetimes: %s | `cache_state_matches_typescript` |
| evidence.test.ts | preserves source-tagged text, tool status, and split-turn context through shared extraction | `recorded_evidence_continuity_and_split_prefix` |
| evidence.test.ts | extracts structured patch, command, task, and RTK evidence deterministically | `recorded_evidence_continuity_and_split_prefix` |
| evidence.test.ts | preserves unresolved continuity and retires only with positive evidence | `recorded_positive_evidence_and_untrusted_text_limit` |
| evidence.test.ts | fails safely on unsupported structured details and bounds untrusted text | `recorded_positive_evidence_and_untrusted_text_limit` |
| evidence.test.ts | keeps reasoning while reducing large mutation arguments to metadata | `recorded_evidence_continuity_and_split_prefix` |
| evidence.test.ts | keeps a concise file operation and the exact failure instead of successful read bodies | `recorded_evidence_continuity_and_split_prefix` |
| evidence.test.ts | keeps tool calls from one assistant message in numeric extraction order | `recorded_evidence_continuity_and_split_prefix` |
| evidence.test.ts | treats isError as authoritative over contradictory structured success details | `recorded_evidence_continuity_and_split_prefix` |
| expiry.test.ts | does not schedule unknown lifetimes or uncached contexts | `expiry_hooks_match_typescript` |
| expiry.test.ts | compacts an idle, large, eligible context in the default lead window | `expiry_hooks_match_typescript` |
| expiry.test.ts | schedules immediately when already inside the default lead window | `expiry_hooks_match_typescript` |
| expiry.test.ts | updates the scheduled timer count after %s | `expiry_hooks_match_typescript` |
| expiry.test.ts | skips for %s without retrying from the timer | `expiry_hooks_match_typescript` |
| expiry.test.ts | reschedules when a cache warmer extends expiry beyond the lead window tolerance | `expiry_hooks_match_typescript` |
| expiry.test.ts | stops when the cache expires before scheduling or before the timer fires | `expiry_hooks_match_typescript` |
| expiry.test.ts | rechecks cache presence when the timer fires | `expiry_hooks_match_typescript` |
| expiry.test.ts | clears an unconsumed trigger on %s without retrying the same expiry | `expiry_hooks_match_typescript` |
| expiry.test.ts | logs %s as %s | `expiry_hooks_match_typescript` |
| expiry.test.ts | does not overlap attempts, even after the trigger has been consumed | `expiry_hooks_match_typescript` |
| expiry.test.ts | does not let a stale callback clear the next attempt trigger after a session change | `expiry_hooks_match_typescript` |
| expiry.test.ts | tolerates notification and logging failures | `expiry_hooks_match_typescript` |
| expiry.test.ts | clears the trigger and does not retry if compact throws | `expiry_hooks_match_typescript` |
| expiry.test.ts | swallows failures while reading state, scheduling, evaluating eligibility, and cancelling | `expiry_hooks_match_typescript` |
| expiry.test.ts | bounds diagnostic text and logs only scheduler metadata | `expiry_hooks_match_typescript` |
| file-lists.test.ts | matches Pi sorting and read-minus-modified behavior | `recorded_file_lists` |
| file-lists.test.ts | omits empty Pi sections: $expected | `recorded_file_lists` |
| file-lists.test.ts | merges previous lists with array operations and removes reads modified in either span | `recorded_file_lists` |
| file-lists.test.ts | bounds each merged list after sorting and excludes modified paths before slicing | `recorded_file_lists` |
| file-lists.test.ts | sanitizes, deduplicates, and bounds paths in UTF-8 bytes | `recorded_file_lists` |
| file-lists.test.ts | ignores malformed top-level input: %j | `recorded_file_lists` |
| file-lists.test.ts | accepts only Set or array operations and only array previous details | `recorded_file_lists` |
| file-lists.test.ts | removes repeated, inline, and case-varied blocks without removing other markup | `recorded_file_lists` |
| file-lists.test.ts | returns the last compaction details, ignoring later non-compaction entries | `recorded_file_lists` |
| file-lists.test.ts | returns undefined when there is no compaction or the latest has no details | `recorded_file_lists` |
| package.test.ts | publishes a compatible public package | `package_and_configuration` |
| package.test.ts | declares verified summary with inherit as the default policy | `package_and_configuration` |
| package.test.ts | enables idle expiry compaction by default | `package_and_configuration` |
| package.test.ts | rejects an invalid expiry minimum %j | `package_and_configuration` |
| package.test.ts | accepts expiry minimum %d | `package_and_configuration` |
| package.test.ts | bounds and redacts fallback diagnostics | `recorded_presentation_and_diagnostics` |
| package.test.ts | strips control and bidi characters before redacting bounded diagnostic fields | `recorded_presentation_and_diagnostics` |
| presentation.test.ts | projects only bounded display metadata from authoritative compaction entries | `recorded_presentation_and_diagnostics` |
| prune.test.ts | drops obsolete observations and keeps failures and prefix evidence | `pruning_matches_typescript` |
| prune.test.ts | shortens results that are only needed as outcomes | `pruning_matches_typescript` |
| prune.test.ts | keeps exact contents when that probability clears the keep bar | `pruning_matches_typescript` |
| prune.test.ts | shortens obsolete command and test results instead of dropping them | `pruning_matches_typescript` |
| prune.test.ts | skips classification when nothing is bulky enough to ask about | `pruning_matches_typescript` |
| prune.test.ts | classifies every bulky group across provider request batches | `pruning_matches_typescript` |
| recall.test.ts | searches only the branch supplied by SessionManager and returns bounded sources | `recorded_active_lineage_search_expansion_and_cursors` |
| recall.test.ts | treats query metacharacters literally and rejects out-of-lineage expansion | `recorded_active_lineage_search_expansion_and_cursors` |

</details>

## Not ported

The Rust tests do not replace internal functions to force JavaScript exceptions or pass invalid configuration past the loader. The hook coverage map lists those TypeScript-only cases.

The npm peer dependency declaration, TypeScript-only exports, JavaScript functions used to inject clocks and the `complete` test override do not apply to a compiled Rust extension. The host supplies the session model registry and classifier. `felan-compaction` implements native compaction; the extension does not implement a second native summarizer or persist its own compaction entries.

## Differences

The hook owns Rust values rather than JavaScript object references. Prepared messages match transcript entries by the original's content fingerprint and occurrence order. Two distinct entries with the same fingerprint are indistinguishable if the caller drops or reorders duplicates. Recall never emits a lone UTF-16 surrogate when its UTF-8 byte limit splits a supplementary character. Cache-warm entries and display metadata use the RFC 3339 format of persisted transcript timestamps. The port does not accept additional nonstandard formats that JavaScript `Date.parse` may accept. When classifier text or expiry log fields end at half of a UTF-16 surrogate pair, Rust writes U+FFFD.

The model contract uses typed `Usage` and `UsageCost`. Arbitrary key order in a JavaScript test double does not survive conversion to those types. Hook fixtures supply the same response shape to both implementations, with cost fields in the order of Pi's OpenAI completions adapter. The cost and token counts pass through unchanged.
