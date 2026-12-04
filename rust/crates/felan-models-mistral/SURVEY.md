# Six catalog APIs beyond Mistral

This survey covers the shipped catalogs and the local session path. All six provider implementations in the original are in `pi-ai`. The Felan host and `ext-model-tools` choose models and call the appropriate operation. They do not implement these wire protocols. The findings come from source inspection, not provider requests.

Paths are relative to the worktree. `pi-ai/dist/` refers to `node_modules/.pnpm/@earendil-works+pi-ai@1.7.0_@smithy+signature-v4@5.6.12_google-auth-library@10.9.1_undici@8.12.4_ws@8.21.1_zod@4.6.7/node_modules/@earendil-works/pi-ai/dist/`. `pi-coding-agent/dist/` refers to `node_modules/.pnpm/@earendil-works+pi-coding-agent@1.7.0_@smithy+signature-v4@5.6.12_google-auth-library@10.9.1_ws@8.21.1_zod@4.6.7/node_modules/@earendil-works/pi-coding-agent/dist/`.

## Selection and dispatch

The TypeScript daemon's `set_model` resolves `provider/id` against available chat models and checks the session's configured model scope and provider auth before changing the model. Pi's `getAvailable` uses each authenticated provider's chat list, while `getAvailableOfType` can return image and classifier entries. See `apps/daemon/src/daemon/commands.ts:389-395,539-544` and `pi-ai/dist/models.js:318-346,549-607`. The session runtime dispatches chat, image generation and classification separately in `pi-coding-agent/dist/core/model-runtime.js:529-536,559-584`.

Rust indexes only `chat` entries for `get_all` and `find`. `LocalModels::available_models` checks provider auth and applicable account restrictions. The daemon's `set_model` checks the resulting session list, not adapter support. A catalog chat entry can therefore be selected without a working adapter. See `rust/crates/felan-catalog/src/registry.rs:125-148,174-190`, `rust/crates/felan-daemon/src/provider/local/models.rs:268-341` and `rust/crates/felan-daemon/src/session_actions.rs:263-292`.

At inference time, `SessionModels` dispatches to an extension's registered provider when present, otherwise to the host. For built-in catalog entries on the local host, `LocalModels::forward` applies request auth and headers before choosing a chat adapter by `model.api`. An unhandled API produces `No API provider registered for api: {api}` as a stream failure once auth and the header hook succeed. See `rust/crates/felan-extension/src/providers.rs:256-269` and `rust/crates/felan-daemon/src/provider/local/models.rs:202-253,361-381`. Text calls through the local `ModelsService` look up an available model in the session scope, use the same stream dispatch, and redact provider failures to `Model request failed.` See `rust/crates/felan-daemon/src/provider/local/extension_services.rs:37-58,67-130,249-275`.

## What the classifier tool calls

In TypeScript, the Felan host discovers available classifier models, honors a configured classifier reference when it is available, and otherwise picks one automatically. It attaches a classifier to the session runtime. The `classify` tool calls that classifier without picking a provider per call. The `agent-core` wrapper calls Pi with the selected model. See `apps/felan/src/providers/classifier.ts:12-45`, `apps/felan/src/providers/session-runtime.ts:159-164`, `packages/ext-model-tools/src/classify.ts:22-42` and `packages/agent-core/src/classifier/pi-classifier.ts:7-31`.

Rust ports the tool and the runtime interface, but the stock local provider leaves `HostAgentRuntimeOptions.classifier` at its default `None`. The extension registers `classify` only when the runtime supplies a classifier. If a custom host supplies one, the tool validates the input and delegates to it. Catalog entries alone do not enable the tool or issue any classifier request. See `rust/crates/felan-daemon/src/provider/local.rs:122-143`, `rust/crates/felan-runtime/src/contract.rs:394-419`, `rust/crates/felan-runtime/src/host.rs:88-103,247-249` and `rust/crates/felan-ext-model-tools/src/lib.rs:64-77` and `rust/crates/felan-ext-model-tools/src/classify.rs:116-145`.

## `typesafe-system-one`

Pi implements the native System One request in `pi-ai/dist/api/typesafe-system-one.js:14-29`, using the shared classifier in `pi-ai/dist/api/system-one-shared.js:112-154`. TypeSafe and OpenRouter register it as a classifier API in `pi-ai/dist/providers/typesafe.js:5-16` and `pi-ai/dist/providers/openrouter.js:74-85`. Its catalog entries are classifiers, for example `typesafe/jev-latest` in `rust/crates/felan-catalog/data/catalog.json:62379-62389`. Neither daemon can select those entries for chat.

The original can use the configured model through `classify`. The Rust `classify` tool has no local implementation to call. Rust needs classifier discovery, selection and runtime wiring, plus a System One adapter that preserves the provider-specific image formats and opt-in behavior in `pi-ai/dist/api/typesafe-system-one.js:4-21` and the Copilot `/v1` routing in `pi-ai/dist/providers/github-copilot.js:10-18,61-63`. The chat dispatch table is not the place to add it.

## `openrouter-images`

Pi registers a separate image API in `pi-ai/dist/providers/openrouter.js:74-85`. It sends a nonstreaming request to the chat completions endpoint with image output modalities and extracts returned image content. See `pi-ai/dist/api/openrouter-images.js:21-55,83-99,117-146`. The original `generate_images` tool uses the host's typed image discovery and generation methods. See `packages/ext-model-tools/src/images.ts:17-30,47-77` and `apps/felan/src/providers/models.ts:66-71,93-100,197-204`.

Neither daemon can select the image entry as the chat model. A shared ID does not change that. For example, `openrouter/google/gemini-3-pro-image` also names a separate chat entry with API `openai-completions`. See `rust/crates/felan-catalog/data/catalog.json:40561-40567,53783-53797`.

Rust's image tool asks the local `ModelsService` for available image models, registers only when it finds one, and requires a listed reference before calling `generate_images`. The session registry lists and dispatches image models only through configured providers registered by extensions. It does not read the built-in OpenRouter image entries for this operation. An OpenRouter credential alone does not make the tool available. If another provider enables it, OpenRouter still does not appear and the tool rejects requests for those image IDs before dispatch. See `rust/crates/felan-ext-model-tools/src/lib.rs:78-114`, `rust/crates/felan-ext-model-tools/src/images.rs:39-52,225-233,266-276`, `rust/crates/felan-daemon/src/provider/local/extension_services.rs:277-323` and `rust/crates/felan-extension/src/providers.rs:141-155,200-208,243-255`. Rust needs a provider implementation for the OpenRouter image protocol and a way to expose authenticated catalog image entries through the image runtime.

## `pi-messages`

Pi's Radius provider exposes this as chat. It delegates to `pi-ai/dist/api/pi-messages.js:240-311`, which posts to `/messages` and converts Pi gateway stream events into assistant events. See `pi-ai/dist/providers/radius.js:24-35,77-80` and the `radius/balanced` entry in `rust/crates/felan-catalog/data/catalog.json:59333-59386`.

Both daemons can select an available Radius chat model. Rust has the catalog and Radius auth support, including OAuth login and refresh in `rust/crates/felan-auth/src/other.rs:18-41`, but the built-in chat dispatcher has no `pi-messages` branch. A prompt with valid auth reaches a stream failure with `No API provider registered for api: pi-messages`. A text model tool call can discover that same model and reaches the same unsupported dispatch, although `ModelsService` redacts the failure. Neither model-tools tool dispatches this API. Rust needs the Radius `/messages` request and event adapter and its registration in the local chat dispatcher.

## `cloudflare-workers-ai-system-one`

Pi registers the API as a classifier in `pi-ai/dist/providers/cloudflare-workers-ai.js:7-20`. The provider resolves account and gateway placeholders before dispatch in `pi-ai/dist/providers/cloudflare-stream.js:1-9,21-25`. Its adapter wraps the shared System One request for Workers AI's `/run` endpoint and handles both direct Clef results and nested run results. See `pi-ai/dist/api/cloudflare-workers-ai-system-one.js:14-56`. Its catalog entries are classifiers, for example `cloudflare-workers-ai/@cf/cloudflare/clef` in `rust/crates/felan-catalog/data/catalog.json:17152-17162`. Neither daemon can select those entries for chat.

The original can use these models through the configured classifier. Rust has no local classifier dispatch for them, even though its Workers AI login already stores the account ID in `rust/crates/felan-daemon/src/provider/local/setup/login.rs:82-98`. Rust needs the shared classifier wiring and the Workers AI transport, with Cloudflare endpoint resolution and the request and result formats for this API.

## `openai-decisions`

Pi implements `/decisions` classification in `pi-ai/dist/api/openai-decisions.js:128-161`. OpenAI registers it as a classifier and filters those entries out for OAuth credentials in `pi-ai/dist/providers/openai.js:21-30`. GitHub Copilot also registers it, applies account classifier filtering and adds `/v1` to its request base URL. See `pi-ai/dist/providers/github-copilot.js:10-18,42-63`.

Neither daemon selects the Decisions entry for chat. `openai/gpt-6-luna` does appear in the chat picker when available, but that is the separate `openai-responses` entry. The Decisions entries are `openai/gpt-6-luna` and `github-copilot/gpt-6-luna-decisions`. See `rust/crates/felan-catalog/data/catalog.json:21080-21089,30576-30635,31294-31303`.

The original can dispatch Decisions through the configured classifier. The local Rust classifier path is absent, so neither the catalog nor a working Responses adapter can send a Decisions request. Rust needs classifier wiring and the Decisions adapter, including the Copilot route prefix. The catalog already has the OpenAI OAuth and Copilot classifier account rules in `rust/crates/felan-catalog/src/catalog.rs:150-168`. Classifier discovery needs to use those rules.

## `azure-openai-responses`

Pi registers this chat API under provider ID `azure` in `pi-ai/dist/providers/azure.js:34-44`. Its adapter calls the Azure OpenAI Responses endpoint and converts the stream in `pi-ai/dist/api/azure-openai-responses.js:23-95,113-126`. The provider ID is not the API name. See `apps/felan/README.md:54-63` and the `azure/chat-latest` entry in `rust/crates/felan-catalog/data/catalog.json:11692-11735`.

Both daemons can select available Azure Responses chat models. Rust already dispatches the API to `OpenAiResponses` in `rust/crates/felan-daemon/src/provider/local/models.rs:245-253`. The adapter resolves the deployment name, URL and API version, sets `api-key`, then starts the HTTP response stream. See `rust/crates/felan-models-responses/src/endpoint.rs:66-176,321-325` and `rust/crates/felan-models-responses/src/lib.rs:130-142,177-184` and `rust/crates/felan-models-responses/src/http.rs:269-278,360-382`. A text model tool call uses the same adapter when the model is available. The image and classifier tools do not call it.

No chat adapter or daemon registration is missing for Azure Responses. The built-in entries have an empty base URL. Auth can make them selectable without a usable endpoint. At request time the adapter needs `AZURE_OPENAI_BASE_URL`, `AZURE_OPENAI_RESOURCE_NAME` or a model base URL. The daemon uses the simple `StreamOptions` path. Explicit Azure-specific overrides on `ResponsesOptions` belong to `stream_full`, while the daemon path uses environment or model configuration. See `rust/crates/felan-models-responses/src/endpoint.rs:66-114,159-174` and `rust/crates/felan-models-responses/src/lib.rs:75-104,117-123`.
