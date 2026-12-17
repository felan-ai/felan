# Felan models

`ModelRegistry::load(agent_dir)` reads `models.json` and `auth.json` from the directory the host supplies. Inspect `diagnostics()` after loading. `find` takes a provider and model ID. `resolve_reference` accepts a bare ID or a qualified ID. `get_api_key_and_headers` reads the current credentials without writing the credential file. Model definitions have no resolved credentials.

Pass a registry as a `StreamFn` to use its credentials and the simple completions options. `OpenAiCompletions` also implements `StreamFn` for callers that supply their own key or authorization header. `stream_full` uses provider options without the simple option defaults. The Tokio runtime must be running when starting an HTTP stream. Consume `AssistantMessageEventStream` with `StreamExt::next` or await `result()` for the final `AssistantMessage`. For a replacement provider or a test double, `AssistantMessageEventStream::channel()` returns the event sender and stream. A terminal event also resolves the result. The host can install or replace its fallback with `set_default_stream_fn`.

Request hooks run before serialization, after receipt of HTTP headers, and after the SDK-equivalent normalization of each provider chunk. In particular, choices without a `finish_reason` have `finish_reason: null` by the time the chunk hook sees them. A payload hook must return `Some(value)` to replace the body.

## Reference cases

Run `node tests/generate.mjs` and `node tests/generate-registry.mjs` in this crate with the built Pi 1.10.0 dependencies and Node 22.23.4. The first script starts a loopback capture server. The second uses a temporary agent directory and disables model network access. Neither starts Felan. From the repository root, run `cargo test -p felan-models` to replay the saved results without Node.

`tests/matrix.json` records 57 cases, including 55 HTTP requests and 236 assistant events. Some setup failures produce no request, and retries produce more than one. The tests compare the method, path, every header, UTF-8 body bytes, response-hook statuses, chunk-hook values, event sequence and final message. `model-metadata-in-hooks` checks the model JSON round trip and verifies that the request hooks receive the same model with its `rank` and `label`. The OpenRouter fixtures replay a recorded reasoning signature in the next request and distinguish malformed empty stops from other native stop reasons.

| Cases | What they compare |
| --- | --- |
| Text and usage | System prompt, multi-turn history, Unicode and control characters, empty strings and arrays, cached and reasoning tokens, response model and ID |
| Transcript replay | Images with and without vision, orphan calls, tool results, normalized cross-model IDs, numeric argument keys, system sections and mid-conversation tool declarations |
| Tools | Nested strict schemas, unsupported required strict mode, grammar calls and interleaved calls with split argument text, repaired escapes, partial and non-object arguments |
| Reasoning and caching | Budget clamping, context margins, signatures and opaque replay, OpenRouter billing and native stop reasons, session affinity, long retention, sampling overrides, DeepSeek, Zai, Together, Baseten and Qwen formats |
| Completion and failure | Stop, end, length, tool calls, legacy function call, missing and optional finish reasons, unknown reasons, content filter, network error, malformed SSE JSON and SSE error events |
| Transport | HTTP 400, 403 and 500, 429 retry then success, disabled retry, excessive retry delay, cancellation before send, after start and during a text delta |
| Options and headers | Full and simple options, missing credentials, authorization supplied as a header, case-insensitive overrides and removal, Copilot image headers, payload replacement and plain JSON POST retry |

The host port differs between runs. The test verifies the actual host and port against the listener before substituting the recorded port marker. It compares all other headers unchanged on the recording platform. On a different platform it substitutes the host OS and architecture in the reference runtime headers and user agent. No header is excluded. It normalizes the assistant start timestamp and duration, not token counts, costs, IDs or content.

`tests/registry.json` covers four models on three custom providers, a provider ID containing a slash, model overrides, defaults, key and header templates, stored credential rotation, exact reference resolution and setup errors. The registry generator also exports Pi's `ModelsConfigSchema`. `tests/pi-usage.json` covers the separate JSON POST helper's usage conversion.

[Pi 1.8.0 recording changes](recording-changes.md) records the historical case changes across the chat adapters. The current recorders import Pi 1.10.0 from `original/`.

## Scope and known differences

- This crate implements custom chat completions. It has no OAuth, built-in catalogs, credential writes, virtual models, CLI fuzzy matching or scope patterns. It reads literal and environment-backed config values. It does not execute `!command` credentials or headers.
- Pi's JavaScript partial messages are live objects. Rust emits owned snapshots taken at emission. The generator records Pi events at `push`, before later chunks can mutate them. Holding many updates can use more memory in Rust.
- Rust uses reqwest, native TLS, SSE and a cancellation token instead of Node fetch and `AbortSignal`. The reference client identification headers describe Pi 1.10.0, OpenAI JS 7.59.0 and Node 22.23.4 for wire compatibility. Rust accepts an optional reqwest client. It does not load ambient OpenAI organization or project headers. Supply those as provider or request headers. By default Rust only follows same-origin redirects. OS connection and TLS error details and randomized backoff durations need not match Node.
- The registry validates against the exported schema. Invalid configuration diagnostics do not reproduce the TypeBox or V8 error wording. Credential reads do not participate in Pi's file locks. A failed parse retains the last valid credential snapshot.
- The partial argument parser supports incomplete objects, arrays, strings and scalars. Some malformed argument syntax errors use serde rather than V8 wording. Rust strings cannot contain isolated UTF-16 surrogate code units, including a partial escaped surrogate pair. Rust JSON parsing also inherits `felan-json`'s limit on out-of-range numbers. The fixtures cover valid Unicode, malformed SSE, malformed tool arguments and repairable string escapes, not every malformed provider record.
