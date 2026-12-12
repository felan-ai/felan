# Felan Responses adapters

`OpenAiResponses` implements `felan_models::StreamFn` for `openai-responses`, `azure-openai-responses` and `openai-codex-responses`. Pass a resolved `Model`, a `Context` and caller-supplied credentials. Start the stream inside a Tokio runtime. Consume `AssistantMessageEventStream` with `StreamExt::next`, or await `result()` for the final message. A terminal error event also resolves the message.

`StreamFn::stream` uses Pi's simple options and accepts transport, service tier and text verbosity through `StreamOptions`. `stream_with_options` also accepts `ResponsesOptions`, which can set a connection timeout. Use `stream_full` for provider-specific options such as reasoning summary and Azure deployment overrides. Full options do not apply the simple API's context-based output token cap. A missing credential is a synchronous error for the simple API and an error event for the full API.

Use `StreamOptions::api_key` for an OpenAI key, Azure key or Codex access token. OpenAI Responses also accepts an explicit authorization header. Codex reads `chatgpt_account_id` from the supplied token to set the account header. This is not token verification. The server authenticates the request. The adapter does not read a credential file or obtain or refresh tokens.

## Codex transport

- `sse` posts a zstd-compressed body to the Codex Responses endpoint.
- `websocket` sends the full request in a `response.create` frame. A session can reuse an idle socket.
- `websocket-cached` and explicit `auto` send `previous_response_id` and the new input items when the request settings and transcript prefix match the last turn. The output-token limit may change between turns. With no explicit transport Pi tries a WebSocket but does not enable delta requests. Rust follows that distinction.
- A transport failure before output starts can fall back to SSE. Later turns on that cached session use SSE too. Once output has started a broken connection fails the stream rather than replaying the request over HTTP. A missing continuation or a pre-start connection limit can retry once on a fresh socket. Provider errors and callback failures do not trigger SSE fallback.

Keep the adapter or a clone across turns. It retains idle sockets for five minutes and replaces a connection before a new turn when the connection is at least 45 minutes old. `cacheRetention: "none"` disables session reuse. `close_sessions(Some(id))` clears cached connections and fallback state for that session. `close_sessions(None)` clears them for this adapter. To interrupt an in-flight turn, cancel its `StreamOptions::signal`.

## Reference tests

`cargo test -p felan-models-responses` replays the saved data without Node, credentials or remote servers. Run `cargo test -p felan-models-responses -- --include-ignored` to check the recordings against Pi 1.10.0 on Node 22.23.4. The live check does not rewrite the recordings. To regenerate the matrix and WebSocket recordings, run `node tests/generate.mjs` and `node tests/generate-websocket.mjs` from this crate.

`tests/matrix.json` records 119 HTTP cases, 112 requests and 468 assistant events. The Rust test checks each method, path, header and body, including compressed bytes. The recording uses base64 so the comparison does not have to decode and recompress a Codex request. It also checks the provider chunk hook, HTTP response status hook, assistant events and the final message or synchronous exception. Both peers verify the actual listener address before replacing its ephemeral port. OS and architecture identifiers change on a different platform. The comparison normalizes message timestamps and durations.

| Cases | What they check |
| --- | --- |
| Content and history | Unicode text, images and non-vision placeholders, refusals, text phases, opaque reasoning signatures, terminal signature backfill, tool results and foreign-provider history |
| Reasoning and caching | All simple effort levels, provider-native efforts, mid-conversation effort updates, sampling overrides, retention, explicit cache control, long keys and affinity headers |
| Tools | Parallel calls, partial JSON, unfinished calls, grammar input deltas, required strict schemas and incremental tool declarations |
| Billing and completion | Input, output, cached, cache-write and reasoning tokens, price tiers, service tiers, raw stop reasons, length, tool use, content filtering and missing terminal events |
| Transport and failure | HTTP 400, 401, 429 then success, 500, overloaded Codex, usage limits, excessive retry delays, malformed SSE, an unterminated final SSE record, mid-stream errors and cancellation before send and during a delta |
| Routing | Azure deployment and version overrides, Codex account extraction, OpenAI and Copilot headers, OpenRouter attribution and payload replacement |

`tests/websocket.json` records ten turns on a loopback WebSocket server. The replay compares 12 outgoing frame payloads byte for byte, the five upgrade paths and adapter-supplied headers, all 40 assistant events and each final message. It exercises full-context reuse, cached deltas across an output-token limit change, a connection limit retry and resending the full transcript after the server loses the continuation. A separate regression test verifies that changing credentials requires another handshake. No replay connects to a real provider.

`tests/connection-errors.json` records nine loopback failures. Each adapter exercises a refused connection, a TCP reset before HTTP headers and a response header timeout. Run `node tests/generate-connection-errors.mjs --check` to compare against Pi, or omit `--check` to write a new recording when the file does not exist.

## Limits and differences

- Each event holds the message as of the push. Pi listeners otherwise retain a reference to a mutable message. The generators copy at `EventStream.push` under ADR-022.
- `ResponsesOptions` carries adapter-specific options. The daemon dispatches Responses requests to this adapter. There is no model catalog, OAuth flow, daemon wiring or credential storage in this crate.
- A Codex connection and its fallback state belong to an adapter and its clones, not a process-wide JavaScript map. The cache key includes the endpoint and a credential digest as well as the session and account. A changed endpoint or token must establish its own authenticated connection. The adapter does not expose Pi's WebSocket debug counters. Clearing the cache does not cancel active turns.
- Rust uses native TLS and `tokio-tungstenite`. It sends the adapter's authorization, identity, account and beta headers. The WebSocket library supplies its own upgrade headers and nonce. It does not negotiate Node's `permessage-deflate` extension, add browser fetch headers, or use Bun's WebSocket proxy support. An idle peer's close can reach Rust at the next read. Connection diagnostics report native errors rather than JavaScript stacks. Invalid provider events fail the turn without treating a response validation error as a reason to retry over SSE.
- The default HTTP client follows only same-origin redirects. Azure API-key requests do not follow redirects. Rust does not inject ambient OpenAI organization or project headers. Pass them explicitly if needed. Azure resource names must contain only ASCII letters, digits and hyphens. Use `azureBaseUrl` for a custom gateway. Rust uses a reqwest client rather than JavaScript's `fetch`. OS and TLS errors, invalid header diagnostics and randomized retry delays can differ. The compatibility headers identify Pi 1.10.0, OpenAI JS 7.59.0 and Node 22.23.4.
- Rust string values cannot hold isolated UTF-16 surrogates. Out-of-range JSON numbers and some malformed JSON, tool arguments and untyped provider records have different parser diagnostics. The request input and option types describe supported Pi values, not arbitrary JavaScript objects.
- Live accounts, live TLS endpoints, proxy configuration, WebSocket compression and real-time idle and connection age limits are outside the replay. The recorded WebSocket cases check the adapter's headers rather than equating different libraries' upgrade negotiation.
