# llama.cpp model discovery and management

`pi-coding-agent/dist` and `pi-ai/dist` below refer to the installed `@earendil-works` packages at version 1.8.0. Pi's llama files live in `pi-coding-agent/dist/extensions/llama`.

## Registration and authentication

`apps/felan/src/providers/global-settings.ts:14-30` reads `piExtensions.llamaCpp` as a boolean and defaults it to false. `apps/felan/src/providers/session-runtime.ts:151-155` checks that Pi's provider file exists and loads Felan's extension for root sessions only. `apps/felan/src/providers/llama/sdk.ts:37-61` imports Pi's provider and HTTP clients, not its TUI. Felan's `extension.ts:10-26` registers `llama.cpp` and `/llama` and cancels and drains its command work on session shutdown. Pi's own `index.js:35-44,163-218` registers the same provider and command with its own UI.

The provider declares an API key login but the key is optional. Login prompts for the URL and key and tests the router with `GET /models`. The default URL is `http://127.0.0.1:9931`. Login uses the entered URL, then `LLAMA_BASE_URL`, then the default. Outside login, auth check and resolution require a stored URL or `LLAMA_BASE_URL`; they do not activate the default on their own. Resolution prefers the stored key, then `LLAMA_API_KEY`, then `local`. Network refresh only uses a stored API key credential with an `LLAMA_BASE_URL` entry. It does not use ambient `LLAMA_BASE_URL` or the `local` fallback. See `provider.js:6-15,133-174,179-231`. `client.js:104-115` strips the query, fragment, trailing slashes and one trailing `/v1` for management. Inference uses the normalized address with `/v1` added back where the API needs it.

## Requests

- `GET /models` lists the router at login, during catalog refresh and when the management menu reads or checks an operation. `GET /models?reload=1` refreshes the list at the end of a download. Management requests send a bearer header when a key is present. `client.js:145-173,192-199,251-267,297-315`.
- `GET /props` checks `models_autoload` on refresh only if the list has an unloaded model. Failure means autoload is off. `GET /props?model=…&autoload=false` asks each loaded chat model for its template without loading a model. Refresh avoids querying a sleeping model because it can wake it. `provider.js:24-32,197-221` and `client.js:175-184`.
- `POST /models/load`, `POST /models/unload` and `POST /models` send `{"model":…}` for load, unload and download. `GET /models/sse` sends progress and completion for load and download. The client also checks the catalog for completion and uses it when the event stream fails. Unload only checks the catalog. `client.js:186-323`.
- `GET /api/models?search=…&filter=gguf&sort=downloads&direction=-1&limit=20` on Hugging Face runs on a search submission. `GET /api/models/{id}?blobs=true` runs after choosing or entering a repository. The client uses a bearer token when available, first from `HF_TOKEN`, then `HF_TOKEN_PATH`, `HF_HOME/token`, `XDG_CACHE_HOME/huggingface/token`, and `~/.cache/huggingface/token`. No client download goes to Hugging Face. llama-server does that work after `POST /models` and needs its own `HF_TOKEN` for a gated model. `huggingface.js:17-96`; Felan's `management.ts:80-111` and `presentation.ts:53-73`. Pi's own chooser submits searches as the user types, in `ui.js:116-224`.

## Catalog and inference

Loaded and sleeping models are selectable. An unloaded model is selectable if it has not failed and the router reports `models_autoload: true`, regardless of its source. `setCatalog` defaults autoload to off. Live refresh restores compatible stored entries first, then replaces them after discovery and records `checkedAt`. It retains a stored model's context window when the server does not report a runtime window or a valid context flag. The order is positive `meta.n_ctx`, the first valid positive safe integer after `--ctx-size`, `-c` or `-ctx`, positive cached context, then positive `meta.n_ctx_train` or `context_length` if `meta.n_ctx_train` is absent or null. The default is 128000. `provider.js:16-58,128-132,179-231`.

- Chat models use `openai-completions`, implemented by `felan-models-completions`. A decision-only model is missing from chat. Output with both `decisions` and `text` appears in both lists. A chat model takes images if `architecture.input_modalities` includes `image`. Its max output equals its context window. If the loaded template contains `enable_thinking`, the picker exposes off and medium and the adapter uses `qwen-chat-template`. Other chat flags enable streamed usage and `max_tokens`, and disable store, reasoning effort and strict mode. Inference posts to `/v1/chat/completions`. `provider.js:59-69,96-122,232-233`; `felan-models/src/request.rs:204`.
- Every selectable model has a classifier entry. Native decision models advertise `decisions` and use `typesafe-system-one` at `/v1/systemone`, implemented by `felan-models-classifiers/src/classifier.rs:100-107,184-190,275-323`. Vision uses `images` data URLs and no image opt-in header. The chat fallback uses `llama-cpp-classify` at the unversioned base URL to score next-token label probabilities, without images. Rust has no adapter for that API. The original implementation is 367 lines in `pi-ai/dist/api/llama-cpp-classify.js` plus a 3-line lazy entry. `provider.js:71-94,126-127,234`.
- IDs and names come from the server model ID, the provider ID is `llama.cpp`, and all costs are zero. Older servers without modality metadata are treated as text chat servers. `provider.js:59-122`.

## Management and what the user sees

Felan uses Pi's HTTP clients but runs the command through the daemon. `apps/felan/src/providers/llama/management.ts:12-49,113-130` resolves auth, redacts the key and URL user info, refreshes the model registry after operations and shows Retry or Close for connectivity errors. It warns with `Configure llama.cpp with /login llama.cpp` when auth is missing. The model menu shows name, state and runtime context. A loaded or sleeping model can be unloaded. An unloaded model can be loaded alongside existing models or after unloading them. Cancelled or failed replacement attempts restore previously loaded models. Download shows repository results or accepts `owner/repository[:quant]`. It asks for gated access and a quantization when needed. Load and download show progress and a Stop confirmation, which unloads the target to cancel. Success and errors appear as notices. See `management.ts:50-111` and `presentation.ts:22-130`. Pi's `ui.js:241-387` has a custom overlay with a model list, key hints, search, byte sizes and progress. Felan uses generic select, input, confirm and status UI instead. Headless `/llama` warns that it requires an interactive client.

There is no llama-specific wire operation or TUI screen. `packages/session-protocol/src/commands.ts:60-63` defines `command.invoke` and `interaction.answer`. `apps/daemon/src/daemon/commands.ts:342-371` dispatches the command, and `registry.ts:940,1522` projects interactions. `packages/session-protocol/src/ui.ts:5` declares `ui.status`. `apps/felan/src/tui/commands.ts:318`, `interactions.ts:101` and `generic-ui.ts` invoke the command, answer forms and render the generic controls. `/login` uses the ordinary `host.setup.*` operations in `apps/daemon/src/daemon/commands.ts:69-86,169-175`. The model picker uses the normal model catalog and `set_model`, which the daemon handles at `commands.ts:389-395`.

## Record and check

From the crate directory, run `node cases/record.mjs` with Node 22.23.4 and the installed Pi 1.8.0 packages. The recorder runs twice and checks the outputs byte for byte before writing the recording. It uses loopback for both services and refuses any other destination or redirect. The fetch guard redirects the original login's fixed default address to the fixture. The Hugging Face client accepts the fixture base directly. The recorder pins `Date.now()` for catalog publication and replaces ephemeral loopback addresses with named placeholders. It records the authorization and content type headers and raw request bodies. It does not touch the user's token files, a Felan process or a real service.

The Rust tests replay requests and publications without Node. Tokio's paused clock drives the scripted waits in these tests. The production client uses the router's catalog as a fallback for missed events, at the same intervals as Pi.

Pass a host-configured `reqwest::Client` or implement `Transport` to control how requests are sent. There is no shared streaming HTTP trait in the existing model adapters. They take an injected reqwest client. `felan-auth::OAuthRuntime` buffers bodies and restricts plain HTTP to loopback, so it cannot carry the router event stream. `LlamaClient` and `HuggingFaceClient` keep caller-provided credentials; callers must redact request failures before presenting them to a user. `find_hugging_face_token` takes an explicit environment lookup and home directory. `refresh_models` publishes a restored catalog before making requests and a fresh catalog after discovery. A rejected restore stops the refresh. The host owns the publication and persistence and supplies the clock. Each `Catalog` has ordered chat and classifier definitions; `all()` returns them in persistence order.

From the repository root, run these commands:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/p10 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-models-llama -- --check
cargo-clippy clippy -p felan-models-llama --all-targets --offline -- -D warnings
cargo test -p felan-models-llama --offline
```

## Daemon integration

With `piExtensions.llamaCpp` enabled, the daemon adds the provider and `/llama` to root sessions. The command uses the TUI's generic forms and status display. It refreshes the session catalog through local router discovery, which restores stored entries before fetching a fresh list. The daemon sends chat requests through the OpenAI completions adapter and uses the System One adapter for native decision models.

The daemon has no dedicated llama.cpp login flow. It resolves a stored credential or reads `LLAMA_BASE_URL` and `LLAMA_API_KEY`. The local classifier runtime does not pass image attachments, and an active classifier keeps the model selected when the session started rather than selecting again after a catalog refresh.
