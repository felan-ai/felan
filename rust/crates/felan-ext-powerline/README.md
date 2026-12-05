# Powerline

`PowerlineExtension` publishes the `powerline-data` view and numeric `powerline-session-*` and `powerline-context-*` statuses. It registers `session_start`, `agent_start`, `agent_end`, `turn_end`, `tool_execution_end`, `session_compact`, `session_tree`, `thinking_level_select`, `model_select`, `after_provider_response` and `session_shutdown`. It does not register a tool, command, capability, theme or footer. Its `powerline` configuration contains `showWorkingTree`, `showStashCount`, `periodDays` and `maxWindows`.

## Host requirements

Load `PowerlineExtension` on a Tokio runtime. Supply UI support for presenting and updating wire views, closing handles, publishing statuses and removing them. The runtime executes `git` in the session working directory with a 1,200 ms timeout. A failed Git probe does not prevent other segments from appearing. Supply runtime host metadata for the version, session access for transcript totals and context usage, and the model registry for the available provider count. Forward the current context on hooks and deliver `session_shutdown` to cancel and join pending work.

The extension can run without service providers. It uses `MODELS_SERVICE` for subscription usage, `USAGE_SERVICE` for savings, and `SESSIONS_SERVICE` for paginated descendant execution totals and execution notifications. Claude Code uses response headers without a network request. No client display policy belongs in these services.

## Record and check

Run `node rust/crates/felan-ext-powerline/tests/generate.mjs` from the repository root with Node 22 and the built TypeScript packages. It checks the recording against the original. Pass `--write` to record again after a reference change. Run `cargo test -p felan-ext-powerline` from `rust/` to check the Rust results against the recording.

## TypeScript test map

The files below live under `packages/ext-powerline/test`. The replay tests compare the built TypeScript package's results in `tests/recorded.json`. The integration tests use a fake Git process, UI and services. A reference to a projection test covers what the registered extension publishes, not all properties of TypeScript's exported helper objects. Parameterized rows keep their source titles.

### [config.test.ts](../../../packages/ext-powerline/test/config.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| declares only data-collection settings | `config_matches_typescript`. |

### [core-services.test.ts](../../../packages/ext-powerline/test/core-services.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| aborts and joins execution-usage reads initiated by session events | `shutdown_aborts_and_joins_probes_and_closes_late_views`, execution read, token cancellation and join. The source test starts the read on subscribe; its subsequent history notification is not an execution change. |

### [data.test.ts](../../../packages/ext-powerline/test/data.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| validates structured values without accepting client display policy or terminal controls | `git_formats_and_validated_segments`, `invalid` rows. |

### [generic.test.ts](../../../packages/ext-powerline/test/generic.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| publishes semantic values without style, symbols or layout in every generic row | `replays_every_published_view_status_and_git_call`, view rows in RPC, print and TUI. |
| coalesces blocked publishing, snapshots caller data, and monotonically updates revisions | not ported. The view revisions are recorded, but there is no mutable caller-owned data or public `publish` API in Rust. Overlapping publish requests with caller mutation are not replayed. |
| joins an in-flight publish after abort and closes a late-created handle exactly once | `shutdown_aborts_and_joins_probes_and_closes_late_views`. |
| keeps cleanup failure observable and sanitizes rejected publication data | `shutdown_reports_sanitized_publication_and_cleanup_errors`. |
| removes disappeared numeric statuses rather than publishing fabricated values | not ported. Shutdown removal is covered, but the fixture does not withdraw a populated snapshot while the view stays open. |

### [git.test.ts](../../../packages/ext-powerline/test/git.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| parses porcelain v2 branch, upstream, stash, and working tree state | `git_formats_and_validated_segments`, porcelain v2. |
| parses detached and legacy porcelain status and handles empty output | `git_formats_and_validated_segments`, detached, legacy and empty inputs. |
| formats commit age boundaries | `git_formats_and_validated_segments`, commit age boundaries. The native input is an integer, not `NaN`.  |
| uses pi.exec with a timeout and suppresses exit, kill, and thrown failures | `replays_every_published_view_status_and_git_call`, timeout and failed, killed and rejected status calls. |
| coalesces refreshes and caches parsed repository details | `replays_every_published_view_status_and_git_call` for cached fields and `shutdown_aborts_and_joins_probes_and_closes_late_views` for coalescing while a probe is blocked. |
| forwards scoped cancellation and waits for the interrupted Git call to settle | `shutdown_aborts_and_joins_probes_and_closes_late_views`. |
| retains cached status details when later status probes fail or time out | `replays_every_published_view_status_and_git_call`, `stale` refreshes with a killed and then a nonzero status probe. |
| omits status details when the initial status probe is unavailable | `replays_every_published_view_status_and_git_call`, failed initial status in a repository. |
| clears cached details when the repository probe fails and ignores late results after disposal | `replays_every_published_view_status_and_git_call` for a failed root and `shutdown_aborts_and_joins_probes_and_closes_late_views` for late completion after cancellation. |
| retains branch and upstream data when working-tree collection is disabled | `replays_every_published_view_status_and_git_call`, print case without working-tree collection. |

### [runtime.test.ts](../../../packages/ext-powerline/test/runtime.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| publishes data in non-TUI sessions without an observer or footer | `replays_every_published_view_status_and_git_call`, RPC and print. |
| publishes Claude Code response usage with host service %s without fetching | `replays_every_published_view_status_and_git_call`, `claude-host` and `claude-local`, including both header updates. |
| leaves host-backed Claude usage unchanged by provider response headers | `replays_every_published_view_status_and_git_call` sends two provider responses after the host usage update and checks that the published view does not change. |
| joins an outstanding Git probe before restarting and during shutdown | `shutdown_aborts_and_joins_probes_and_closes_late_views`. |
| retries an uncommitted data projection without polling Git again | not ported. The TypeScript test injects a custom publisher that returns `false`. The default Rust UI returns success or an error, not an uncommitted boolean. |
| joins host lease cleanup before shutdown finishes | `shutdown_aborts_and_joins_probes_and_closes_late_views` waits for registered service operations and UI cleanup, rather than a custom lease callback. |
| collects independently of display and respects behavior settings | `replays_every_published_view_status_and_git_call`, non-TUI modes, disabled working-tree collection and a 14-day savings period. |
| keeps shared Codex windows before applying maxWindows %s for Spark | `replays_refreshes_errors_backoff_and_model_switches` projects shared Codex windows with the Spark model and caps of 2 and 3. |

### [savings.test.ts](../../../packages/ext-powerline/test/savings.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| coalesces refreshes and publishes the result | `replays_every_published_view_status_and_git_call` for the published result; `shutdown_aborts_and_joins_probes_and_closes_late_views` exercises a refresh while the savings request is pending. |
| clears and aborts an active request | `shutdown_aborts_and_joins_probes_and_closes_late_views`. |

### [service.test.ts](../../../packages/ext-powerline/test/service.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| declares optional core services and retains root configuration metadata | `config_matches_typescript` and `replays_every_published_view_status_and_git_call` check root metadata and optional service keys. |
| publishes complete generic data in %s without a presentation or usage service | `replays_every_published_view_status_and_git_call`, `rpc`, `print`, `tui` without services. |
| uses optional usage in an ACP-like session and cancels outstanding queries on shutdown | `shutdown_aborts_and_joins_probes_and_closes_late_views` checks cancellation, join and close without a presentation-specific service. |
| publishes subscription, savings, version and paginated child usage from core services | `replays_every_published_view_status_and_git_call`, gated subscription, savings, version, cursor and descendant totals. The fixture does not send an execution-change notification after both pages complete. |
| stops polling after a failed publish, closes owned data, and surfaces a sanitized failure | `shutdown_reports_sanitized_publication_and_cleanup_errors` checks close and the sanitized shutdown error. It does not advance a fake polling clock. |

### [subscription.test.ts](../../../packages/ext-powerline/test/subscription.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| normalizes Codex rate windows and additional limits | not ported. `replays_provider_windows_and_headers` covers shared Codex windows. Rust does not expose a helper that returns labeled additional limits. The registered projection excludes them. |
| normalizes Claude windows and extra usage | `replays_provider_windows_and_headers`, Claude windows and credit amounts. |
| detects supported providers and prioritizes model-specific windows | not ported. `replays_refreshes_errors_backoff_and_model_switches` covers provider selection. The registered projection discards labeled Codex limits rather than returning a sorted list to callers. |
| parses only shared plan windows for native OpenAI usage | `replays_provider_windows_and_headers`, native OpenAI ignores additional limits and invalid reset times. |
| normalizes xAI SuperGrok weekly credits (omitted percent defaults to 0) | `replays_provider_windows_and_headers`, weekly credits and a missing percentage. |
| formats reset durations compactly | `replays_provider_windows_and_headers`, reset descriptions in header windows. |
| converts fractional utilization and Unix seconds to Claude Plan windows | `replays_provider_windows_and_headers`, fractional values and second-based resets. |
| uses plan status %s and overage status %s without inventing spending | `replays_provider_windows_and_headers`, `allowed` and `allowed_warning` under allowed and rejected plan states. |
| does not report overage %s as enabled or active | `replays_provider_windows_and_headers`, `rejected`, `disabled`, `unknown` and empty overage statuses. |
| ignores unrelated headers and validates numbers and reset dates | `replays_provider_windows_and_headers`, unrelated keys, bounds, nonfinite and blank inputs. |
| keeps Claude Code usage session-local, updates from headers, and never fetches it | `replays_every_published_view_status_and_git_call`, per-session headers and zero Claude Code host fetches. |
| isolates host Claude usage and errors from the Claude Code response cache | `replays_refreshes_errors_backoff_and_model_switches` switches between host Claude successes, errors and cached Claude Code headers. |
| aborts pending host Claude usage when switching to Claude Code | `cancels_superseded_requests_and_rejects_late_responses` checks cancellation on the switch to Claude Code and rejection of the late reply; `replays_every_published_view_status_and_git_call` checks header state. |
| collects Claude Code headers without a host service | `replays_every_published_view_status_and_git_call` without a host. |
| coalesces in-flight refreshes and commits the result | `cancels_superseded_requests_and_rejects_late_responses` checks coalescing and `replays_refreshes_errors_backoff_and_model_switches` checks commits. |
| passes native model identity and keeps OpenAI usage session-local | `replays_refreshes_errors_backoff_and_model_switches` checks the model reference and native windows; each Rust extension owns its cache. |
| backs off native companion 429 responses without sharing cached usage | `replays_refreshes_errors_backoff_and_model_switches` checks session-local backoff on native 429 and forced retries. |
| clears native usage when a refresh rejects the current credentials | `replays_refreshes_errors_backoff_and_model_switches` checks native `NO_CREDENTIALS` after success. |
| aborts an in-flight native request when a different model is selected | `cancels_superseded_requests_and_rejects_late_responses`. |
| times out native companion requests and removes displayed numbers | not ported. The Rust request cancels after five seconds and then awaits the provider. The fixture does not advance the timeout while a native request is outstanding. |
| keeps successful windows when a later fetch fails | `replays_refreshes_errors_backoff_and_model_switches` checks retained nonexpired windows after a failed refresh. |
| detaches stale requests and protects the latest provider cache | `cancels_superseded_requests_and_rejects_late_responses` checks stale generations and the latest selected provider. |
| aborts active host requests when cleared | `shutdown_aborts_and_joins_probes_and_closes_late_views` for active usage services, and `cancels_superseded_requests_and_rejects_late_responses` for pending model work. The registered extension uses session cancellation rather than a public controller `clear`. |
| throttles unforced refreshes to one request per 30 seconds | `replays_refreshes_errors_backoff_and_model_switches` includes requests separated by 1 ms and 30 seconds. |
| backs off after HTTP 429, including forced refreshes, and honors Retry-After | `replays_refreshes_errors_backoff_and_model_switches` includes forced requests inside and at the end of `retryAfterMs`. |
| restores the last successful usage from a shared store after clear | not ported. The optional shared store belongs to a separately constructed TypeScript controller; Rust has only session-local state. |
| reads validated usage from host persistence and writes updates back | not ported. There is no injectable subscription persistence adapter in the registered Rust extension. |
| keeps missing credentials local across provider switches | not ported. `replays_refreshes_errors_backoff_and_model_switches` checks missing-credential output. There is no shared store to inspect for leaked credentials. |
| does not fall back to windows whose reset time has passed | `replays_refreshes_errors_backoff_and_model_switches` filters expired Claude windows on fallback. |
| clears usage for unsupported models | `replays_refreshes_errors_backoff_and_model_switches` switches to an unsupported provider. |

## Not ported

The map gives the reason for each entry.

- `generic.test.ts`: coalesces blocked publishing, snapshots caller data, and monotonically updates revisions
- `generic.test.ts`: removes disappeared numeric statuses rather than publishing fabricated values
- `runtime.test.ts`: retries an uncommitted data projection without polling Git again
- `subscription.test.ts`: normalizes Codex rate windows and additional limits
- `subscription.test.ts`: detects supported providers and prioritizes model-specific windows
- `subscription.test.ts`: times out native companion requests and removes displayed numbers
- `subscription.test.ts`: restores the last successful usage from a shared store after clear
- `subscription.test.ts`: reads validated usage from host persistence and writes updates back
- `subscription.test.ts`: keeps missing credentials local across provider switches

## Differences from TypeScript

- Rust exposes the registered extension, not the standalone TypeScript controller, presentation-host or shared subscription-store factories. Git details do not expose the private refresh timestamp through the view. Rust only builds shared Codex windows because the registered TypeScript extension removes labeled additional limits before publishing. Helper consumers cannot request those additional limits or a separately sorted list from this crate.
- A single worker owns its view and coalesces updates to the pending session context. Rust serializes UI operations and waits for pending operations and the final close at shutdown. It does not offer a custom publisher that returns `false` and retries after a second, or a separately injectable cleanup lease. Publication errors still terminate the worker and return a sanitized error on shutdown.
- Dates in string inputs use RFC 3339 parsing rather than JavaScript's permissive `Date` constructor. Process timestamp parsing requires a complete integer; Rust does not use JavaScript `parseInt` on malformed Git output. Splitting repository names accepts both path separators, independent of the host platform.
- Subscription records live in one extension registration. The optional shared and persistent store in the TypeScript helper is not part of the default registration. The fixtures check published rows and statuses, not internal display names, callbacks or mutable snapshots.
