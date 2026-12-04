# Classifier and image adapters

This crate ports Pi 1.7.0's TypeSafe System One, Cloudflare Workers AI System One, OpenAI Decisions and OpenRouter image APIs. `ModelsClient` sends one-shot requests. It does not own credentials, read settings, or register tools.

`classify` takes the state, typed questions and optional base64 image inputs. It returns answers, usage, the provider response ID when available, and a stop reason. Use `RuntimeClassifier` for `felan_runtime::Classifier`. It checks input limits, splits oversized sets of questions, resolves current credentials before each batch, and redacts provider errors. The runtime trait takes JSON state and questions only. It retains boolean probabilities, choice probabilities and confidence. It cannot pass attached images or return a response ID, cache token counts, or fractional token counts. The lower-level adapter supports the three System One image encodings and Decisions image data URLs. `SystemOneCompat` sets the encoding and the experimental TypeSafe header. Callers can override or remove that header through `RequestOptions`.

`generate_images` takes `ImagesContext` and returns `AssistantImages` from `felan-extension`. It accepts input text and images, and optional `aspect_ratio` and `size` in `RequestOptions`. It extracts inline data URLs and leaves artifact validation and storage to `felan-ext-model-tools`. It does not download image URLs. Neither classifier temperature nor image metadata affects the four provider requests in Pi 1.7.0.

## Daemon wiring

1. Keep a shared `ModelsClient` in the local model adapters. Use the existing auth code to find which catalog providers are authenticated. Pass that map, keyed by provider ID, and the composed `felan_catalog::registry::ModelRegistry` to `available_classifiers` and `available_image_models`. Put the stored credential in the map when one exists, or `Value::Null` for authenticated ambient or configured keys. Omit unauthenticated providers. The classifier list excludes OpenAI OAuth and honors the Copilot classifier allow-list without consulting its chat allow-list.
2. In local session composition, select a classifier before creating the host runtime. Read `felanClassifier.model` from settings, or use `auto`. Add `select_classifier` warnings to session diagnostics. If checking availability fails, leave the classifier unset and report `Classifier model discovery failed; classifier features will use their normal fallbacks.` The current runtime constructor is synchronous. Do the asynchronous availability check before it runs, and pass the selected `Arc<RuntimeClassifier>` into `HostAgentRuntimeOptions.classifier`. Keep custom runtime providers unchanged. `felan-ext-model-tools` registers `classify` when the runtime exposes that classifier.
3. Implement `ClassifierRequestResolver` with the local credential resolver. It takes `ProviderModel`, which is not a chat `Model`. Share the existing provider auth lookup, OAuth refresh, header resolution and extension header hook instead of looking up a chat model with the same ID. Convert catalog request auth to `RequestOptions`, then apply identity and the final header overrides. Pass Cloudflare's resolved account and gateway values in `env`. For Copilot, pass the OAuth base URL without adding `/v1`. The adapter adds that prefix for both Copilot classifier APIs.
4. Extend the local `get_available_images` result to include `image_info()` for authenticated built-in image models. Keep the existing provider and session-scope filters and extension-provider precedence. In local `generate_images`, look up the image entry by type and reference, resolve auth, and call `ModelsClient::generate_images` with the current `ImagesContext` and cancellation token. Keep the host's error redaction. An available image model makes `generate_images` appear. Do not add these models to the chat selection or chat dispatch table.

## Record and check

Run these commands from `rust/` with Node.js 22.23.4, the installed Pi 1.7.0 package, and the already built Felan TypeScript modules:

```sh
sh crates/felan-models-classifiers/tests/regenerate.sh
sh crates/felan-models-classifiers/tests/regenerate.sh --stdout | cmp crates/felan-models-classifiers/tests/matrix.jsonl -
```

The recorder uses synthetic credentials and a loopback listener. It rejects non-loopback HTTP requests and redirects. It records every catalog model for the four APIs, request options, successful and malformed responses, HTTP errors, retries, cancellation, and classifier discovery. It calls the original Felan classifier wrapper for the runtime cases. Do not edit the recording by hand.

Rust replays the fixtures without Node. It compares the request method, path, headers and exact JSON body bytes, provider result, payload hook and response hook. It checks discovery and configured and automatic selection separately. The comparison normalizes the verified listener port, timestamps, elapsed time, and the runtime suffix of the detailed Pi user agent. It omits HTTP connection, compression negotiation, and runtime telemetry headers. It keeps SDK retry count and timeout headers.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/p9 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-models-classifiers --check
cargo-clippy clippy -p felan-models-classifiers --all-targets -- -D warnings
cargo test -p felan-models-classifiers -- --nocapture
```

## Limits

The default HTTP client follows same-origin redirects only. The caller can supply a `reqwest::Client` for transport configuration, but there is no JavaScript `fetch` callback or telemetry span. Reqwest has different connection diagnostics from Node. The detailed user agent identifies the Rust runtime. Invalid headers get a diagnostic without their value, and some JSON syntax errors still use the Rust parser's diagnostic.

The runtime and HTTP methods accept Rust types. System One question objects use the field order of `ClassifierQuestion`. Arbitrary extra JavaScript fields and isolated UTF-16 surrogates do not round-trip. Image response IDs and usage use the shared Rust types, which cannot preserve arbitrary non-string IDs or token counts encoded as JSON strings. Discovery includes only model APIs this crate implements. No live endpoint or daemon path was tested here.
