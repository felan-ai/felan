# Anthropic Messages

`AnthropicMessages::default()` implements `felan_models::StreamFn` for `anthropic-messages`. Pass a resolved `Model`, a `Context` and `StreamOptions`. The caller supplies an API key, OAuth bearer token, authorization headers or workload identity settings. The tests do not need an Anthropic account.

`stream` applies the simple reasoning budget and context limits. `stream_full` takes an additional `AnthropicOptions` for explicit thinking, display, effort, metadata and continuation settings. The payload hook sees the provider parameters, including `betas`. The adapter moves `betas` into an HTTP header before encoding the body. `on_response` runs for HTTP errors as well as success. `on_provider_stream_event` runs before the adapter consumes each recognized SSE event.

OAuth requests use Claude Code tool names by default. To preserve tool names without changing OAuth authentication, set `AnthropicMessages::default().with_claude_code_tool_names(false)`. Both streams use that adapter default. A `stream_full` request can override it with `AnthropicOptions::claude_code_tool_names = Some(true)` or `Some(false)`. The switch has no effect on other authentication methods.

Reuse the adapter across turns. Clones share a connection pool, thread cursors and the sessions that exceeded strict tool limits. `clear_session(Some(id))` releases the two session records. `clear_session(None)` clears all records. The adapter keeps at most 10,000 entries in each store. A request can reuse a previous message ID only once and only when its input prefix and fixed request fields match. A recognized thread rejection resends the full history. A strict tool limit rejection downgrades preferred strict tools, never required strict tools.

## Workload identity

For the native `anthropic` provider, pass the five `ANTHROPIC_*` workload identity variables described in the [auth crate README](../felan-auth/README.md#anthropic-workload-identity) through `StreamOptions::env`. The three required values select federation only when the caller provides no API key or auth header. The adapter exchanges the assertion at the model's base URL and sends the resulting bearer with `oauth-2025-04-20`, using the standard Messages payload rather than the Claude OAuth payload. A Messages 401 invalidates the cached token. It does not add a retry beyond the caller's retry options.

The adapter and its clones share the exchange cache. The default token client rejects redirects and is separate from the Messages client in `StreamOptions::http_client`. Use `AnthropicMessages::with_federation_runtime` to supply a token transport. The host can keep using `ModelRegistry::resolve_auth` and pass its resolved environment through the existing `StreamOptions`.

## Reference tests

`tests/matrix.rs::pi_matrix` runs a loopback HTTP server and replays `tests/matrix.json`. It compares the POST method, path, every header and exact UTF-8 request body. The 123 cases record 123 requests and 508 events. `plain UTF-8 text` checks the default detailed user agent. `identity version override` checks an explicit version in detailed mode. The test also checks payload hook arguments, response statuses, provider chunks, push-time assistant events and the final message. Only timestamps, durations, the verified listener port and platform-specific client identification vary between machines.

The matrix includes:

- Text, images, system prompt changes, tool results, missing results, and history from another provider.
- Budget-based and adaptive thinking, signed and redacted blocks, all supported effort levels and context limits.
- Tool schemas, OAuth tool names and overrides, native tool changes, parallel calls and partial or malformed arguments.
- Cache retention and breakpoints, session affinity, thread creation and continuation, rejected threads and preferred strict tool downgrades.
- Token usage on start and delta, one-hour cache writes, pricing tiers, fallback model pricing and stop reasons.
- HTTP 400, 401, 429, 500 and overload errors, successful retry, excessive retry delay, streaming errors, malformed and repairable SSE, premature EOF, and cancellation before send and during a delta.

From the repository root, run `/opt/homebrew/bin/cargo test --locked -p felan-models-anthropic`. Replay does not invoke Node or contact a remote service. Regenerate with `sh crates/felan-models-anthropic/tests/regenerate.sh`. Regeneration requires Node 22.23.4 and the installed Pi 1.10.0 package. It runs the original adapter against a loopback server and records each event before Pi can mutate its message. It skips with a message if Node or the Pi package is missing. Do not edit the recorded output by hand.

`tests/federation.rs` replays nine cases with 17 turns, 22 requests and 59 stream events. It checks both endpoints on loopback, including the grant body, bearer and beta headers, file rotation, reuse, refresh, request failures and auth precedence. Run `node tests/record-federation.mjs` in this directory with Node 22.23.4 to check reproducibility. Add `--write` to regenerate the federation fixture. The script redirects no requests and deletes its temporary files.

## Scope and known differences

- The host owns credential lookup, OAuth refresh and storage, model catalogs and daemon registration. Federation only reads the projected identity file selected by the host. It does not read Anthropic profiles or inject ambient environment settings. The Rust client does not accept a JavaScript SDK client.
- Federation caches belong to adapter instances and their clones. The token exchange uses the auth transport deadline and rejects redirects. Malformed token replies and file and network failures can have different diagnostics. A late 401 cannot discard a token that a concurrent refresh already replaced.
- Events hold owned messages as they were when the adapter pushed them. Pi listeners can otherwise observe later mutations on earlier events. This follows ADR-022.
- Session state belongs to the adapter and its clones, not a process-wide module. Independently constructed adapters cannot continue each other's threads or inherit another adapter's strict tool downgrade.
- The default HTTP client follows only same-origin redirects. Network and TLS errors do not reproduce the Node cause chain. Random retry backoff is not deterministic. Explicit retry delays support milliseconds, seconds and HTTP dates, not every date string Node can parse. Identification headers mirror Node 22.23.4 and the Anthropic SDK 0.129.0 on the host platform.
- Rust strings cannot contain isolated UTF-16 surrogates. Out-of-range JSON numbers and some syntax errors use the Rust parser's behavior. Malformed provider records that violate the Messages schema are not exhaustively covered.
