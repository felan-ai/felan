# Felan Google model adapters

`GoogleModels` implements `felan_models::StreamFn` for `google-generative-ai` and `google-vertex`. Pass a resolved `Model`, a `Context` and `StreamOptions` inside a Tokio runtime. Read `AssistantMessageEventStream` with `StreamExt::next`, or await `result()` for the final message. A terminal error event also resolves the message.

`stream_with_options` accepts `GoogleOptions` and applies Pi's simple thinking settings and context-based token cap. `stream_full` uses the caller's `GoogleThinking`, `max_tokens`, `project` and `location` directly. `project` and `location` passed as fields are ignored by the simple API, as in Pi. Set them in `StreamOptions::env` for `StreamFn`. `on_payload` receives the parameters before HTTP conversion. `on_provider_stream_event` receives the provider chunk and response headers. `on_response` runs for failed HTTP attempts and receives the status without response headers, as it does in Pi 1.7.0. There are no retries unless `max_retries` is set. The adapter does not retry once the response body starts.

## Credentials

| Source in Pi | Rust support |
| --- | --- |
| Gemini stored or explicit API key, or `GEMINI_API_KEY` through the Google provider resolver | Pass the resolved key in `StreamOptions::api_key`. The adapter does not look up stored keys or read `GEMINI_API_KEY` directly. |
| Vertex stored or explicit API key, or `GOOGLE_CLOUD_API_KEY` through the Vertex provider resolver | Pass the resolved key in `StreamOptions::api_key`. Vertex trims it and ignores `gcp-vertex-credentials` and angle-bracket placeholders when selecting ADC. An explicit `x-goog-api-key` header overrides the key on the wire. |
| Vertex service-account file, including the path supplied by Pi's service-account login | The adapter reads `GOOGLE_APPLICATION_CREDENTIALS`, signs a short-lived RS256 assertion and exchanges it for a bearer token. A lowercase `google_application_credentials` path also works. |
| Vertex gcloud application-default login | The adapter reads an `authorized_user` file and exchanges the refresh token. The lookup uses `CLOUDSDK_CONFIG`, then `HOME/.config/gcloud`, or `APPDATA/gcloud` on Windows. The standard file name is `application_default_credentials.json`. It sends the file's quota project or a `GOOGLE_CLOUD_QUOTA_PROJECT` override. |
| Google Auth library ADC sources beyond these files | Compute metadata, workload and workforce federation, external-account authorized-user files, service-account impersonation, and GDCH service accounts are out of scope. They need metadata or additional credential exchanges beyond the file-to-token flow tested here. |

ADC requires `GOOGLE_CLOUD_PROJECT` or `GCLOUD_PROJECT` and `GOOGLE_CLOUD_LOCATION`, unless the full API supplies project and location directly. Scoped environment options take precedence over process environment values. This crate does not implement credential storage or interactive login. The daemon should use the existing catalog resolver before dispatch and preserve its scoped credential environment.

The pinned Google Auth library ignores `token_uri` in standard service-account and authorized-user files. The Rust adapter also uses Google's fixed token URI by default. `GoogleOptions::adc_token_endpoint` redirects the token exchange to an explicit loopback HTTP address for tests. The assertion keeps Google's token URI as its audience. Only point the adapter at a trusted model endpoint and use trusted ADC files. The default HTTP client does not follow redirects.

## Record and check

Use Node 22.23.4 and the installed Pi 1.10.0 package. From the root of this worktree, run:

```sh
scratch=$(mktemp -d /tmp/felan-google-record.XXXXXX)
trap 'rmdir "$scratch"' EXIT
env -i PATH="$PATH" HOME="$scratch" TMPDIR=/tmp \
  node crates/felan-models-google/tests/generate.mjs
```

The recorder uses Pi's original providers and redirects the resolved generation URLs to a loopback listener. It redirects the Google Auth library's fixed OAuth endpoint to that listener too. It generates an RSA key at runtime and checks the signed assertion before recording its header, claims and lifetime. It writes no private key to the fixture. The script skips if built Pi or a runtime dependency is missing. Do not edit the recording by hand.

From the repository root, run:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/p5 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-models-google --check
cargo-clippy clippy -p felan-models-google --all-targets -- -D warnings
env -u GOOGLE_APPLICATION_CREDENTIALS -u google_application_credentials \
  -u CLOUDSDK_CONFIG -u GOOGLE_CLOUD_QUOTA_PROJECT \
  /opt/homebrew/bin/cargo test -p felan-models-google -- --nocapture
```

Replay does not invoke Node or contact a remote server. It compares 514 cases, including 501 model requests, six token requests, 2,455 assistant events and 487 provider chunks. It compares the model URL, method, selected request headers and exact body bytes. It compares provider chunks and assistant events with the Felan JSON writer. Both record and replay normalize timing and generated tool call IDs. Replay separately verifies token assertions against the generated public key. It omits HTTP framing and date headers from the provider chunk comparison.

The catalog cases exercise all 48 entries using these APIs, including the OpenCode and OpenCode Go entries. They cover each model's default and every simple thinking level. No catalog entry in this set has `compat` flags. Separate fixtures verify both `supportsStrictMode` overrides and the replay of URL-safe thought signatures on Gemini and Vertex. Other fixtures cover cross-provider history, image inputs and results, tool choice, strict tool schemas, retention options, errors and retries. Pi ignores returned image parts in both Google streams, and Rust does too.

## Differences outside the recording

- The adapter selects Gemini or Vertex by `model.api`. It does not emulate ambient Google SDK backend switches, SDK environment endpoint or version overrides, or the Google SDK's JavaScript transport injection API. Use the model base URL and typed Rust options. `on_payload` supports the parameters used by Pi and recorded overrides, not every SDK-only nested converter, `httpOptions` field or JavaScript `AbortSignal` object.
- Credential-file errors, failed token exchanges and arbitrary network and TLS failures use Rust error messages rather than Google Auth and Node's complete error chains. The adapter does not reproduce Google Auth's token-endpoint retries or refresh tokens within a turn. It exchanges credentials per stream and reuses the result for that stream's initial request retries.
- `AssistantMessageEvent` owns message copies. Rust delivers snapshots as they stood when each event was pushed. Pi can expose later mutations through references to a partial message. A shared event representation would be needed to avoid copying accumulated text for each snapshot.
- Typed Rust history cannot represent isolated UTF-16 surrogates, null content or non-object tool arguments. Malformed provider records outside the tested cases may use Rust's JSON errors or tool argument validation. Automatic continuation remains disabled, as in Pi.
