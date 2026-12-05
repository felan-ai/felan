# Session compaction hook coverage

`hook-generate.mjs` runs the built TypeScript extension and records ordered model and classifier calls, results, logs, notifications, and diagnostic entries. `hook_replay.rs` registers the actual Rust extension with `Runner` and compares its trace with `felan_json`. It substitutes timestamp values and maps UUIDv7 attempt IDs in first-seen order. A model request must still use the same attempt ID as its accepted result. Replay reads the checked-in gzip fixture and does not need Node. The separate fixture freshness test skips if Node or the built TypeScript package is missing. Neither test starts a client, daemon, or model server.

Run `node tests/hook-generate.mjs --write` from the crate directory to regenerate `hook-fixture.json.gz` after changing inputs or updating the TypeScript reference. Without `--write`, the script prints the uncompressed fixture.

The 78 cases below adapt inputs from `packages/ext-session-compaction/test/compaction.test.ts`. Cases use a paused Tokio clock. The expiry fake shifts the cache refresh timestamp when the test advances the timer, since the scheduler reads cache age from wall time.

## Hook reply and side effects

| TypeScript test name | Replayed variants |
| --- | --- |
| `uses one active-model request and preserves Pi cut metadata` | Active model and accepted result with original cut point. |
| `inherits %s` | All ten timeout rows. For the two non-finite rows, the fake Rust settings contain a non-number marker because JSON cannot encode `Infinity` or `NaN`. The original sees the actual non-finite numbers. Both must omit `timeoutMs`. |
| `tolerates unavailable settings without imposing a timeout` | Failed settings read. |
| `includes the actual split-turn prefix after saturated historical evidence` | Saturated history, read, patch, test and bounded tool output. |
| `preserves assistant block order around an unmatched tool call` | Text before and after the unmatched call. |
| `accepts a large split-turn test outcome without dropping it` | 23 KiB of narrative and a bounded test outcome. |
| `reserves evidence capacity for an early split-turn test outcome` | Early test followed by 300 reads. |
| `reserves preparation capacity for a split prefix after saturated history` | Split request after 600 historical messages. |
| `accepts a previous summary larger than the removed result bound` | Previous summary above 24 KiB. |
| `uses verified summary when classifier compaction is configured without a classifier` | Classifier absent. |
| `uses a verified summary for method %j even with a classifier` | Unset and `summary`. `null` and `unknown` are not replayed. Rust Runner rejects both as invalid config before registration; the TypeScript test bypasses config validation. |
| `accepts a non-empty summary that omits canonical headings instead of paying for native fallback` | Prose without headings. |
| `accepts a summary larger than 24 KiB` | 25 KiB model summary. |
| `falls through to native compaction for an incomplete model response` | `length` response and fallback diagnostic. |
| `records bounded model request errors before native fallback` | Long provider error with credential marker. |
| `keeps user cancellation as cancellation instead of falling through` | Pre-aborted overflow with retry flag. |
| `selects the configured %s tier` | `xhigh`, `high`, `medium`, `low`. |
| `falls back to inherit when a configured tier is unavailable` | Empty registry for `low`. |
| `prefers the active model family and honors the configured session scope` | Scoped OpenAI model versus unscoped Anthropic model. |
| `prunes successful tool observations with an injected classifier` | `obsolete` decision. |
| `accepts a classifier transcript larger than 24 KiB` | 100 `outcome_only` observations. |
| `falls back to verified summary when the classifier fails` | Failed classifier and accepted tier model. |
| `sanitizes %s errors before falling back to verified summary` | `classifier`. The `pruning` row is not replayed because it replaces an internal function rather than injecting a host error. |
| `does not misclassify %s errors as classifier failures` | Not replayed. The `evidence extraction`, `split-prefix rendering`, and `compaction details` rows replace internal functions. |
| `delegates an oversized classifier split-prefix directly to native compaction` | 65 KiB split request. |
| `falls back to native compaction only after classifier and summary requests fail` | Both requests fail. |
| `cancels without a summary request when the classifier rejects after abort` | The classifier cancels the hook's signal and then fails. |
| `logs skipped classifier runs` | No prune candidates. |
| `accepts a summary with bounded merged file lists, usage, and request telemetry` | Merged file lists, model usage and an exact 25 ms latency. Both fake providers use the same response in Pi provider field order. The original fixture assigns its `cost` keys in a different order. TypeScript passes that arbitrary order through, while Rust serializes typed `UsageCost` in declaration order. |
| `appends only collected file lists to the %s path` | `summary` and `classifier`. |
| `logs fresh latency and omits the cache share for zero input` | Zero input and an exact 37 ms latency. |
| `logs one fresh %s response with outcome %s` | Length, error, empty response, unsupported claim. |
| `keeps request logs best effort when the logger fails` | The fake logger's destination fails. This covers the best-effort outcome, not the original JavaScript exception thrown by `logger.child`. |
| `keeps classifier usage metadata in the existing debug log` | Uses the public classifier metadata shape with `requests` and `costUsd`. The original untyped `cost` slot with missing `requests` is not replayed because the Rust classifier cannot return it. |

## Cache expiry

| TypeScript test name | Replayed variants |
| --- | --- |
| `marks accepted expiry-triggered %s compaction` | `summary` and `classifier`. |
| `cancels an expiry summary after %s without a native fallback diagnostic or warning` | Incomplete, error, aborted, empty, unsupported claim, tool call, request error, timeout. |
| `consumes the expiry trigger when the expiry run is already aborted` | Pre-aborted expiry hook, then a normal hook that falls through. |
| `tries a verified summary after an expiry classifier failure (summary succeeds: %s)` | Summary succeeds and fails. |
| `cancels an expiry %s preparation failure instead of falling back to native` | Oversized split request for `summary` and `classifier`. |
| `cancels an expiry summary if the prompt exceeds model capacity` | Model with a one-token context window. |
| `cancels expiry compaction when %s throws` | Not replayed. The `evidence extraction`, `split-prefix rendering`, and `compaction details` rows replace internal functions. |
| `cancels an expiry summary if its model becomes unavailable` | Model disappears after expiry triggers. |
| `validates expiry configuration %j (%s)` | Disabled, zero threshold, 199,999-token threshold, defaults, and `low`. The invalid string `false` for `compactBeforeCacheExpiry` and the `minContextTokens` values `-1`, `1.5`, `Infinity`, `NaN`, and the string `0` are not replayed. Rust Runner rejects invalid config before registration; the TypeScript test bypasses config validation. |
| `checks expiry eligibility for %s (classifier: %s, model: %s)` | All six rows for the selected method, classifier availability and model availability. |
