# Mistral Chat Completions

`MistralConversations` implements `felan_models::StreamFn` for `mistral-conversations`. Pass a resolved `Model`, its `Context` and `StreamOptions`. Start the stream inside a Tokio runtime. Consume events with `StreamExt::next` or await `result()` for the final message. Cancel a request with `StreamOptions::signal`.

`StreamFn::stream` applies the simple API's context limit and model thinking map. `stream_full` takes `MistralOptions` for explicit `prompt_mode` and `reasoning_effort` and does not apply the context limit. Both forms use `StreamOptions::tool_choice`, `temperature`, `session_id` and `cache_retention`. The payload hook sees Pi's parameters before conversion to snake case. The response and provider chunk hooks run before the adapter consumes those responses.

Pi 1.10.0 sends `POST /v1/chat/completions` relative to the model's base URL with `fetch`, not a vendor SDK. It does not retry HTTP errors or interrupted streams. The Rust adapter also makes no retry based on `max_retries` or `max_retry_delay_ms`. Its timeout covers the wait for response headers. A session ID sets `prompt_cache_key` and `x-affinity` unless retention is `none`. An explicit affinity header, including a request override that removes it, wins over the generated header.

## Credentials

The adapter needs a nonempty `StreamOptions::api_key`. It sets `Authorization: Bearer <key>`, then applies model headers and request headers. An authorization header can replace or remove the generated header, but on its own does not satisfy the key check. A missing key throws synchronously on the simple path and yields an error event on the full path. The original does not sign requests.

The original adapter reads only the resolved key. In Pi 1.10.0 the built-in provider recognizes an explicit request key, a stored `api_key` credential, and `MISTRAL_API_KEY`. The login prompt writes the stored key. A request `env` entry takes precedence over the ambient environment. The built-in provider has no OAuth or file-discovery method of its own. See `pi-ai/dist/api/mistral-conversations.js:21-34,65-73,209-222`, `providers/mistral.js:5-12`, `models.js:435-462` and `auth/resolve.js:14-44`, `auth/helpers.js:7-29`, `auth/context.js:19-24` in the same distribution.

The host owns storage and resolution. Pi coding agent also accepts a runtime key and a provider key from configuration or an extension. Configured or stored key values can use literals, environment templates or `!` commands. Extensions can supply their own OAuth implementation, but the built-in Mistral provider has none. See `pi-coding-agent/dist/core/model-runtime.js:424-429`, `auth-storage.js:217-224,377-384`, `provider-composer.js:226-228,245-253,285-315` and `resolve-config-value.js:116-129` in the same `core/` directory.

This crate does not open credential files, read `MISTRAL_API_KEY`, run a credential command, prompt for login, or exchange OAuth tokens. All these sources deliver the same resolved key at the adapter boundary. The recorder uses Pi's resolver with in-memory synthetic credentials to exercise the built-in sources, then passes the resolved key to the adapter. The Rust replay uses the resolved key as input. Daemon registration is separate.

## Record and check

From the repository root, regenerate the fixtures with Node.js 22.23.4 and the installed Pi 1.10.0 package:

```sh
sh crates/felan-models-mistral/tests/regenerate.sh
sh crates/felan-models-mistral/tests/regenerate.sh --stdout | cmp crates/felan-models-mistral/tests/matrix.jsonl -
```

The recorder starts a loopback listener. It restricts its requests to that listener, refuses redirects and uses synthetic keys. It captures events as Pi pushes them, before later deltas can mutate their messages. Do not edit the recording by hand.

From the repository root, replay without Node, credentials or remote servers:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/p7 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-models-mistral --check
cargo-clippy clippy -p felan-models-mistral --all-targets -- -D warnings
cargo test -p felan-models-mistral -- --nocapture
```

The matrix has 201 cases, 192 HTTP requests and 936 assistant events. `basic` checks the default detailed user agent. `identity NVIDIA` checks an explicit version with the default user agent mode. It checks the method, path, headers and exact request body. It also checks payload, response and chunk hooks, every event at push time, and the final message or synchronous error. Timestamps, durations, the verified listener port, and the OS and architecture in Pi's standard user agent vary between runs. The request comparison omits the transport headers `connection`, `accept-language` and `sec-fetch-mode`.

The 111 catalog cases cover all 22 Mistral chat models, including a separate image request to `zai-glm-5-4` with reported token usage. They use default thinking plus each explicit level for reasoning models. They pass image and tool input and use the catalog's context windows, output limits and effort maps. None of the 22 models has a `compat`, `promptCache`, `samplingParams` or `samplingParamsByThinkingLevel` field. Synthetic cases check `supportsStrictMode` and `supportsMidConvoSystemMessages`, system and tool updates, foreign model history, caching, header overrides, tool choice, invalid payloads, usage variants, SSE framing, malformed events, interruption and cancellation.

## Limits

- The default HTTP client follows only same-origin redirects. This avoids forwarding an API key in custom headers or a session ID to a different origin. Node fetch can follow cross-origin redirects. Reqwest supplies its own HTTP connection handling. The crate does not reproduce Node socket and TLS internals or accept a JavaScript fetch callback. Callers can inject a `reqwest::Client`.
- Events use the shared `SnapshotText` type for text and thinking. They keep the message as it was when the adapter pushed them. Pi listeners otherwise retain the same mutable message. The shared message type still owns each tool argument object.
- Requests use the Rust typed model and message contract. Arbitrary malformed JavaScript input, non-string response IDs, missing tool names in provider chunks, isolated UTF-16 surrogates, and numbers outside the JSON parser's `f64` range do not always have the same behavior. Some syntax errors use the Rust parser's diagnostic. Invalid header errors do not print the value.
- No live endpoint, TLS account, daemon integration or other catalog adapter was tested here. [SURVEY.md](SURVEY.md) describes the six separate APIs.
