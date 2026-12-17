# felan-compaction

This library implements Pi 1.10.0's built-in compaction and branch summarizer. It uses `felan-session` for transcript projection and append, and the caller's `felan_models::StreamFn` for summary requests. It has no engine or daemon dependency.

## Engine calls

1. Resolve the merged `compaction` settings with `CompactionSettings::resolve`. A `provider/id` override can replace either token limit. The defaults are `enabled: true`, `reserveTokens: 16384` and `keepRecentTokens: 20000`. Manual compaction does not check `enabled`.
2. Before a prompt or after a run, call `check_auto_compaction` with the last assistant message, its persisted entry ID if known, the active branch and its projection. Pass the live agent messages for the usage fallback. A virtual selection uses the physical model's limits. `skip_aborted` is false for the pre-prompt check. On overflow with `will_retry: true`, mark that recovery was attempted, persist the omission of the failed attempt, and rebuild the projection **before** preparing the summary. On `RecoveryFailed`, emit the returned end event and notify `session_compact_failed` without starting another compaction.
3. For either manual or automatic compaction, call `begin_compaction` on `Transcript::get_branch(None)` and `Transcript::build_session_projection()`. Keep the projection alive while summarizing. This sends `compaction_start` through the event callback. Automatic compaction with nothing to summarize returns `Ok(None)` and sends no event. A manual request returns an error instead. For a manual request the engine must abort and settle the current operation first.
4. Offer the preparation to `session_before_compact`. Only resolve the summarization model and auth if the hook does not cancel or supply a replacement. For the built-in path, call `compact` with the preparation and a `SummaryModel`. Use standalone stream options, not the interrupted turn's tools, sampling settings or output cap. Pass the cancellation token, auth, headers, environment, thinking level and resolved retry settings. The library disables prompt caching, keeps routing stable across retries of a request, and emits the summarization retry events. A split turn can send two requests and combines their usage.
5. Check cancellation before writing. Call `Compaction::append_to`, refresh the finalized context, dispatch `Reason::session_compact_event`, then publish `Reason::success_event` with the new projection. Pi selects the first saved compaction with the same summary text for the extension hook. For manual compaction clear the busy state before notifying end listeners. On failure dispatch the public end event and then the extension hook returned by `Reason::failure_events`. Do not append a partial or failed summary. The engine decides whether to continue an interrupted turn or drain queued messages.

For tree navigation, reject an unknown target and use `resolve_branch_target` to find the destination leaf. Selecting a user or custom message moves the leaf to its parent, or to the root if there is no parent. Return early only when the selected entry already is the current leaf and stays there. Pass the destination leaf to `collect_branch_entries`, or `None` for the root. It returns the abandoned entries after the common ancestor, including any selected message that leaves the context.

Dispatch `session_before_tree` before generation. If the caller wants a summary, the branch has entries, and the hook supplied none, call `generate_branch_summary` with the branch reserve token setting, default `16384`. `Ok(None)` means aborted. Leave the session on its old leaf on abort or error. `finish_branch_navigation` applies a successful built-in summary or a navigation without a summary, applies the label, and returns the navigation result and `session_tree` event. Refresh the agent's context and active tools before dispatching that event.

## Verification

`cargo test -p felan-compaction` replays the checked-in JSONL without Node, credentials or network access. The summary replay compares the UTF-8 bytes of each OpenAI completions body, the cut, the return value or error, the appended transcript entries, the selected leaf and the event sequence. The branch cut records the common ancestor and entry IDs from `session_before_tree`. Separate replays check automatic decisions and settings validation.

The generator runs the installed Pi compaction and navigation code on in-memory sessions with an intercepted model transport, a fixed clock and deterministic transcript IDs. Run these commands from the worktree root with Node.js 22.23.4 and the built Pi 1.10.0 dependencies in `original/`. Keep a copy of the old fixtures if you are recording a deliberate change. Run each recorder without `--stdout` to write the corresponding fixture, then check that a second run produces the same bytes:

```sh
set -o pipefail
tests=crates/felan-compaction/tests
node "$tests/generate.mjs" --stdout | cmp - "$tests/matrix.jsonl"
node "$tests/generate.mjs" --decisions --stdout | cmp - "$tests/decisions.jsonl"
node "$tests/generate.mjs" --settings --stdout | cmp - "$tests/settings.jsonl"
```

## Not ported here

The library does not own the compact daemon operation, session locks, busy indicators, event subscriptions, extension interception, model selection, credentials, or agent state refresh. It does not read settings files, decide whether to prompt for a branch summary, omit failed turns or run the next agent turn. The engine and the host own those calls. The comparison uses the OpenAI completions adapter. The prompt and history logic do not depend on that adapter.
