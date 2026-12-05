# Prompt history

Load `PromptHistoryExtension` through `felan_extension::Runner` with a read-only `SESSIONS_HISTORY_SERVICE` provider and a portable `ExtensionUi`. The extension registers `/prompt-history`, `ctrl+r`, `super+r` and `session_shutdown`. It has no model tools, prompt contributions, config fields or write access to sessions. `create_prompt_history_extension` accepts a direct `PromptHistoryHost` instead of looking up a service. Both entry points publish the same `felan.prompt-history` version 1 view and document.

Session search reads the live transcript. Project and all-project searches list only provider-visible sessions and pin the journal to its checkpoint revision and branch. Search scans four sessions at a time, deduplicates exact prompt text by newest timestamp, ranks fuzzy matches, and stops after 50 results. Failed catalogue or journal reads leave the search incomplete. On cancel or a new query, the old search finishes its in-flight batch but cannot publish its results or start another batch. Shutdown cancels the shared lifetime and waits for outstanding work before closing the view and document.

The view validates actions against the current element and revision. It displays clipped previews and can open the full prompt as escaped Markdown. Query input is limited to 4,096 UTF-8 bytes. Full text uses pages of up to 24 KiB of JSON string data, including JSON escapes and quotes, and rejects prompts over 64 MiB. No action inserts, submits or executes a prompt.

## Verification

`tests/matrix.mjs` lists inputs for the built TypeScript package. `tests/generate.mjs` runs that package with in-memory bindings and records `tests/oracle.json`. It does not start a daemon or client, contact a network service, or use the real Felan agent directory. `--write` regenerates the recording; without it the script checks the file. The Rust suite replays the checked-in cases even if Node or the built workspace dependencies are absent. The live check prints a skip reason in either case. The replay suite uses POSIX paths and runs on Unix.

```sh
node rust/crates/felan-ext-prompt-history/tests/generate.mjs
cd rust
CARGO_TARGET_DIR=/tmp/felan-rust-target/X2 cargo test -p felan-ext-prompt-history
```

The replay compares wire JSON in insertion order. It replaces each random view ID with a fixed token and records the UTF-8 byte length and SHA-256 of long Markdown pages instead of storing full pages. The service replay compares exact request order per journal. The multi-session UI trace compares provider calls in order within each method, since independent calls within a batch can interleave differently.

### TypeScript test map

The original tests are in [`packages/ext-prompt-history/test`](../../../packages/ext-prompt-history/test).

| Original test | Rust replay |
| --- | --- |
| `package.test.ts`: publishes metadata and source attribution | `package_metadata_and_attribution` checks Cargo metadata and copies of `LICENSE` and `NOTICE`. npm export paths and npm publication settings do not apply. |
| `service.test.ts`: requires shared Sessions but no feature-specific presentation service | `registration_requires_only_read_only_history` checks the required service, no config, both entry points, command, shortcuts, shutdown hook and absence of model tools or capabilities. |
| `sessions.test.ts`: reads issued references through bounded, pinned pages without paths or history mutation | `visible_references_checkpoints_and_paging` replays each request and response, including a copied reference and a reference sent to another host. |
| `sessions.test.ts`: rejects a page from another session even when revision and branch match | `visible_references_checkpoints_and_paging`, `foreign page` case. |
| `sessions.test.ts`: rejects duplicate catalogue IDs, diagnostic entries and non-advancing pagination | `visible_references_checkpoints_and_paging` checks duplicate, diagnostic and empty IDs, repeated and empty cursors, and the UTF-16 cursor limit. |
| `sessions.test.ts`: rejects revision drift, duplicate entries and checkpoint overflow before returning partial history | `visible_references_checkpoints_and_paging` covers each failure, plus branch drift, invalid checkpoint data, and journal and page size bounds. |
| `sessions.test.ts`: propagates cancellation and sanitizes backend failures | `visible_references_checkpoints_and_paging` compares the safe error messages and checks that cancellation prevents another provider call. |
| `sessions.test.ts`: reports catalogue or individual read failures as incomplete searches, not empty complete success | `project_and_global_scans` compares progress and final state for each failure. |
| `view.test.ts`: transfers long multiline Unicode prompts without truncation or oversized encoded chunks | `encoded_text_chunks_and_size_limit` checks byte counts, chunk digests, exact reassembly and rejection beyond 64 MiB. |
| `common-ui.test.ts`: uses live session text, newest-first deduplication, and explicit controls without native UI | `portable_view_document_and_action_transcript` compares the first view and a fresh search after live entries change. `extraction_and_metadata` covers missing and nontext content, trimming, timestamps and malformed entries. |
| `common-ui.test.ts`: preserves project/all scope filtering and fuzzy search through the data service | `portable_view_document_and_action_transcript` checks the UI and provider trace. `project_and_global_scans` and `fuzzy_search_scores_and_deduplication` also compare result IDs and order. |
| `common-ui.test.ts`: publishes four-session scan progress and stops at the existing 50-result bound | `portable_batch_progress_and_result_bound` checks the progress and final titles and counts the reads. |
| `common-ui.test.ts`: cancels a scan after its in-flight batch and fences results from superseded queries | `cancel_supersede_and_shutdown_join_inflight_batch` blocks four reads, cancels and starts a fresh query before releasing the reads. |
| `common-ui.test.ts`: shows every full-prompt page without inserting or submitting it | `portable_view_document_and_action_transcript` replays detail, next, previous, back and close, compares page content, and rejects any call to send a user prompt. |
| `common-ui.test.ts`: rejects stale, foreign, malformed, and undeclared actions before searching | `portable_view_document_and_action_transcript` compares error messages and verifies that the provider receives no extra calls. |
| `common-ui.test.ts`: rechecks a queued action against the revision produced by the preceding query | `queued_action_uses_latest_revision` blocks the first update so the second action must wait. |
| `common-ui.test.ts`: joins shutdown scans before closing handles, without publishing late progress | `cancel_supersede_and_shutdown_join_inflight_batch` holds the current batch during shutdown and checks the order of closure. |
| `common-ui.test.ts`: joins a late initial handle and retains cleanup failures | `late_handle_is_closed_and_cleanup_failure_is_retained` covers late publication in both entry points and repeated reporting of a failed close. |

## Host integration

Client shortcut routing, the native TUI renderer, display preferences and any editor insertion belong to the client. The TypeScript package's two implemented entry points both use the portable UI. The packaged daemon loads the extension and supplies the Sessions History provider. The TUI routes the shortcut and renders the picker.

## Differences

- Relative paths resolve against the host runtime's working directory instead of Node's process working directory. Persisted session directories are expected to be absolute. Project comparison uses lexical normalization, without accessing the filesystem.
- Timestamps accept RFC 3339 and ISO date-only strings. Other formats accepted by V8's `Date`, including local date-times without an offset, use the normal fallback. Rust strings cannot contain a lone UTF-16 surrogate.
- The extension contract returns string errors, not JavaScript exception classes or nested `AggregateError` causes. Public error messages remain the same for the recorded failures. A missing required service causes the runner to return `MissingService` without registering the extension.
- The Rust runtime does not insert a scheduling delay after an immediately ready provider response. Calls within one batch can advance in a different order than they do with JavaScript promises. Batch size, result order and publication of progress are unchanged.
