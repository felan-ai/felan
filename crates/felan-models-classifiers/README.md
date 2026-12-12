# Classifier and image adapters

`ModelsClient` sends one-shot classifier and image requests using Pi 1.10.0's adapters. It does not own credentials, read settings, or register tools.

`classify` takes the state, typed questions and optional base64 image inputs. It returns answers, usage, the provider response ID when available, and a stop reason. Use `RuntimeClassifier` for `felan_runtime::Classifier`. It checks input limits, splits oversized sets of questions, resolves current credentials before each batch, and redacts provider errors. The runtime trait takes JSON state and questions only. It retains boolean probabilities, choice probabilities and confidence. It cannot pass attached images or return a response ID, cache token counts, or fractional token counts. The lower-level adapter supports the three System One image encodings and Decisions image data URLs. `SystemOneCompat` sets the encoding and the experimental TypeSafe header. Callers can override or remove that header through `RequestOptions`.

`llama-cpp-classify` uses a chat model served by llama.cpp. It resolves answer labels through `/tokenize`, gets the chat prompt from `/apply-template`, and reads next-token log-probabilities from `/completion`. It runs each question in order, deepens the readout when a label is missing, and returns choice, boolean and score answers. Requests accept an optional bearer key. The adapter rejects attached images and returns no answers on error or abort. `RequestOptions::temperature` defaults to 1 and scales the answer probabilities without changing the server's sampling temperature. The payload and response hooks run only for `/completion`. The server does not report classifier usage or a response ID through this API.

Baseten and OpenCode Go use `typesafe-system-one`. Their catalog entries set `state-image-urls` and disable the TypeSafe opt-in header. Both send `POST /systemone` relative to the model base URL. Classifier APIs other than llama.cpp ignore temperature.

`generate_images` takes `ImagesContext` and returns `AssistantImages` from `felan-extension`. It accepts input text and images, and optional `aspect_ratio` and `size` in `RequestOptions`. `openrouter-chat-images` sends `chat/completions` with `image_config`. `openrouter-images` sends `images` with a text prompt, optional `input_references`, and `response_format: "b64_json"`. Neither retries unless the caller requests it. The adapter returns inline images only. `felan-ext-model-tools` validates and stores the artifacts.

Radius uses `pi-decision` and `pi-image` at `decision` and `image` relative to the model base URL. Both pass `RequestOptions::session_id` if set. `pi-image` also passes `metadata` if set. Discovery returns the eligible typed entries in the supplied registry. A refreshed Radius account catalog can replace the built-in entries.

## Daemon wiring

1. Keep a shared `ModelsClient` in the local model adapters. Use the existing auth code to find which catalog providers are authenticated. Pass that map, keyed by provider ID, and the composed `felan_catalog::registry::ModelRegistry` to `available_classifiers` and `available_image_models`. Put the stored credential in the map when one exists, or `Value::Null` for authenticated ambient or configured keys. Omit unauthenticated providers. The classifier list excludes OpenAI OAuth and honors the Copilot classifier allow-list without consulting its chat allow-list.
2. In local session composition, select a classifier before creating the host runtime. Read `felanClassifier.model` from settings, or use `auto`. Add `select_classifier` warnings to session diagnostics. If checking availability fails, leave the classifier unset and report `Classifier model discovery failed; classifier features will use their normal fallbacks.` The current runtime constructor is synchronous. Do the asynchronous availability check before it runs, and pass the selected `Arc<RuntimeClassifier>` into `HostAgentRuntimeOptions.classifier`. Keep custom runtime providers unchanged. `felan-ext-model-tools` registers `classify` when the runtime exposes that classifier.
3. Implement `ClassifierRequestResolver` with the local credential resolver. It takes `ProviderModel`, which is not a chat `Model`. Share the existing provider auth lookup, OAuth refresh, header resolution and extension header hook instead of looking up a chat model with the same ID. Convert catalog request auth to `RequestOptions`, then apply identity and the final header overrides. Pass Cloudflare's resolved account and gateway values in `env`. For Copilot, pass the OAuth base URL without adding `/v1`. The adapter adds that prefix for both Copilot classifier APIs.
4. Include `image_info()` for authenticated image models returned by `available_image_models`. Keep the existing provider and session-scope filters and extension-provider precedence. In local `generate_images`, look up the image entry by type and reference. Admit `openrouter-chat-images`, `openrouter-images` and `pi-image`. Resolve auth and call `ModelsClient::generate_images` with the current `ImagesContext` and cancellation token. Keep the host's error redaction. An available image model makes `generate_images` appear. Do not add these models to the chat selection or chat dispatch table.

Llama fallback models already use the local classifier path once the host adds their catalog entries and supplies llama.cpp auth. The local daemon restores the catalog in `felan-daemon/src/provider/local/models.rs` and selects a `RuntimeClassifier` in the same file. A daemon integration test still needs to exercise selection and classification of a fallback entry. The fallback model does not need a chat dispatch entry for its classifier API.

## Record and check

Run these commands from the repository root with Node.js 22.23.4, the installed Pi 1.10.0 package, and the already built Felan TypeScript modules:

```sh
sh crates/felan-models-classifiers/tests/regenerate.sh
sh crates/felan-models-classifiers/tests/regenerate.sh --stdout | cmp crates/felan-models-classifiers/tests/matrix.jsonl -
sh crates/felan-models-classifiers/tests/regenerate.sh --llama
sh crates/felan-models-classifiers/tests/regenerate.sh --llama --stdout | cmp crates/felan-models-classifiers/tests/llama.jsonl -
```

The recorder uses a temporary home and synthetic credentials. It rejects requests outside its loopback listener and does not follow redirects. It records each built-in catalog model for the supported APIs, plus option, response, error, retry, cancellation and discovery cases. It calls the original Felan classifier wrapper for the runtime cases. Do not edit the recording by hand.

Rust replays the fixtures without Node. It compares the request method, path, headers and exact JSON body bytes, provider result, payload hook and response hook. It checks discovery and configured and automatic selection separately. The comparison normalizes the verified listener port, timestamps, elapsed time, and the runtime suffix of the detailed Pi user agent. It omits HTTP connection, compression negotiation, and runtime telemetry headers. It keeps SDK retry count and timeout headers. The Radius refresh case checks the replacement list and the request's method, path, body, host, accept and authorization fields. The Radius catalog request itself belongs to `felan-catalog`.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/p15 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
cargo-fmt fmt -p felan-models-classifiers --check
cargo-clippy clippy -p felan-models-classifiers --all-targets -- -D warnings
cargo test -p felan-models-classifiers -- --nocapture
```

The llama.cpp cases keep exact request body bytes, arrival order and hooks. They cover all three answer types, shared labels across questions, standalone and split labels, escalating depths, missing labels, underflow, images, endpoint errors, malformed replies, cancellation and credential handling. Rust and V8 can round `exp` differently, so the replay allows four representable `f64` steps of difference only for computed numeric answers. Other fields remain exact.

## Limits

The default HTTP client follows same-origin redirects only. The caller can supply a `reqwest::Client` for transport configuration, but there is no JavaScript `fetch` callback or telemetry span. Reqwest has different connection diagnostics from Node. The detailed user agent identifies the Rust runtime. Invalid headers get a diagnostic without their value, and some JSON syntax errors still use the Rust parser's diagnostic.

The runtime and HTTP methods accept Rust types. Question objects use the field order of `ClassifierQuestion`. Arbitrary extra JavaScript fields and isolated UTF-16 surrogates do not round-trip. OpenRouter image replies treat overflowing JSON numbers as null so nonfinite usage counters do not fail a valid response. That also means an overflowing numeric error code cannot produce the original's `Infinity` string. No live endpoint or daemon path was tested here.

The llama.cpp cache is shared by clones of a `ModelsClient`. Independently constructed clients, or overlapping calls before a token lookup finishes, may tokenize the same labels again. Pi shares pending lookups process-wide and can finish sibling requests after one fails. Rust drops unfinished sibling requests on failure. The cases do not cover those races, a live llama-server tokenizer or template, or daemon selection and auth end to end.
