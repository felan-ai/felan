# Anthropic Messages

`AnthropicMessages::default()` implements `felan_models::StreamFn` for `anthropic-messages`. Pass a resolved `Model`, a `Context` and `StreamOptions`. The caller supplies the API key, OAuth bearer token or authorization headers. Neither the adapter nor its tests need an Anthropic account.

`stream` applies the simple reasoning budget and context limits. `stream_full` takes an additional `AnthropicOptions` for explicit thinking, display, effort, metadata and continuation settings. The payload hook sees the provider parameters, including `betas`. The adapter moves `betas` into an HTTP header before encoding the body. `on_response` runs for HTTP errors as well as success. `on_provider_stream_event` runs before the adapter consumes each recognized SSE event.

Reuse the adapter across turns. Clones share a connection pool, thread cursors and the sessions that exceeded strict tool limits. `clear_session(Some(id))` releases the two session records. `clear_session(None)` clears all records. The adapter keeps at most 10,000 entries in each store. A request can reuse a previous message ID only once and only when its input prefix and fixed request fields match. A recognized thread rejection resends the full history. A strict tool limit rejection downgrades preferred strict tools, never required strict tools.

## Reference tests

`tests/matrix.rs::pi_matrix` runs a loopback HTTP server and replays `tests/matrix.json`. It compares the POST method, path, every header and exact UTF-8 request body. The 113 cases record 113 requests and 458 events. The test also checks payload hook arguments, response statuses, provider chunks, push-time assistant events and the final message. Only timestamps, durations, the verified listener port and platform-specific client identification vary between machines.

The matrix includes:

- Text, images, system prompt changes, tool results, missing results, and history from another provider.
- Budget-based and adaptive thinking, signed and redacted blocks, all supported effort levels and context limits.
- Tool schemas, OAuth tool-name casing, parallel calls, incomplete JSON deltas and malformed final arguments.
- Cache retention and breakpoints, session affinity, thread creation and continuation, rejected threads and preferred strict tool downgrades.
- Token usage on start and delta, one-hour cache writes, pricing tiers, fallback model pricing and stop reasons.
- HTTP 400, 401, 429, 500 and overload errors, successful retry, excessive retry delay, streaming errors, malformed and repairable SSE, premature EOF, and cancellation before send and during a delta.

From `rust/`, run `/opt/homebrew/bin/cargo test -p felan-models-anthropic`. Replay does not invoke Node or contact a remote service. Regenerate with `sh crates/felan-models-anthropic/tests/regenerate.sh`. Regeneration requires Node 22.23.4 and the installed Pi 1.7.0 package. It runs the original adapter against a loopback server and records each event before Pi can mutate its message. It skips with a message if Node or the Pi package is missing. Do not edit the recorded output by hand.

## Scope and known differences

- Credential lookup, workload federation, token exchange and refresh, storage, the model catalog and daemon registration belong to the host. This crate does not load credential files or accept an injected JavaScript SDK client. A caller can inject a `reqwest::Client` for HTTP transport.
- Events hold owned messages as they were when the adapter pushed them. Pi listeners can otherwise observe later mutations on earlier events. This follows ADR-022.
- Session state belongs to the adapter and its clones, not a process-wide module. Independently constructed adapters cannot continue each other's threads or inherit another adapter's strict tool downgrade.
- The default HTTP client follows only same-origin redirects. Network and TLS errors do not reproduce the Node cause chain. Random retry backoff is not deterministic. Explicit retry delays support milliseconds, seconds and HTTP dates, not every date string Node can parse. Identification headers mirror Node 22.23.4 and the Anthropic SDK 0.129.0 on the host platform.
- The typed `StreamOptions` does not contain Pi's `metadata` or `disableContinuation` fields. Use `stream_full` for those options. Rust strings cannot contain isolated UTF-16 surrogates. Out-of-range JSON numbers and some syntax errors use the Rust parser's behavior. Malformed provider records that violate the Messages schema are not exhaustively covered.
