# Pi messages chat adapter

`PiMessages` implements `felan_models::StreamFn` for `pi-messages`. Pass a resolved `Model`, a `Context` and `StreamOptions` inside a Tokio runtime. Consume the stream with `StreamExt::next` or await `result()` for the final message. Cancel it with `StreamOptions::signal`. `stream_full` takes `PiMessagesOptions { debug: true }` to add `debug=1` to the URL. It otherwise uses the same request and response rules as `stream`.

Pi 1.10.0 uses `fetch` directly for this API. Both adapters send a `POST` to `<baseUrl>/messages` with `{ model, context, options }`. The Rust adapter adds the leading system message that Pi's `Models` adds. It forwards the remaining transcript without converting foreign tool IDs, thinking blocks, images or later system messages. The gateway receives the same reasoning level, token budget and tool choice that the caller supplied. The adapter does not clamp these options or reprice usage. It omits retention when unset, unless the scoped or ambient `PI_CACHE_RETENTION` value is `long`. Pi ignores the retry and timeout options for this API. The Rust adapter also ignores them.

All 40 `pi-messages` entries in the checked-in catalog are Radius chat models. The recorder includes a default request for each model and a request for every entry in each model's thinking map. The catalog has no compatibility flags, model headers or sampling overrides for this API. The adapter does not use a model's limits, pricing, thinking map, cache capabilities, sampling overrides or `compat` to rewrite the request. The Rust catalog test checks the model definitions and their thinking maps, with the gateway origin replaced by loopback.

## Credentials and daemon wiring

The adapter takes a nonempty `StreamOptions::api_key`. It makes `Authorization: Bearer <key>`, then applies `StreamOptions::headers` case insensitively. A request header can replace or remove authorization, but cannot satisfy the key check. The adapter does not read `Model::headers`. Missing credentials produce an error event, even on the simple path.

Pi's Radius provider accepts an explicit request key, a stored `api_key`, `RADIUS_API_KEY` from request-scoped or ambient environment, and the access token from a stored OAuth credential. The API key login prompt saves a stored key. OAuth can use a browser login or a device code. The resolver refreshes stored access tokens that are expired or near expiry. `providers/radius.js:29-35`, `auth/helpers.js:7-29`, `auth/resolve.js:14-44,95-122` and `auth/oauth/radius.js:221-257` describe those sources in the Pi 1.10.0 distribution. The recorder runs the resolver with in-memory synthetic values for explicit, stored, scoped, ambient and OAuth credentials. Rust replays the resolved key.

The coding agent can also supply a runtime key or a key configured through `models.json` or an extension. Configured and stored keys can resolve literals, environment templates or commands. An extension can provide its own OAuth flow. See `pi-coding-agent/dist/core/model-runtime.js:367-382,424-430`, `provider-composer.js:197-215,226-325` and `resolve-config-value.js:116-129`. This crate does not open credential files, look for `RADIUS_API_KEY`, run a credential command, prompt for login or perform OAuth. The host resolves these credentials. Rust already implements Radius OAuth login and refresh in `felan-auth`.

Register `PiMessages` for `"pi-messages"` in the daemon's local model dispatcher. Pass the resolved `Model` with any auth base URL override, the original `Context`, and `StreamOptions` with the resolved bearer key, identity, request headers and hooks. The caller overrides credential environment values. Run the daemon's header hook before dispatch. Do not copy model headers into the adapter options unless Pi's runtime would resolve those headers into the request for the configured provider. Use the existing host code for auth and catalog selection. The crate does not refresh the account catalog or handle Radius classifiers or image generation.

## Record and check

From the repository root, regenerate with Node.js 22.23.4 and the installed Pi 1.10.0 distribution:

```sh
sh crates/felan-models-pi-messages/tests/regenerate.sh
sh crates/felan-models-pi-messages/tests/regenerate.sh --stdout | cmp crates/felan-models-pi-messages/tests/matrix.jsonl -
```

The recorder uses a fresh temporary home directory and a loopback listener. It refuses to call any other origin and uses only synthetic credentials. It drives the Radius provider, then captures each event when the inner stream pushes it, before another delta can change its shared message. Do not edit the recording by hand.

`response_failure_clocks_follow_error_message_construction` uses an advancing clock to check that the failure detail precedes the error message and the diagnostic follows it. The check does not depend on wall-clock load.

Replay without Node or external services:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/p8 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-models-pi-messages --check
cargo-clippy clippy -p felan-models-pi-messages --all-targets -- -D warnings
cargo test -p felan-models-pi-messages -- --nocapture
```

The matrix has 333 cases, 326 HTTP requests and 543 assistant events. `basic` checks the default detailed user agent. `custom identity version` checks an explicit version with the default user agent mode. Request replay compares the method, URL, meaningful headers and exact JSON bytes. It omits `connection`, `accept-language` and `sec-fetch-mode`, which the HTTP client supplies. The verified loopback port and the operating system and architecture in Pi's standard user agent vary between runs. Event replay checks payload, response and raw provider hooks, the assistant events and the final message. It normalizes timestamps and durations after checking that they are present. Rust does not have the JavaScript stack on HTTP response diagnostics, so the recorder verifies that the stack exists and leaves it out of the recording.

## Incompatibilities

The matrix prints the counts of cases, requests and assistant events that match byte for byte after the runtime normalization above. It names each case that differs. The following differences account for all 43 non-identical events:

- The shared Rust message serializes `errorMessage` after the other optional fields. Pi inserts it before `timestamp` in local errors and before `responseId` in a gateway `error` event. All 38 error cases with this difference match in values and stop reasons. `terminal error keeps partial output` exercises the gateway form.
- `text and signatures`, `thinking and redaction` and `interleaved tools and authoritative arguments` account for four events. The Rust event type has no top-level `contentSignature`, `redacted`, `id` or `toolName` fields on those variants. Replay checks each missing field at its equivalent position in the partial block.
- `unknown provider event is not representable` accounts for one event. The provider hook receives the original frame, but the typed stream omits the unknown event and continues through the terminal event.

The adapter uses native TLS and reqwest. The default client only follows same-origin redirects and does not read ambient proxy settings. A caller may inject a reqwest client. HTTP implementations can report different system and TLS errors and expose different headers after decompression. The adapter does not echo invalid credential URLs or sensitive header values in errors. Unusually malformed JSON can get a different parser message, and Rust cannot represent isolated UTF-16 surrogates. Typed contexts and events also cannot preserve arbitrary JavaScript properties, arbitrary order of typed properties, or invalid block shapes. Pi hooks can mutate JavaScript objects by reference. In Rust, a payload hook returns a replacement and a provider hook receives an owned value for inspection.

Snapshots share text and thinking buffers. The shared `ContentBlock` still owns tool arguments, so cloning it for an event also clones those arguments. Removing those copies requires a change in `felan-models`. No live account, OAuth exchange, remote TLS endpoint or daemon registration is part of this test.
