# Session insights

Load `InsightsExtension` with `felan_extension::Runner::load`. Bind `SESSIONS_HISTORY_SERVICE` and the package's portable UI. The extension registers `/insights`, its argument completion callback, and two `session_shutdown` handlers. It registers no tools, capabilities, configuration or prompt text.

The command lists provider-visible sessions in pages and pins each history read to the revision returned by its first page. It retries stale listings and reads up to three times. It reports per-session read failures without hiding the sessions it could read. The scan uses the agent runtime to read and write `insights/session-meta/*.json`, keyed by parser version and listing metadata. It prunes unreferenced cache files only after a complete scan. The report counts shared transcript entries once and groups retained child work under its root.

Reports go in `insights-reports/` in agent storage. The command writes `felan-insights.html` and optionally `felan-insights.md`. It opens the portable dashboard by default. `--no-open` writes the files without presenting the dashboard. The dashboard can change the range, search and page through sessions, or close. Its bounded JSON data includes one page of session rows. Clients can render the Markdown fallback if the JSON exceeds the data limit.

`assets/report.js`, `assets/report.css` and `assets/favicon.txt` are the three decoded exports of `packages/ext-insights/dist/generated/report-app.js`. Rust embeds them with `include_bytes!`. No bundler or JavaScript runtime is needed to write a report.

## Not ported

- The Rust daemon cannot route a form to the local host console. The dashboard's browser action asks `can_request` for `Audience::Host`. If the host returns false, the dashboard reports that a local console is required. It does not submit a session form or run an opener. The host needs to advertise and route host forms only to its local console, and return the console's answer or cancellation to the requesting extension. Tests use a fake host and runtime to cover the supported case and literal argv. The default local report save and dashboard do not need this host change.
- The JavaScript factory for custom `InsightsHost` providers is not part of the compiled extension. It supported direct or streamed transcript text and an optional injected savings calculation. The registered TypeScript extension and this Rust extension both use the structured `SessionsHistory` path and do not supply savings. The embedded application still has the savings view. The Rust HTML renderer can embed a savings field.
- The report app and its browser formatting helpers remain JavaScript in the embedded bundle. Rust does not reimplement or exercise those helpers in a browser.

## Compatibility limits

- Timestamps use RFC 3339 and ISO dates rather than V8's permissive `Date` parser. Hour buckets use the host time zone detected on first use and fall back to UTC if it cannot be detected. The export and model-efficiency sections use one generation timestamp per report instead of two separate clock reads.
- The extension uses Rust errors, which do not preserve JS error classes. The Rust UI binding serializes status objects in its typed field order. The status IDs, values, messages and lifecycle match the original.
- Rust stores valid Unicode strings. It cannot represent unpaired UTF-16 surrogates. UTF-16 cursor and file name length limits, and UTF-8 data and text limits, still apply.
- Neither verification generator starts a daemon or a client. The Rust test checks command and view behavior through fake services, runtime storage and UI. Real host-console routing, real browser launch and Windows runtime execution are unverified.

## Verification

Run `node rust/crates/felan-ext-insights/tests/generate.mjs` and `node rust/crates/felan-ext-insights/tests/pure.mjs` from the repository root to verify the fixtures against the built TypeScript package. Add `--write` to regenerate a fixture from the original. The generators set disposable home, agent and temporary directories. `pure.mjs` runs original test bodies against the built modules, records the arguments and records each return value, digest or error. `generate.mjs` loads the registered package into a recording host and records command registration, completions, hook replies, history requests, notifications, status changes, documents, host forms and report and cache writes. The large dashboard case compares SHA-256 digests of the TypeScript payload rather than checking in thousands of transcript rows. Rust compares saved cache bytes, report shells, document JSON and pure function outputs using `felan-json`. Status objects compare field values because the host interface types them. Independent cache writes compare paths and digests, not write order.

From `rust/`, run `cargo-fmt fmt -p felan-ext-insights`, `cargo-clippy clippy -p felan-ext-insights --all-targets -- -D warnings`, and `/opt/homebrew/bin/cargo test -p felan-ext-insights`. Set `CARGO_TARGET_DIR` to an isolated build directory. The checked-in fixtures work without Node. The two live checks print a skip reason if Node, the built packages, or the pure generator's TypeScript test dependencies are missing.

## TypeScript test map

The table lists the cases in `packages/ext-insights/test/` in source order. The parameterized cases in `index.test.ts` have one row per argument. `recorded_pure_typescript_cases` replays the original test by its file and exact name in `tests/fixtures/pure.json`. The command, UI and cache cases are keyed by `name` in `tests/fixtures/extension.json` and replayed by `recorded_extension_scan_and_actions` unless the table names a different Rust test.

### `analytics.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| returns zeros and empty arrays for no sessions | `recorded_pure_typescript_cases` |
| computes totals correctly | `recorded_pure_typescript_cases` |
| maps session to correct date in dailyStats | `recorded_pure_typescript_cases` |
| buckets activity cost by activity date | `recorded_pure_typescript_cases` |
| counts each session once per active day rather than once per message | `recorded_pure_typescript_cases` |
| creates projectStats from cwd basename | `recorded_pure_typescript_cases` |
| serializes startTime and endTime as ISO strings in sessions output | `recorded_pure_typescript_cases` |
| computes average session duration correctly | `recorded_pure_typescript_cases` |
| puts top tools in descending order | `recorded_pure_typescript_cases` |
| sums messages across sessions | `recorded_pure_typescript_cases` |
| groups same-day sessions in dailyStats | `recorded_pure_typescript_cases` |
| separates sessions on different days in dailyStats | `recorded_pure_typescript_cases` |
| sorts sessions chronologically before processing | `recorded_pure_typescript_cases` |
| counts modelSwitchCount for sessions with >1 model | `recorded_pure_typescript_cases` |
| aggregates model stats across sessions | `recorded_pure_typescript_cases` |
| filters out models with zero tokens from modelStats | `recorded_pure_typescript_cases` |
| limits topTools to 10 entries | `recorded_pure_typescript_cases` |
| accumulates hourlyDistribution across sessions | `recorded_pure_typescript_cases` |
| returns zero rage stats when no hits | `recorded_pure_typescript_cases` |
| counts total rage hits across sessions | `recorded_pure_typescript_cases` |
| counts unique messages with swears (not unique words) | `recorded_pure_typescript_cases` |
| groups hits by model | `recorded_pure_typescript_cases` |
| groups hits by hour | `recorded_pure_typescript_cases` |
| returns byHour with all 24 buckets | `recorded_pure_typescript_cases` |
| ranks topWords by frequency | `recorded_pure_typescript_cases` |
| skips hits with hour -1 from byHour (unknown timestamp) | `recorded_pure_typescript_cases` |
| computes model efficiency summaries | `recorded_pure_typescript_cases` |

### `cli.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| uses the current no-arg defaults | `recorded_cli` |
| parses supported flags | `recorded_cli` |
| parses -r as a refresh alias | `recorded_cli` |
| rejects unknown flags | `recorded_cli` |
| rejects unexpected positional arguments | `recorded_cli` |
| rejects missing --since values | `recorded_cli` |
| rejects invalid --since values | `recorded_cli` |
| returns undefined without a since filter | `recorded_cli` |
| computes the day cutoff | `recorded_cli` |
| returns supported flags | `recorded_cli` |
| filters by the current token | `recorded_cli` |

### `dashboard.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| matches computeAnalytics totals for the selected range | `recorded_pure_typescript_cases` |
| recomputes the same totals from the loaded entries on every range change | `recorded_pure_typescript_cases` |
| round-trips through the encoded data value and rejects malformed payloads | `recorded_pure_typescript_cases` |
| sanitizes hostile names and keeps Markdown free of raw HTML and links | `recorded_pure_typescript_cases` |
| keeps the encoded payload bounded by one session page for a large three-year history | `recorded_pure_typescript_cases` |

### `index.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| requires a configured session service before registering commands | `registration_requires_only_history` |
| registers the bounded insights command and reports an empty range | `empty-range`, `registration_requires_only_history` |
| forwards runtime and cancellation to the provider and prefers entries | `cold-warm-refresh-and-prune`, `closing_joins_provider_and_keeps_cache` for the registered structured provider. The custom factory injection is not ported. |
| forwards runtime and cancellation to the provider and prefers lines | Not ported. Only the custom factory accepts a streamed text source. |
| writes the HTML report without presenting the dashboard when --no-open is given | `cold-warm-refresh-and-prune` |
| counts turns from resumed roots and retained agents inside --since | `shared-root-and-copy` |
| publishes generic notifications and reads shared history without native UI or feature services | `dashboard-actions`, `registration_requires_only_history` |
| reports sessions it could not read and still builds the report from the rest | `skip-diagnostic`, `skip-unparseable`, `reject-cross-session` |
| names inaccessible when the session listing itself cannot be read | `inaccessible-list` |
| names oversize when the session listing itself cannot be read | `oversize-list` |
| stops with one warning when the calling session becomes unavailable while listing | `unavailable-list` |
| aborts and joins an active command before disposing its shared-service scope | `closing_joins_provider_and_keeps_cache` |
| stops and closes a streaming source before collecting more than 64 MiB | Not ported. The registered extension consumes bounded structured history from the host, not a byte stream. |
| closes a stream on cancellation without asking for another line | Not ported. The registered extension has no alternate streaming provider. `closing_joins_provider_and_keeps_cache` covers cancellation of a structured read. |
| reads cold sessions through history only and serves a warm scan entirely from the cache | `cold-warm-refresh-and-prune` |
| shows scanning progress while sessions load and removes it at the end | `cold-warm-refresh-and-prune`, `closing_joins_provider_and_keeps_cache` |
| prunes cache files that no listed session references after a complete scan | `cold-warm-refresh-and-prune` |
| removes the progress status and keeps the cache when a scan is cancelled | `closing_joins_provider_and_keeps_cache` |
| stops after an unavailable read, including when its warning fails: false | `stop-unavailable-read` |
| stops after an unavailable read, including when its warning fails: true | `stop-unavailable-warning-fails` |
| counts unparseable transcripts in the skipped notice | `skip-unparseable` |
| counts entries that a fork or clone copied from its parent once | `shared-root-and-copy` |

### `markdown.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| renders factual report sections | `recorded_pure_typescript_cases` |
| does not render arbitrary session transcript fields | `recorded_pure_typescript_cases` |

### `open-report.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| opens the report with literal argv after host confirmation | `recorded_open_requires_literal_host_confirmation` |
| does not open a report without host confirmation | `recorded_open_requires_literal_host_confirmation` |
| reports an opener failure | `recorded_open_requires_literal_host_confirmation` |
| keeps exit code 1 as a failure on POSIX | `recorded_open_requires_literal_host_confirmation`, `opener_exit_codes` |
| accepts Explorer exit code 1 without treating spawn errors or termination as success | `opener_exit_codes` |

### `parser.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| returns null for a file with no valid session start | `recorded_pure_typescript_cases` |
| parses a minimal valid session | `recorded_pure_typescript_cases` |
| uses filename as id when session event has no id | `recorded_pure_typescript_cases` |
| computes duration from first to last event timestamp | `recorded_pure_typescript_cases` |
| aggregates token usage from assistant messages | `recorded_pure_typescript_cases` |
| slices a resumed session by assistant-turn timestamps | `recorded_pure_typescript_cases` |
| tracks model changes and links them to token usage | `recorded_pure_typescript_cases` |
| counts tool calls from content items | `recorded_pure_typescript_cases` |
| detects tool errors and sets hasError | `recorded_pure_typescript_cases` |
| detects rage hits in user messages | `recorded_pure_typescript_cases` |
| does not detect rage in assistant messages | `recorded_pure_typescript_cases` |
| skips malformed JSON lines without crashing | `recorded_pure_typescript_cases` |
| extracts deterministic timing and activity metadata | `recorded_pure_typescript_cases` |
| extracts file, language, git, interruption, and tool-error metadata without storing transcript text | `recorded_pure_typescript_cases` |
| keeps rage hits and thinking-level changes when a range slices the session | `recorded_pure_typescript_cases` |
| includes cache writes in token totals when totalTokens is absent | `recorded_pure_typescript_cases` |
| counts assistant messages per model, not model_change events, before and after slicing | `recorded_pure_typescript_cases` |
| charges tool errors to the model that made the call | `recorded_pure_typescript_cases` |

### `rage.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| returns empty array for clean text | `recorded_pure_typescript_cases` |
| detects a single swear word | `recorded_pure_typescript_cases` |
| detects multiple swear words in one message | `recorded_pure_typescript_cases` |
| is case-insensitive | `recorded_pure_typescript_cases` |
| returns lowercase word regardless of input case | `recorded_pure_typescript_cases` |
| does not match partial words | `recorded_pure_typescript_cases` |
| does match word boundaries correctly | `recorded_pure_typescript_cases` |
| assigns correct groups | `recorded_pure_typescript_cases` |
| detects compound words | `recorded_pure_typescript_cases` |
| counts multiple occurrences of the same word | `recorded_pure_typescript_cases` |
| handles empty string | `recorded_pure_typescript_cases` |
| handles text with only punctuation | `recorded_pure_typescript_cases` |
| is safe to call multiple times (no shared state mutation) | `recorded_pure_typescript_cases` |
| reports the public word list size | `recorded_pure_typescript_cases` |
| has no duplicate words | `recorded_pure_typescript_cases` |
| every entry has a non-empty word and group | `recorded_pure_typescript_cases` |

### `report-utils.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| uses compact notation without exposing floating-point noise | Not ported. The formatter runs in the embedded JavaScript bundle. |
| groups integer counts | Not ported. The formatter runs in the embedded JavaScript bundle. |
| formats USD values with grouping, precision, and negative values | Not ported. The formatter runs in the embedded JavaScript bundle. |
| formats durations and percentages consistently | Not ported. The formatter runs in the embedded JavaScript bundle. |

### `report.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| renders a branded, offline-safe report shell with escaped values | `embedded_report_bytes` |
| labels reports as static snapshots and preserves generation time | `embedded_report_bytes` |
| includes the filterable savings dashboard when savings are available | `embedded_report_bytes` |

### `sessions.test.ts`

| TypeScript case | Rust verification |
| --- | --- |
| lists without checkpoints and pins later pages to the first page revision, without treating a forked root as a child | `cold-warm-refresh-and-prune` |
| preserves the original first-page session timestamp rather than a later message or page timestamp | `cold-warm-refresh-and-prune` checks the pinned revision and exact first-page timestamp in cache bytes. |
| rejects cross-session pages with otherwise identical revision and branch pins | `reject-cross-session` |
| reads paginated entries once and rejects revision drift and duplicate entries | `cold-warm-refresh-and-prune`, `reject-revision-drift`, `reject-duplicate-entry` |
| rejects bad catalogue pagination but marks individual unreadable sessions instead of failing the scan | `repeated-list-cursor`, `skip-diagnostic` |
| retries a listing and a history read that went stale while active sessions were written | `cold-warm-refresh-and-prune` |
| returns structured entries without copying them and keeps text reads identical after a stale retry | `cold-warm-refresh-and-prune` covers ownership of structured entries and the stale retry. The alternate text output is not part of the Rust command path. |
| waits for a cancelled provider read to settle and rejects subsequent use | `closing_joins_provider_and_keeps_cache`, `registration_requires_only_history` |
| presents a dashboard document whose payload parses and declares only the session actions | `dashboard-actions` |
| recomputes the dashboard for a declared range and rejects undeclared or stale ranges | `dashboard-actions` |
| searches and pages sessions through declared actions only | `dashboard-paging` |
| opens the report only after host confirmation and reports declined, unavailable and failed attempts | `dashboard-actions` covers the unsupported host path. `recorded_open_requires_literal_host_confirmation` uses a fake console to cover the other outcomes. |
| fences stale, foreign and closed actions | `dashboard-actions` |
| joins late presentation creation and reports handle cleanup failures | `closing_joins_late_presentation_and_returns_close_error` |
| uses runtime storage and refuses report path traversal | `recorded_extension_scan_and_actions`, `report_paths_confined` |
