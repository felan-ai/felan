# Pi 1.8.0 sync for the Rust port

2026-12-06. This is the checklist for bringing the Rust port in line with Pi 1.8.0. It compares the two unpacked versions under `/tmp/ra-out/sync/pi-1.7.0` and `/tmp/ra-out/sync/pi-1.8.0`. In the tables, Pi paths are relative to the named package and lines refer to 1.8.0 unless noted. Rust paths are relative to this worktree. All work below is open. Recorder coverage describes inputs found in source, not a run of the recorder.

`db3ff284384dd456d20262e2a75e097ee4896d26` pins all eight Pi packages at 1.8.0 in `pnpm-workspace.yaml`. `git show db3ff284 -- packages/agent-core` contains only the `@felan-ai/agent-core` version bump, from `0.17.0` to `0.18.0`. It does not change `packages/agent-core/src/index.ts` or add any import there. That file already exposes the session and runtime exports, model APIs and types, and built-in providers at lines 129-130, 190-249 and 257-299. The same commit also contains changes to the TypeScript daemon's Windows persistence and registry. Those are Felan changes, not Pi changes.

File counts exclude `.map` files and local installer shims under `node_modules`. The package sections note the shims separately. An unchanged entry point can still load changed code or data. The recorder list calls that out separately from a changed direct import.

## pi-agent-core

| Changed file | Behaviour change | Rust counterpart | What will show it | State |
| --- | --- | --- | --- | --- |
| `package.json:3,25-28` | Bumps this package and its `pi-ai` and `pi-schema` dependencies to 1.8.0. No JavaScript or declaration changed under `dist`. | No agent loop change. `felan-agent` records the same `agent.js` and `agent-loop.js` through `crates/felan-agent/tests/generate-lifecycle.mjs:2-8`. | No new agent fixture for the manifest. Use the consumer checks below for changed `pi-ai` behavior. | already, `replay_pi_agent`. The package bump did not change the agent loop. |

The local `node_modules/.bin/pi-ai:8-17` shim now points at 1.8.0. Rust does not use this installer shim. No changelog shipped in either copy.

## pi-ai

| Changed file | Behaviour change | Rust counterpart | What will show it | State |
| --- | --- | --- | --- | --- |
| `dist/api/google-shared.js:147-161` | A same-provider, same-model thought signature may contain URL-safe base64 characters `_` and `-`. The multiple-of-four length check stays. | `crates/felan-models-google/src/history.rs:214-228` still allows only the standard alphabet. | `crates/felan-models-google/tests/generate.mjs:89-108` tests ordinary and invalid signatures. Add a URL-safe replay case for Gemini and Vertex. | done, `b304c9f1`. `google:url-safe-signature-replay` and `google-vertex:url-safe-signature-replay`. |
| `dist/api/openai-codex-responses.js:1124-1165` | WebSocket continuation ignores `max_output_tokens` when matching saved request settings. The current limit still goes on the request. A context clamp that changes the limit no longer forces a full input replay. | `crates/felan-models-responses/src/websocket.rs:72-100` still compares the limit. | Extend `crates/felan-models-responses/tests/generate-websocket.mjs:23-28,88-140` with a continued request carrying a different limit. Assert the new limit, `previous_response_id` and delta-only input. | done, `b304c9f1`. `websocket-cached-4`. |
| `dist/api/openai-completions-reasoning.js:64-123` and `dist/api/openai-completions-reasoning.d.ts:48-56` | `parseOpenAIReasoningDetail` replaces the exported predicate. Streamed `reasoning.text` with a nonempty signature and missing or null `text` becomes `text: ""`. Stored details still use the strict shape. Adjacent text or summary entries with two different indices stay separate. An absent index can still merge. An empty incoming signature does not fill the old signature. | `crates/felan-models/src/response.rs:151-170,267-272` still merges by type and validates before appending. `crates/felan-models/src/history.rs:238-253` writes the details back on replay. | `crates/felan-models/tests/generate.mjs:414-450` already tests a merge with one missing index. Add a signature-only delta and distinct adjacent indices for text and summaries. Check the stored signature and replay body as well as the stream. | done, `b304c9f1`. `openrouter-reasoning-deltas` and `openrouter-stored-signature-only-ignored`. |
| `dist/api/openai-completions.js:18,356-368` | The stream consumes the parsed detail rather than rejecting a signature-only entry outright. | `crates/felan-models/src/response.rs:267-272`. | The same streaming cases as the reasoning helper. | done, `b304c9f1`. `openrouter-reasoning-deltas` and `openrouter-reasoning-deltas-replay`. |
| `dist/api/openrouter-chat-images.js:7-93`, `dist/api/openrouter-chat-images.d.ts:1-4`, `dist/api/openrouter-chat-images.lazy.js:1-4`, `dist/api/openrouter-chat-images.lazy.d.ts:1-3` | New `openrouter-chat-images` API carries the chat-completions image route. It sends `stream: false`, image or image-plus-text modalities, input data URLs, and optional `image_config`. It uses the shared JSON request path with zero retries by default rather than the OpenAI SDK. `dist/api/json-request.js:31-67` supplies bearer and JSON headers, reports response status before parsing the body, and times out each attempt. It records response ID and usage, accepts `stop` or `end`, considers choice and top-level errors, and skips malformed image entries rather than failing on them. The lazy file and declarations expose this adapter. | `crates/felan-models-classifiers/src/images.rs:60-111,146-216` implements the old chat route under `openrouter-images` only. `crates/felan-models-classifiers/src/http.rs:160-167,212-229,329-344,410-431` still applies SDK-style request and error handling to image transport. Keep the route under the new API and match the changed parser. | Split the cases in `crates/felan-models-classifiers/tests/record.mjs:170-209,311` by API. Existing choice, usage, option and malformed response inputs reach the chat parser once pointed at the new module. Check the header, payload hook, response hook, timeout, non-JSON, retry and malformed response cases already in that block. | done, `7276eb1b`. `image-options` and `image-default-no-retry`. |
| `dist/api/openrouter-images.js:6-90` and `dist/api/openrouter-images.d.ts:1-4` | `openrouter-images` now POSTs to `images` relative to the model base URL through the shared JSON request path, without default retries. It joins and trims text as `prompt`, rejects an empty prompt with `Image generation request requires a text prompt`, sends `response_format: "b64_json"`, and uses `aspect_ratio`, `resolution` and `input_references`. It reads `data[].b64_json` with either an inline data URL or a nonblank `media_type`. It returns `Provider returned no images`, `Provider returned an image without a media type` or `Provider returned no inline image data` for the respective invalid results. The declaration keeps its signature and changes its doc comment. | The old path and parser are in `crates/felan-models-classifiers/src/images.rs:64-113,146-216`. | Add loopback cases for the new URL and body, both inline image shapes, missing prompt and each invalid result. The old recorder at `crates/felan-models-classifiers/tests/record.mjs:174-209` only scripts chat-shaped successes. | done, `7276eb1b`. `images-endpoint-options-and-prompt` and `images-endpoint-no-media-type`. |
| `dist/api/openrouter-images-shared.js:4-68` and `dist/api/openrouter-images-shared.d.ts:1-9` | Shared helpers extract image data URLs and provider errors. Usage ignores negative or nonfinite counters, uses the greater of the counted and reported total, and only records a valid image-token split. The images endpoint can take a finite nonnegative direct `usage.cost` even without `is_byok`; the chat endpoint cannot. | `crates/felan-models-classifiers/src/images.rs:212-279` contains the existing image usage, data URL and error parsers. | Reuse the image usage cases in `crates/felan-models-classifiers/tests/record.mjs:205-209`. Add invalid counters, different totals and a direct cost without `is_byok` to both endpoints. | done, `7276eb1b`. `image-invalid-usage` and `images-endpoint-reported-total-and-direct-cost`. |
| `dist/providers/images/register-builtins.js:1-49`, `dist/providers/images/register-builtins.d.ts:1-5`, `dist/providers/openrouter.js:1-6,80-88` | Registers and dispatches both OpenRouter image APIs. The new global lazy wrapper returns an image error result if loading the implementation fails. | Rust does not lazy-load JavaScript. Runtime dispatch and discovery need both names at `crates/felan-models-classifiers/src/discovery.rs:11,23-29`, `crates/felan-models-classifiers/src/images.rs:60-85` and `crates/felan-daemon/src/provider/local/models.rs:812-848`. | Use the classifier recorder for both routes. Extend the daemon's typed image test at `crates/felan-daemon/src/provider/local/models/typed_tests.rs:367-375`, which only finds `openrouter-images` now. | done, `7276eb1b` and `30532471`. `builtin_openrouter_and_radius_image_dispatch_replays_typed_responses` and `k12/k12-image-list`. |
| `dist/types.d.ts:19-24,227-248` | Adds `openrouter-chat-images` to `KnownImageApi` and optional `sessionId` to `ClassifierOptions` and `ImagesOptions`. | `crates/felan-models-classifiers/src/lib.rs:92-108` lacks a session field. The Felan host passes only signal options for image requests and no session hint to its classifier at `apps/felan/src/providers/models.ts:197-222`. No changed provider wire use of these two option fields was found. | Verify both image API names at discovery. Add a type or adapter case for the session hint only if the downstream contract adopts or uses it. | done, `7276eb1b`. `radius-decision-session`, `radius-image-options` and `discovery_and_selection_match_pi`. |
| `dist/auth/oauth/callback-server.js:106-116` | Closes all connections after stopping the server. An open browser preconnect or spare keep-alive socket can no longer reach the previous login. | The equivalent lifetime is in `crates/felan-daemon/src/provider/local/setup/login.rs:513-579,711-721`. Its request loop owns an accepted socket, races the read against cancel or expiry and sends `Connection: close`. It does not share the Node server implementation. | `crates/felan-daemon/tests/record-oauth-pages.mjs:5-6` records pages and uses this helper. Add a loopback case with an idle socket at shutdown and a second login on the same port. Check current Rust behavior before changing it. | done, `30532471`. `callback_shutdown_closes_spare_socket_and_releases_port`. |
| `dist/auth/oauth/openai-chatgpt.js:242-250` | Comment only. Its existing `closeAllConnections()` call remains. | `crates/felan-auth/src/openai/chatgpt.rs:34-72` asks the host for the callback. No provider change needed for this file. | Existing `crates/felan-auth/tests/openai.mjs:2-8` still imports this flow. The daemon owns the new lifetime check. | already, by source review. The change is comment-only. |
| `dist/providers/baseten.js:1-17`, `dist/providers/opencode-go.js:2-26` | Adds System One classifier registration and lists its models beside chat. Baseten sends to `/v1/systemone`; OpenCode Go uses its System One inference base. These are additions to existing providers. | `crates/felan-catalog/scripts/generate.mjs:12-24` captures the models. `crates/felan-models-classifiers/src/classifier.rs:98-114` already appends `systemone` for this API. Check OpenCode header behavior in `crates/felan-models-classifiers/src/http.rs:247-265`. | Full catalog generator comparison plus a new loopback request for one classifier from each provider. `crates/felan-models-classifiers/tests/record.mjs:26-31` already enumerates supported built-ins. | done, `7276eb1b` and `30532471`. `baseten-and-opencode-go` and `session_classifier_replays_typed_provider_responses`. |
| `dist/utils/openrouter-finish-reason.js:22-42` and `dist/utils/openrouter-finish-reason.d.ts:10-22` | Only case-insensitive `malformed_response` changes an empty OpenRouter stop into a retryable error. A different native reason now keeps `stop` and diagnostic `rawStopReason`. Text or tool output still prevents the empty-stop error. | `crates/felan-models/src/response.rs:218-236,480-505` still uses a clean-stop allowlist. | `crates/felan-models/tests/generate.mjs:403-412` already covers a thinking-only `MALFORMED_RESPONSE`. Add a thinking-only `OTHER` stop and a malformed stop with visible output. | done, `b304c9f1`. `openrouter-native-other`, `openrouter-native-malformed-visible` and `openrouter-native-malformed-whitespace`. |
| `dist/utils/overflow.js:39-46,103-108` and `dist/utils/overflow.d.ts:20-24` | `decoded body exceeds X bytes` counts as context overflow, including OpenCode Go's HTTP 400. The declaration changes documentation only. | `crates/felan-compaction/src/patterns.rs:100-116` has a separate overflow table. `crates/felan-engine/src/retry.rs:11-38` reads another copy from `crates/felan-engine/src/retry/overflow_patterns.txt`. | Add the new wording to the explicit overflow inputs in `crates/felan-compaction/tests/generate.mjs:399-425`. Check engine dispatch with one scripted HTTP 400 and assert compaction instead of a generic retry. | done, `85d18b71` and `857150aa`. `decoded-body-byte-limit-http-400` and `m1/compact-byte-limit`. |
| `dist/utils/retry.js:38-44,71-75,121-128` | Treats `Throttling error:` at the start, `upstream SSE stream failed` and `Provider stopped with: MALFORMED_RESPONSE` as retryable. | `crates/felan-engine/src/retry.rs:11-38` reads `crates/felan-engine/src/retry/retryable_provider_error_pattern.txt`; `crates/felan-compaction/src/patterns.rs:33-91` has separate retry patterns. | `crates/felan-compaction/tests/generate.mjs:299-303,384-385` covers retries in general. Add the three texts there and test an engine retry for a native Gemini malformed stop and Bedrock throttle against loopback. | done, `85d18b71` and `857150aa`. `compact-retry-malformed-response`, `retry_classification_matches_pi`, `k7/retry-throttling`, `m1/retry-upstream-sse` and `m1/retry-malformed-response`. |
| `dist/utils/version.js:1-2`, `dist/utils/version.d.ts:1` | `PI_AI_VERSION` now defaults request identity to 1.8.0 through `dist/utils/identity.js:1,23-24`. An explicit version still wins. | The version fallback copies are listed below. | Refresh default-identity and explicit-override request recordings for each adapter. `migration/tools/session-compare/provider.mjs:100-104` reads the installed package version. | done, `b304c9f1`, `7276eb1b` and `30532471`. `identity-version-override`, `image-explicit-agent-version` and `catalog_cache_window_and_failure_publication`. |
| `dist/providers/data/` | 26 provider payloads and one manifest changed. See the complete inventory below. | `crates/felan-catalog/data/catalog.json` and loader at `crates/felan-catalog/src/catalog.rs:37-67`. | Full generated snapshot comparison at `crates/felan-catalog/tests/builtin.rs:10-38`. | done, `a3771264`. `generated_catalog_matches_every_installed_provider_and_model`. |
| `README.md:819,935-946` | Documents the two image option encodings and new classifier IDs. | Documentation for the adapter and catalog changes above, not a separate code path. | The image request and full catalog checks above. | not applicable, the README documents adapter changes covered above. |
| `package.json:3,85-86` | Updates `pi-ai`, `pi-schema` and `pi-telemetry` versions. Third-party dependencies did not change. | No Rust manifest uses these npm versions. `crates/felan-catalog/scripts/generate.mjs:17-24` records the Pi versions. | Full generated snapshot and identity recordings. | done, `a3771264`. The updated catalog version is checked by `generated_catalog_matches_every_installed_provider_and_model`. |

No changelog shipped in either copy. The local `node_modules/.bin/pi-ai:1-17` shim was added by the installer and invokes `dist/cli.js`. It is not part of the Rust port.

The Rust request identity fallbacks to update are `crates/felan-models/src/transport.rs:98`, `crates/felan-models-anthropic/src/headers.rs:127`, `crates/felan-models-bedrock/src/http.rs:186`, `crates/felan-models-classifiers/src/http.rs:218`, `crates/felan-models-google/src/http.rs:209`, `crates/felan-models-mistral/src/http.rs:195`, `crates/felan-models-pi-messages/src/http.rs:189`, `crates/felan-models-responses/src/endpoint.rs:270` and `crates/felan-daemon/src/provider/local/models/discovery.rs:368`. The last has a matching 1.7.0 assertion at `crates/felan-daemon/src/provider/local/models/discovery/tests.rs:111`.

## pi-codemode

| Changed file | Behaviour change | Rust counterpart | What will show it | State |
| --- | --- | --- | --- | --- |
| `dist/runtime/vm.js:270-282` | Compiles each script in a parameterless async wrapper. A top-level `const` or `let` named `tools` or `console` no longer collides with parameters. The prelude's globals are still there when the script does not shadow them. | `crates/felan-ext-codemode/src/vm.rs:261-273` still compiles `(async (tools, console) => ...)`. | `crates/felan-ext-codemode/record.mjs:90-111` uses both globals but does not shadow them. Add a local declaration of each name, a global access check and the ordinary tool and console cases. | done, `e025f61b`. `shadow-tools` and `shadow-console`. |
| `dist/runtime/prelude-source.js:450-455,483-490` | Calls the wrapper with no arguments. Global `tools` and `console` remain defined. | `crates/felan-ext-codemode/src/prelude.js:406-411,438-447` still passes both objects. | Refresh `src/prelude.js` through `crates/felan-ext-codemode/record.mjs:11,25`. Replay the same cases against the Rust VM. | done, `e025f61b`. `shadow-tools`, `shadow-console` and `sandbox-globals`. |
| `package.json:3` | Version only. No declaration or dependency change. | No Rust manifest change implied. | Update the reference and replay the recorded VM cases above. | done, `e025f61b`. The version gate at `crates/felan-ext-codemode/record.mjs:11-14` applies to the `shadow-tools` and `shadow-console` recordings. |

No changelog shipped in either copy.

## pi-mcp

Felan declares `pi-mcp` in `packages/agent-core/package.json:38`, but does not re-export it directly in `packages/agent-core/src/index.ts:190-299`. Its configured MCP extension uses `@modelcontextprotocol/client` 2.2.0 at `packages/ext-mcp/package.json:37-39` and enters through `packages/ext-mcp/src/extension.ts:2-14`. The Rust `felan-ext-mcp` README identifies this extension as its original and describes the separate SDK at `crates/felan-ext-mcp/README.md:5-11`. The configured extension is not a direct Pi MCP port. The Felan SDK composition does not load Pi's standalone MCP factory. See [Which MCP path Felan uses](#which-mcp-path-felan-uses) for the call chain. No stateless MCP port unit is needed for this sync.

| Changed file | Behaviour change | Rust counterpart | What will show it | State |
| --- | --- | --- | --- | --- |
| `dist/client.js:10-18,224-284,322-324,330-347,392-525,635-669` and `dist/client.d.ts:16-24` | Adds the `2026-07-28` stateless protocol. Auto mode tries `initialize` and discovers after a qualifying rejection. Explicit stateless mode starts at `server/discover`. It validates discovery, uses a separate connect timeout, and retains rejection details. Stateless ping uses discovery. `listen(filter)` handles acknowledgment, notification filtering, cancellation and closure. Input-required and extension results can repeat eligible methods with answers or `requestState`. The limit is 16 rounds. | Not a direct port. `crates/felan-ext-mcp/src/transport.rs:23-29,168-210` initializes older protocols. `crates/felan-ext-mcp/README.md:19,28-32` describes the supported SDK requests and notifications. | Existing `crates/felan-ext-mcp/src/tests.rs:837-890` reaches stateful initialize, pagination and reconnect, not stateless discovery. If Felan adopts Pi MCP later, add legacy success, rejection and fallback, invalid discovery, timeout, filtering, cancellation, input answers and malformed or exhausted state cases. | not applicable, Felan does not load the Pi MCP client. |
| `dist/protocol/stateless.js:11-47` and `dist/protocol/stateless.d.ts` | Adds the stateless request `_meta` fields for protocol version, client info, capabilities and optional log level, plus input and extension result helpers. | Not a direct port. The stateful request path in `crates/felan-ext-mcp/src/transport.rs:168-210` is a different implementation. | No matching fixture. If Felan adopts Pi MCP later, record wire metadata and several response rounds with and without a handler. | not applicable, Felan does not use Pi stateless MCP requests. |
| `dist/protocol/http-headers.js:4-42` and `dist/protocol/http-headers.d.ts` | Computes `Mcp-Method`, `Mcp-Name` and annotated `Mcp-Param-*` headers. Rejects invalid annotations and uses UTF-8 Base64 where needed. The client relists and retries a header mismatch at `dist/client.js:330-347,392-412`. | Not a direct port. `crates/felan-ext-mcp/src/transport.rs:213-244` lists and validates tool pages but has no corresponding Pi header-binding path. | If Felan adopts Pi MCP later, add nested fields, duplicate and invalid annotations, encoded values and one relist on mismatch. | not applicable, Felan does not use Pi MCP header binding. |
| `dist/transports/streamable-http.js:251-281,384-387,427-457`, `dist/transports/streamable-http.d.ts` and `dist/transports/transport.d.ts` | Stateless HTTP does not keep a session, resume an interrupted response stream or send cancellation notifications. It recognizes JSON-RPC errors in 4xx responses and aborts the request fetch. The transport types expose the stateless request setup. | Not a direct port. The Rust extension's recorded `resume`, `server-stream`, `get-405`, `expired` and `get-result` cases reach stateful behavior at `crates/felan-ext-mcp/src/tests/streamable.rs:398-405,511-533`. | `crates/felan-ext-mcp/tests/record-streamable.mjs:6-15` records Felan's SDK wrapper. It cannot prove Pi stateless behavior. If Felan adopts Pi MCP later, add interrupted-stream, 4xx, cancellation and session-header checks. | not applicable, Felan uses a separate MCP HTTP transport. |
| `dist/protocol/types.js` and `dist/protocol/types.d.ts` | Protocol constants and types describe stateless discovery, the new protocol version and its result shapes. | No direct port. Compare with the protocol versions at `crates/felan-ext-mcp/src/transport.rs:23-29` only if a verified caller needs Pi behavior. | New discovery and incompatible protocol cases only if Felan adopts Pi MCP. | not applicable, Felan does not use Pi stateless discovery. |
| `dist/config.js:59-63`, `dist/config.d.ts`, `dist/config-schema.js:23-30,89` and `dist/config-schema.d.ts` | Adds a shared schema and a `protocol` choice. The config declarations come from the schema and the HTTP config type includes `streamable-http`. | Not a direct port. Felan's extension rejects unknown fields and uses `httpTransport`, not Pi's shape, at `crates/felan-ext-mcp/src/config.rs:200-227`. | The extension's existing config cases are not Pi cases. If Felan adopts the shared Pi config later, record supported protocol values, invalid values and generated schema. | not applicable, Felan uses a separate MCP config parser. |
| `dist/index.js`, `dist/index.d.ts` and `package.json:3,14-18,54-60` | Exposes the changed client, config and protocol declarations and `./config-schema`. Adds `pi-schema` 1.8.0 and updates `cross-spawn` from 7.0.6 to 7.1.2. The changelog notes Windows batch-file argument handling at `CHANGELOG.md:15-16`. | No direct Rust package or `cross-spawn` copy identified. `crates/felan-ext-mcp/README.md:5-11` describes its distinct HTTP SDK contract. | Existing Rust MCP recorder cannot prove Pi's Windows stdio behavior. If Felan adopts Pi MCP later, compare argument handling with safe fixture arguments on Windows. | not applicable, Felan does not use Pi MCP exports or its stdio launcher. |
| `dist/oauth/callback.js:61-69` | Comment only. `closeAllConnections()` was already called. | No change for the separate extension or the host OAuth port. | No new case from this file. | not applicable, Felan does not load this Pi MCP OAuth callback. |
| `README.md` and `CHANGELOG.md:3-16` | Document stateless MCP, shared config and the Windows dependency fix. | Documentation for the checks above, not a separate Rust code path. | See the affected paths above. | not applicable, the docs cover the unused Pi MCP implementation. |

## pi-schema

| Changed file | Behaviour change | Rust counterpart | What will show it | State |
| --- | --- | --- | --- | --- |
| `package.json:3` | Version only. No `dist` JavaScript or declaration changed. | `crates/felan-agent/README.md:35` describes Rust's own validation and coercion. No change to copy in this release. | No new schema recording. | already, by source review. Pi only changed the schema package version. |
| `CHANGELOG.md:1-5` | Empty entry for 1.8.0 dated 2026-12-03. | Not a runtime file. | No new case. | not applicable, the changelog has no runtime change. |

## pi-telemetry

| Changed file | Behaviour change | Rust counterpart | What will show it | State |
| --- | --- | --- | --- | --- |
| `package.json:3` | Version only. No `dist` JavaScript or declaration changed. No changelog shipped in either copy. | No change to copy. | No new telemetry recording. | already, by source review. Pi only changed the telemetry package version. |

## pi-tui

| Changed file | Behaviour change | Rust counterpart | What will show it | State |
| --- | --- | --- | --- | --- |
| `dist/autocomplete.js:144-148,184-192` | Adds `--` before every nonempty fd pattern. Removes one leading `./` from paths reported by fd before filtering and display. fd can prefix a file such as `-config.ts` with `./`. | `crates/felan-tui-editor/src/autocomplete.rs:339-356,675-703` only adds `--` when the pattern starts with a dash and does not strip the returned prefix in the result loop. | Extend `crates/felan-tui-editor/cases/record.mjs:68-75,219-243` with a dash-leading fixture filename and fd argument assertions. Its current stub writes bare paths at `crates/felan-tui-editor/cases/fd.mjs:5-18`; teach it to emulate the prefix. Also record ordinary text after `--`. | done, `b3360093`. `recorded_completion_provider` covers `see @docs/-config` and `see @docs/config`. |
| `dist/components/editor.js:650-660` and `dist/keybindings.js:45-54`, `dist/keybindings.d.ts:117-127` | Moves `shift+backspace` and `shift+delete` into configurable defaults rather than forcing them in the editor. Existing defaults still delete. Explicit replacement bindings can turn the default shifted keys off. The `Input` also uses the shared keybindings. | `crates/felan-tui-editor/src/editor.rs:956-969` still forces the shifted keys. Default definitions at `crates/felan-tui-input/src/keybindings.rs:65-66` lack both defaults. | The editor case at `crates/felan-tui-editor/cases/record.mjs:44-46` already sends both default shifted keys. Add a replacement delete binding, assert that the shifted keys no longer delete, and verify default bindings in `crates/felan-tui-input/cases/record.mjs:231-256`. Check single-line defaults too. | done, `b3360093`. `recorded_keybindings` and `shifted-delete-overrides`. |
| `dist/components/input.js:1-5,36-50,169-179` and `dist/components/input.d.ts:25-34` | `setValue` moves the cursor to the end of the new string, records one undo state if the value changes and clears the previous edit action. Repeating the same value still moves the cursor and clears the action. Printable xterm modifyOtherKeys sequences now insert text along with Kitty CSI-u. The declaration documents the same setter signature. | `crates/felan-tui-editor/src/input.rs:82-93,277-282` clamps the old cursor and only decodes Kitty in this branch. | `crates/felan-tui-editor/cases/record.mjs:82-87,174-177` already calls `setValue`, but does not isolate a type, undo or kill/yank right around it. Add prefill, same-value reset, undo grouping, and xterm printable input. | done, `b3360093`. `input-prefill-and-undo` and `input-modify-other-keys`. |
| `dist/keys.js:1185-1189,1227-1255` | Printable decoding now rejects DEL and C1 as well as C0 in Kitty and modifyOtherKeys. | `crates/felan-tui-input/src/keys.rs:699-729` accepts DEL/C1 after the protocol checks. | `crates/felan-tui-input/cases/record.mjs:62,70-76,107-118` already includes Kitty DEL and ordinary modifyOtherKeys. Add C1 and DEL to both encodings and verify printable neighbours. | done, `b3360093`. `recorded_keys`. |
| `dist/index.js:26-29` and `dist/index.d.ts:20-23` | Re-exports the existing `decodePrintableKey` implementation at the package root. | `crates/felan-tui-input/src/lib.rs:13-17` already exports `decode_printable_key`. No Rust API addition. | Re-record the input cases for the underlying decoder. A root-import smoke check can verify the new Pi export. | already, `recorded_keys` exercises the exported decoder. |
| `dist/components/markdown.js:413-419,479-482,590-595,736-744` and `dist/components/markdown.d.ts:80-84` | Display math and raw HTML in a block use the enclosing style when there is one, such as a quote, otherwise the default style. Lists restore the enclosing style after the styled bullet or task marker. The declaration adds the private helper. | `crates/felan-tui-markdown/src/markdown.rs:476-495,604-633` still applies the default to block math and HTML and omits the enclosing prefix after the marker. | `crates/felan-tui-markdown/cases/record.mjs:29-38` covers quoted lists, standalone HTML and math. Add block HTML and display math inside a quote and assert ANSI styling with the same theme. | done, `b3360093`. `markdown_recordings` with `quoteBlocks`. |
| `dist/terminal-image.js:46-54,118-129` | Under GNU Screen, an inherited `COLORTERM` does not enable true color. `TERM` ending in `-direct` still does, and the explicit `PI_TRUE_COLOR` override still wins. Images and hyperlinks remain off for the default Screen branch. | `crates/felan-tui-core/src/terminal_image.rs:55-76,109-121` still uses the shared color hint in its Screen branch. `crates/felan-tui-screen/src/tui.rs:13-17` and `crates/felan-tui-widgets/src/image.rs:5-8` use the shared terminal-image implementation. No separate copy to update in either. | `crates/felan-tui-core/cases/record-images.mjs:14-26` covers `screen-256color` and `screen-direct` but not inherited `COLORTERM` with Screen. Add that case and the explicit `PI_TRUE_COLOR` opt-in. Repeat startup comparison through `crates/felan-tui/cases/record-capabilities.mjs:6-31`. | done, `b3360093`. `replay_images`. |
| `package.json:3` | Version only. No dependency change. | The pinned reference paths, not Cargo dependencies, need to change. | Retarget the TUI reference scripts listed below. | done, `b3360093`. `recorded_keys` and `replay_images` replay fixtures from the updated recorders. |

No changelog shipped in either copy.

## pi-coding-agent

There are 160 changed paths, excluding maps and local pnpm shims: 28 nonbundle JavaScript files, 17 declarations, 13 documentation files, three examples, one JSON schema, the manifest and the changelog, and 96 bundle paths. Twelve of the 28 runtime files have a Rust counterpart for at least one changed operation. That count includes checks where Felan uses its own implementation of the operation and no Rust behavior change is indicated. The table distinguishes those from code that Felan does not port.

| Changed file | Behaviour change | Rust counterpart | What will show it | State |
| --- | --- | --- | --- | --- |
| `dist/cli/credential-print.js:30-34` | Includes a provider in credential listing when the model runtime has configured auth even if the stored credential-type map omits it. | Not ported. This is Pi's standalone credential printer. Felan's local catalog and auth are exposed through its own setup flow at `crates/felan-daemon/src/provider/local/models.rs:315-327` and `crates/felan-daemon/src/provider/local/setup.rs:348-356`. | No Felan comparison invokes the Pi printer. A standalone Pi CLI check would list a configured provider without a stored credential type. | not applicable, Felan does not use the standalone credential printer. |
| `dist/core/agent-session-runtime.js:147-174,218-241,278-305` | Passes the custom directory when opening or creating a manager for switch, new, fork or import. Import still copies the file into the effective session directory. When reopening the current file for a fork, preserves the effective cwd override. | Not ported as a session replacement operation. Felan overrides Pi `newSession`, `switchSession`, `fork` and `importFromJsonl` to require registry admission at `apps/daemon/src/daemon/session-lifecycle.ts:204-212`. Its Rust daemon sets the session directory and cwd explicitly and validates restored identity at `crates/felan-daemon/src/session_lifecycle.rs:270-305`. | Existing `migration/session-cases/scenarios/session-cross-open.json` compares Felan registry admission. Test external-path and cwd override semantics at the transcript boundary in the session-manager row, not by enabling Pi's replacement API. | not applicable, Felan uses registry admission instead of Pi session replacement. |
| `dist/core/agent-session.js:93-102,1736-1816,2922-2930,3410-3433,3510-3547` | Rechecks whether a run started during awaited auth checks and queues the prepared input by `streamingBehavior` if so. Without that option it reports the existing queue error. `appendUsage` stores a usage entry and emits `entry_appended`. Tree selection resolves the destination leaf first. A selected user or custom message moves to its parent and returns text for the editor even when it is the current leaf. The existing session retry and recovery paths also pick up the new Pi AI patterns described below. | `crates/felan-engine/src/run.rs:222-261,392-415` queues before auth but may reject the later run claim. `crates/felan-engine/src/navigation.rs:12-29,99-121` compares the selected ID too early. `crates/felan-session/src/append.rs:59-77` already stores usage. `crates/felan-engine/src/cache_warming.rs:306-315` already emits the event for cache warming. `crates/felan-extension/src/session.rs:40-57` has no extension-facing usage append. | `migration/session-cases/scenarios/input-queue.json` covers queuing in an active run. Add a direct engine case with two prompts crossing the auth await and assert steer, follow-up, and the missing-option error. Add a current-leaf user or custom target to `migration/session-cases/scenarios/session-tree.json`. Felan's client keeps its own same-leaf guard at `apps/felan/src/tui/commands.ts:300-312` and `crates/felan-tui/src/commands.rs:837-841`, so test the daemon operation directly. Check draft restoration in a separate client case where the guard does not short-circuit. Add an extension fixture for storage, event, totals and exclusion from model context; `crates/felan-session/tests/parity.rs:150` reaches storage only. | done, `857150aa`. `tree_hooks_observe_the_resolved_destination`, `compact-branch` and `input-queue`. Felan reserves the run before auth and has no `appendUsage` caller. |
| `dist/core/compaction/branch-summarization.js:16-46,232-238` | Selects the common ancestor against the new leaf rather than the selected entry. A null destination has an empty branch. An abandoned user or custom message is no longer excluded merely because it was selected. The unchanged summary call picks up the new Pi AI retry patterns described below. | `crates/felan-compaction/src/branch.rs:19-39` takes a target ID and `crates/felan-engine/src/navigation.rs:23-29,99-121` supplies the selection before determining its actual parent. | Extend `crates/felan-compaction/tests/generate.mjs:350-385` and `migration/tools/tui-compare/scenarios/k5.mjs:35-45`. Existing summary cases reach branch collection; add root, current-leaf user and custom targets, with the exact summary input and hook preparation asserted. | done, `85d18b71` and `857150aa`. `branch-current-leaf-root-user` and `tree_hooks_observe_the_resolved_destination`. |
| `dist/core/export-html/index.js:103-123` | Uses replacement functions for CSS, viewer code, session data and embedded libraries. The exporter now preserves the literal `$&` in highlight.js and the two `$` characters in the cost expression. | `crates/felan-daemon/src/session_files/render.rs:29-39` already writes bytes literally, but `crates/felan-daemon/src/session_files/html/template.html:1048,2889` still contains the old generated bytes. | Confirmed in `migration/session-cases/reference/session-export-html/exports/session.html:2193,4034`. The version at `750dda322ad0932df28f7d1b498ef4ba467d41e1`, at the same lines, has `{{HIGHLIGHT_JS}}` at the replacement site and drops the currency marker. The new recording has `$&` and `$${totalCost...}`. Regenerate the template and theme CSS through `crates/felan-daemon/tests/export-template.mjs:13-30`, then compare `migration/session-cases/scenarios/session-export-html.json:2-10`. Assert both literal strings. | done, `30532471`. `m1/session-export-html` and `k4/session-export-html`. |
| `dist/core/extensions/loader.js:123-129,323-327` | Adds `pi.appendUsage(record)` to the extension API. The loader requires an active extension before delegating the record. | Not ported as the JavaScript loader. Rust extensions use `crates/felan-extension/src/session.rs:40-57` and engine access at `crates/felan-engine/src/session_access.rs:104-114`. The session API is the place to add equivalent usage behavior if needed. | Add a usage case to `crates/felan-extension/tests/generate.mjs:24-30` or the engine oracle. Existing extension loading tests do not call the new method. | not applicable, Felan does not use the loader action. `857150aa` found no `appendUsage` caller. |
| `dist/core/extensions/runner.js:212-218` | Binds the extension runtime's `appendUsage` action. | Not ported as a JavaScript binding. Rust has direct `SessionAccess` calls in `crates/felan-extension/src/session.rs:40-57`, with no current `append_usage` method there. | Use the same extension-origin usage fixture as the `agent-session.js` row. It should verify the call reaches the session rather than inspect the JavaScript runner wiring. | not applicable, `857150aa` found no Felan caller for the bound `appendUsage` action. |
| `dist/core/footer-data-provider.js:70-82` | Pi's standalone footer polls instead of watching for branch changes under Windows-mounted WSL repos even when the kernel is the only WSL signal. | Not ported. Felan's powerline extension queries Git itself at `packages/ext-powerline/src/git.ts:70-105` instead of instantiating Pi's footer provider. | Existing Felan powerline panels do not exercise this branch. A Pi comparison would use `/mnt/<drive>` with WSL variables unset. | not applicable, Felan does not use Pi's standalone footer. |
| `dist/core/keybindings.js:7-12,55-65` | Uses shared WSL detection to choose Windows defaults for follow-up, dequeue and image paste. The changed delete defaults in its declaration come from Pi TUI. | Felan uses its own defaults in `apps/felan/src/tui/keybindings.ts:30-48`, with both follow-up keys always present. Rust matches that choice at `crates/felan-tui-dialogs/src/keybindings.rs:168-176`. Do not copy Pi's standalone WSL defaults over it. The shared shifted delete change belongs to `felan-tui-input`. | Recheck Felan's own resolver in `crates/felan-tui-dialogs/cases/record.mjs:12-19` and the shared binding cases in `crates/felan-tui-input/cases/record.mjs:231-256`. No distinct Felan WSL case is implied by Pi's standalone bindings. | not applicable, Felan uses its own defaults at `apps/felan/src/tui/keybindings.ts:30-48`. |
| `dist/core/mcp-config-schema.js:1-150` | Adds the shared `mcp.json` schema builder, including MCP protocol options, Pi exposure, global and project entries, provider auth, and settings. | Not ported. Felan's configured MCP extension uses its own parser at `crates/felan-ext-mcp/src/config.rs:200-227`. See the reachability check below. | Existing `crates/felan-ext-mcp/tests/generate.mjs` checks a different config. A Pi schema test can compare the emitted artifact; no new Felan case is needed. | not applicable, Felan uses a separate MCP config parser. |
| `dist/core/mcp-servers.js:3-9,39-60` | Exports the exposure values and alias for the schema builder. Replaces array membership with set membership for the same values. | Not ported. This is Pi's MCP registration and validation, not Felan's separate gateway config at `crates/felan-ext-mcp/src/config.rs:200-227`. | The Pi config schema and existing exposure validation checks distinguish export wiring from validation behavior. No Felan runtime change. | not applicable, Felan does not use Pi MCP registration. |
| `dist/core/model-resolver.js:35-40` | Changes the Pi default for `opencode` from removed `kimi-k2.7-code` to `kimi-k3.1-pro`. | `crates/felan-catalog/data/catalog.json:34` still holds the old Pi value. Felan has a separate default override at `apps/felan/src/providers/model-defaults.ts:6-51` and `crates/felan-catalog/src/host/defaults.rs:5-49`. | `crates/felan-catalog/tests/builtin.rs:10-38` detects the generated value. Add or recheck a bare `opencode` selection in `crates/felan-catalog/tests/selection.mjs:6-9`. Do not silently replace Felan's deliberate override. | done, `a3771264`. `references_scope_cli_and_initial_settings_match_pi`. Felan keeps its separate default. |
| `dist/core/remote-catalog-provider.js:147-196` | On restore or remote load, relabels old OpenRouter `openrouter-images` definitions as `openrouter-chat-images` when the list has the old name and no `openrouter-chat-images` entry. Mixed or new catalogs stay unchanged. | `crates/felan-catalog/src/discovery.rs:51-98` and the offline restoration at `crates/felan-catalog/src/registry.rs:379-387` load these lists. | The loopback `crates/felan-catalog/tests/discovery.mjs:6-8` calls the changed code. Add old stored, old remote, mixed and new versions to it or `crates/felan-catalog/tests/restored.mjs:4-5`. Check the image request API after restoration, without rewriting custom `models.json` entries. | done, `a3771264`. `offline_catalog_restoration_matches_pi` and `catalog_discovery_matches_pi_over_loopback`. |
| `dist/core/resolve-config-value.js:130-145` | Sends shell-backed config commands by argv, stdin or environment as reported by `getShellConfig`. With Windows Bash environment transport, the command goes in `PI_BASH_COMMAND`, not argv. | The Rust model host resolves command-backed auth at `crates/felan-daemon/src/provider/local/models.rs:315-327,339-356`. On Windows it chooses `cmd.exe /c`, not Pi's Bash, so the argv transport fix is not a drop-in change. | Add a fixture for long and multiline command-backed auth on Windows only through the isolated host oracle. Check which shell and transport Felan actually uses before changing Rust. | open, K27 leaves Windows command-backed credentials to W1 `T-EBEF90` in `30532471`. |
| `dist/core/session-manager.js:647-675,768-779,793-827,1355-1408,1453-1463` | Distinguishes the opened file, effective cwd, and custom session directory. Opening a file without a custom directory uses the effective cwd's default for future files. A directory equal to that default is not custom. Creates directories when a file is first written. | `crates/felan-session/src/transcript.rs:185-206,378-388` defaults the directory to the open file's parent and infers default status by path comparison. Daemon callers that pass both paths explicitly are separate. | `crates/felan-session/tests/generate.mjs:154-184,197-207,231-235` covers fork, directory listing, pending creation and open. Add a file outside the default folder, a cwd override, default and custom directories, and the first write and next fork. | done, `857150aa`. `opened_file_and_future_session_directory_are_independent`. |
| `dist/core/skills.js:254-271` | Copies parsed string metadata so V8 no longer needs to retain the original large skill file body. It does not change the stored text. | `crates/felan-engine/src/resources.rs:135-140` already owns Rust skill metadata instead of retaining a JavaScript substring. | The existing `migration/session-cases/scenarios/skill-commands.json` and the `/skill:sample` case in `crates/felan-engine/tests/generate.mjs:81-87` cover output. No Rust allocation change needed. | already, by source review. `m1/skill-commands` checks the resulting commands. |
| `dist/core/tools/bash.js:72-89` | Pi's built-in Bash tool now uses the shell's selected command transport, including `PI_BASH_COMMAND` for Windows Bash. | Not ported as Pi's tool. Felan asks the SDK for no built-in tools at `packages/agent-core/src/session.ts:222-229`, and its runtime-backed tool calls `runtime.shell` at `packages/agent-core/src/tools.ts:22-42`. The native execution check belongs to `dist/utils/shell.js` below. | Existing `crates/felan-tools/tests/generate.mjs` records Felan's own tools. Use the runtime shell comparison for the Windows transport, not Pi's built-in Bash tool. | not applicable, Felan does not load Pi's Bash tool. |
| `dist/extensions/codemode/execute.js:540-545,689-695,756-769` | Supplies the session ID to classifier and image calls in the optional Codemode `models` global. | Not ported. Felan calls `createCodemodeExtension({ mode, models: false })` at `apps/felan/src/providers/codemode.ts:4-10`; Rust also omits that global at `crates/felan-ext-codemode/README.md:3`. The separate bundled wrapper fix applies to Felan. | `crates/felan-ext-codemode/record.mjs:11-15,24-25` imports the module with models disabled. No session-ID forwarding case unless Felan exposes the global. Use a new shadowing case for the independent wrapper change. | not applicable, Felan disables Codemode `models`. `sandbox-globals` verifies it in `e025f61b`. |
| `dist/extensions/llama/provider.js:16-29,52-57,207-211` | Includes unloaded non-preset llama.cpp models in the routable list when router autoload is enabled. Uses `context_length` when loaded `meta.n_ctx_train` is unavailable. Template probing still only looks at loaded models. | Felan imports the provider at `apps/felan/src/providers/llama/sdk.ts:42-53`. `crates/felan-models-llama/src/provider.rs:206-217,253-261,326-327` still filters unloaded models by preset and reads `meta.n_ctx_train`. | `crates/felan-models-llama/cases/record.mjs:110-112,145-167` and K16 `llama-discovered-models` reach provider listing. Add an unloaded non-preset with autoload on and off, a failed model and a `context_length` assertion. | done, `b304c9f1`. `refresh-non-preset-autoload-true` and `refresh-non-preset-autoload-false`. |
| `dist/extensions/mcp/config.js:35-44` | Exports the existing `enabled`, `exposure` and `toolExposure` override key list for the schema. Merge rules do not change here. | Not ported. Felan's separate MCP extension loads its own config through `packages/ext-mcp/src/extension.ts:2-14` and `crates/felan-ext-mcp/src/config.rs:200-227`. | No new Felan case. Pi schema generation consumes the export. | not applicable, Felan does not load this Pi MCP config. |
| `dist/extensions/mcp/runtime.js:20-36,272-355,387-417` | Accepts explicit stateless mode and auto fallback to it. Retries qualifying stdio failures on one fresh process and follows stateless tool-list changes with a subscription that can reopen. | Not ported and not reached by Felan's SDK composition, as traced below. | Felan's existing K8 MCP cases and `crates/felan-ext-mcp/tests/record-streamable.mjs:6-15` compare its own client, not Pi stateless behavior. No new Felan parity case. | not applicable, Felan does not load the Pi MCP runtime. |
| `dist/index.js:50-54` | Re-exports `SHELL_COMMAND_ENV_VAR`. | Not ported as a package export. `apps/daemon/src/daemon/processes.ts:174-185` consumes only the `shell` selection from `getShellConfig`. The Rust execution check is below. | The runtime shell oracle can check `commandTransport` and the constant together. The export does not require a separate native case. | not applicable, Felan does not use the Pi package export. |
| `dist/modes/interactive/components/tree-selector.js:1,947-957` | Decodes printable Kitty CSI-u and xterm modifyOtherKeys sequences before extending the search and unfolding the results. | `crates/felan-tui-dialogs/src/tree_navigator.rs:753-763` ports Felan's own navigator. `apps/felan/src/tui/tree-navigator.ts:349-357,428-431` still applies the client's plain-text check rather than importing Pi's selector. | Extend the UTF-16 tree search in `crates/felan-tui-dialogs/cases/record.mjs`. First compare Felan's own client on the encoded keys. Do not copy standalone behavior when the Felan oracle still rejects it. | not applicable, Felan uses its own tree selector. `tree-search-encoded-text` verifies its behavior in `b3360093`. |
| `dist/modes/interactive/interactive-mode.js:192-243,988-996,2964-2974,3680-3837,4883-4896,5003-5010,5063-5070,5304-5369` | Pi's standalone UI resumes external files by path, passes custom directories to list and fork, permits a selected user or custom leaf to return to the editor, and updates the footer for usage. It records terminal loss, gives cleanup up to five seconds and exits 129. Its llama.cpp login waits for refreshed model availability and changes its selection guidance. | Not ported. Felan runs a separate client and daemon. Its client detaches on dispose at `apps/felan/src/tui/controller.ts:309-315`; tree changes reach `navigateTree` at `apps/daemon/src/daemon/commands.ts:411-417`. See the agent-session and llama provider rows for shared behavior. | Use existing Felan detach, tree and K16 setup comparisons for those paths. No Felan case should assert Pi's standalone exit code or resume wording. Check Felan's own llama login wording only if its setup flow changes. | not applicable, Felan uses a separate client and daemon. |
| `dist/utils/clipboard-image.js:183-195` | Passes platform and environment to shared WSL detection before choosing Linux image clipboard routes. A Linux environment with only `WSL_INTEROP` now takes the WSL branch. | Not ported as this image reader. Felan's client builds bindings from Pi TUI at `apps/felan/src/tui/keybindings.ts:30-71`; Pi coding-agent's paste route is in its standalone interactive mode. No Felan import of this reader was found. | No direct Felan recording. A Pi clipboard test would stub clipboard commands and supply Linux WSL input. | not applicable, Felan does not load Pi's standalone image paste path. |
| `dist/utils/clipboard.js:125-136` | Uses shared WSL detection for the text copy fallback after other routes fail. `WSL_INTEROP` now qualifies. | Not ported in the Rust tree copy path. Felan TypeScript uses Pi `copyToClipboard` at `apps/felan/src/tui/tree-navigator.ts:2,50,320-325`; Rust calls a callback at `crates/felan-tui-dialogs/src/tree_navigator.rs:570-591`, and its client currently supplies a callback that fails at `crates/felan-tui/src/commands.rs:803-809`. This is a separate clipboard gap, not evidence that the TypeScript path is unused. | Existing dialog cases use injected copy behavior. A client clipboard parity check needs stubbed clipboard commands or captured OSC 52 output; do not read or overwrite the host clipboard. | open, the U8 follow-up needs a native tree-copy adapter and WSL test. The callback at `crates/felan-tui/src/commands.rs:806` fails. |
| `dist/utils/shell.js:6-47` | Windows `bash.exe` and `bash` receive the command in `PI_BASH_COMMAND`. The runner removes the variable before handing off to the command. Legacy WSL launchers retain stdin, WindowsApps launchers do not take the environment route, and other shells keep argv. | `crates/felan-runtime/src/host.rs:179-197,277-286` uses `-c` plus the command for both process and captured POSIX shells. The Felan TypeScript host also has its own argv path at `packages/agent-core/src/host-agent-runtime.ts:183-190`. | `crates/felan-runtime/tests/reference.mjs:229-235` imports Pi and returns shell and args, but not `commandTransport`. Extend the Windows case to capture transport, complete long and multiline commands, and confirm the variable is absent in child environments. Check Felan's host separately before changing its Rust counterpart. | open, W1 `T-EBEF90` still needs native Windows Bash lookup and transport comparisons. `crates/felan-runtime/tests/reference.mjs:229-235` does not capture transport. |
| `dist/utils/wsl.js:1-22` | Adds a Linux guard and recognizes `WSL_INTEROP` in addition to `WSL_DISTRO_NAME` and `WSLENV`. Keeps the `/proc/version` fallback and puts it behind the guard. | Not ported as a shared helper. Felan's app keybindings and Git footer do not use it. Felan TypeScript tree copy can reach it through the clipboard utility, which has no native WSL counterpart as noted above. | Existing Rust client comparisons do not run it. Include a Linux `WSL_INTEROP` fixture if adding native clipboard parity. | open, the U8 tree-copy follow-up needs a WSL fallback and an isolated `WSL_INTEROP` fixture. See the `clipboard.js` row. |

### Retry and overflow in the engine and compaction

The new patterns are in `pi-ai`, not separate edits to coding-agent's compaction implementation. `dist/core/agent-session.js:2568-2575,3183-3188` tests overflow before its generic retry decision. `dist/core/compaction/compaction.js:480-491,518-535` calls Pi AI's `retryAssistantCall` for summary generation; `dist/core/compaction/branch-summarization.js:232-238` uses that same path. The bundled copies are in `dist/bundle/chunks/chunk-KBNQNV33.js:8` and `dist/bundle/chunks/chunk-6FED4JSS.js:13`.

- Pi AI recognizes `Throttling error:` at the start of the message, `upstream SSE stream failed`, and `Provider stopped with: MALFORMED_RESPONSE` as retryable (`pi-ai/dist/utils/retry.js:38-44,71-75,121-128,261-267`). Update the engine's separate `crates/felan-engine/src/retry/retryable_provider_error_pattern.txt` as used at `crates/felan-engine/src/retry.rs:11-38`, and the compaction `TRANSIENT` table at `crates/felan-compaction/src/patterns.rs:33-103` as used at `crates/felan-compaction/src/summarize.rs:96-110`. The compaction `NON_OVERFLOW` table already knows throttling at `crates/felan-compaction/src/patterns.rs:137-145`; that exclusion alone does not make it retryable.
- Pi AI recognizes `decoded body exceeds 50331648 bytes`, with any decimal byte count, as context overflow (`pi-ai/dist/utils/overflow.js:39-46,142-162`). Update `crates/felan-engine/src/retry/overflow_patterns.txt` to keep that error out of generic retry and `crates/felan-compaction/src/patterns.rs:105-135` so `crates/felan-compaction/src/decision.rs:16-29,94-114` can choose compaction. Preserve the existing non-overflow exclusions.
- Existing `crates/felan-compaction/tests/generate.mjs:299-303,384-385,399-425` covers dropped-stream summary retries and older overflow text. Add the three new error texts to summary and branch retry cases. Add the byte-limit text to overflow decisions and a loopback HTTP 400 to `migration/session-cases/scenarios-native-compaction/compact-overflow.json` or a sibling case. Assert a compaction attempt before a new model turn, rather than a generic retry of the original request.

### Which MCP path Felan uses

Felan's normal SDK composition does not reach Pi's MCP `2026-07-28` implementation. Pi's standalone main adds the built-in MCP factory at `dist/main.js:500` and `dist/extensions/index.js:5-12`. Pi's SDK uses a supplied loader at `dist/core/sdk.js:69-82`. Felan passes that loader at `packages/agent-core/src/session.ts:197-229`, with explicit factories and `noExtensions: true` at `packages/agent-core/src/resource-loader.ts:54-68`. The default host registers `@felan-ai/ext-mcp` at `apps/felan/src/host.json:32`. That extension imports the SDK client at `packages/ext-mcp/src/manager.ts:1-18` and connects through it at lines 232-263. The Rust counterpart implements this separate path at `crates/felan-ext-mcp/src/transport.rs:109-125,168-204`. Do not add Pi's stateless transport or schema to this Rust port unless Felan separately enables it.

### Declarations, docs and generated bundles

The 17 declarations do not add another runtime path. `dist/core/agent-session.d.ts:219-231,577-598` and `dist/core/compaction/branch-summarization.d.ts:66-82` expose the navigation helper and nullable leaf. `dist/core/extensions/index.d.ts:6-8`, `dist/core/extensions/types.d.ts:1323-1329,1628-1633,1707-1710` and `dist/index.d.ts:5-8,43-45` expose the usage API, tree types and shell constant. `dist/core/session-manager.d.ts:230-262,388-395` describes the effective and custom directories. `dist/core/keybindings.d.ts:240-251` exposes shifted delete defaults. `dist/core/bug-report.d.ts:132-137`, `dist/core/crash-log.d.ts:2-10` and `dist/modes/interactive/interactive-mode.d.ts:226-232,388-425` describe the standalone terminal-loss handling. `dist/core/mcp-config-schema.d.ts:1-83`, `dist/core/mcp-servers.d.ts:3-79`, `dist/extensions/mcp/config.d.ts:52-61` and `dist/extensions/mcp/runtime.d.ts:92-105` describe the schema and runtime helpers. `dist/extensions/llama/client.d.ts:17-24` adds `context_length`; `dist/utils/shell.d.ts:1-11` adds environment transport; `dist/utils/wsl.d.ts:1-8` adds the platform parameter.

`package.json:3,43-64` updates the Pi dependencies, adds `pi-schema`, and updates `cross-spawn` to 7.1.2 and `minimatch` to 11.0.9. The Windows batch argument handling is for Pi's subprocesses, not a Rust dependency update (`CHANGELOG.md:33`). The glob change does warrant checking Felan's model scope. Pi calls `minimatch` at `dist/core/model-resolver.js:265-269`; Rust has separate bounded expansion at `crates/felan-catalog/src/resolver/scope/brace.rs:3-14,43-52` and handles a rejected expansion at `crates/felan-catalog/src/resolver/scope/glob.rs:18-31`. Re-record `crates/felan-catalog/tests/scope.mjs:4-8` with the installed version and compare representative patterns and bounded failure. The documented Pi limit is 100,000 expansions (`CHANGELOG.md:34`). It does not set the Rust limit.

The shipped `CHANGELOG.md:3-71` covers the release. `docs/extensions.md:1697-1720`, `docs/session-format.md:112-116`, `docs/sessions.md:24-27,65-70` and `docs/sdk.md:63-67` document usage entries, session placement and prompt queuing. `docs/keybindings.md:71-77`, `docs/terminal-setup.md:218-224,265-270` and `docs/llama-cpp.md:4-65,70-73,99-104,130-133` document terminal defaults and llama.cpp setup. `docs/mcp.md:59-119,143-148,201-220` documents protocol and auth and `schemas/mcp.schema.json:1-306` ships the generated schema. `docs/docs.json:169-179`, `docs/models.md:6-12,157-176,196-201`, `docs/providers.md:7-13` and the new `docs/subscriptions.md:1-96` document provider, classifier and subscription choices. `docs/skills.md:75-81` clarifies that Pi parses but ignores `allowed-tools`. `examples/extensions/overlay-qa-tests.ts:974-985,1412-1422` and `examples/extensions/overlay-test.ts:84-101` decode printable keys in example overlays. `examples/sdk/12-full-control.ts:22-26` substitutes `claude-sonnet-4-6` for the removed `claude-sonnet-4-5`. None of these files introduces a separate native runtime path.

The bundle inventory has 42 removed paths, 44 new paths and 10 modified paths. These are generated copies of coding-agent and dependency changes, plus chunk name and import hash changes. The Codemode worker is an exception to relying on the nonbundle coding-agent diff alone. `dist/bundle/chunks/codemode-worker.js:443,479` removes the parameters that prevented local declarations of `tools` and `console`. Felan imports the corresponding `pi-codemode` implementation through `dist/extensions/codemode/execute.js:5`. The Rust VM and the new regression are covered in the `pi-codemode` section. The image split appears in `dist/bundle/chunks/openrouter-chat-images-3V4TR7TT.js`, `dist/bundle/chunks/openrouter-images-UBTJFBR6.js` and shared `dist/bundle/chunks/chunk-BSRKXBKS.js`. Compare the full bundle path inventory with:

```sh
diff -qr -x '*.map' \
  /tmp/ra-out/sync/pi-1.7.0/pi-coding-agent/dist/bundle \
  /tmp/ra-out/sync/pi-1.8.0/pi-coding-agent/dist/bundle
```

The local `node_modules/.bin/pi` and `node_modules/.bin/pi-ai` shims install or retarget launchers. Rust does not use them. The bundle review does not prove that every rewritten minified region has the same behavior as its unbundled source.

## Model catalog changes

`crates/felan-catalog/scripts/reference.mjs:5-7,19-29` finds the installed Pi packages and gives the generator an offline, temporary home. `crates/felan-catalog/scripts/generate.mjs:4-31` reads Pi's two package versions, generation time, built-in provider definitions and model lists, environment key names, Pi's default models and the model schemas. It writes `crates/felan-catalog/data/catalog.json` only with `--write`. The checked-in file still identifies both Pi packages as 1.7.0 at lines 2-4. `crates/felan-catalog/src/catalog.rs:37-67` embeds that file with `include_str!` and parses it. Cargo does not generate it. Chat models are decoded into the typed model list. Image, classifier and provider data remain available through the full provider lists at `crates/felan-catalog/src/catalog.rs:74-87`. Felan's own defaults are separate, in `apps/felan/src/providers/model-defaults.ts:6-51` and `crates/felan-catalog/src/host/defaults.rs:5-49`.

Regenerate `crates/felan-catalog/data/catalog.json` with `node crates/felan-catalog/scripts/generate.mjs --write` once the worktree's installed packages resolve to 1.8.0. Check the full generated file, provider order, model order and supported thinking levels with `crates/felan-catalog/tests/builtin.rs:10-38,77-107`. Review fixtures that expect removed IDs, old defaults or old prices; do not copy edited JSON model fields into adapters. The typed adapters do need the new API routing described above, and the daemon's discovery checks need to retain the distinction between static and remote models.

`pi-ai/dist/providers/data/.manifest.json:1` changes `generatedAt` from `2026-11-27T16:40:10.684Z` to `2026-12-03T12:16:54.054Z`, updates the structure hash and changes hashes for the 26 payloads below. Schema version remains `6`. No provider data filename was added or removed. Pi turns this date into a numeric timestamp in `pi-ai/dist/providers/all.js:63-66`. Rust gives that timestamp to the stored-model selection logic in `crates/felan-catalog/src/registry.rs:379-387` and `crates/felan-catalog/src/restored.rs:9-39`.

The OpenRouter payload has 12 entries for `openrouter-chat-images` and 56 for `openrouter-images`, compared with 74 entries under the old `openrouter-images` name (`pi-ai/dist/providers/data/openrouter.json:1`). Baseten and OpenCode Go gain five and three System One entries respectively. Their model base URLs are `https://inference.baseten.co/v1` and `https://opencode.ai/inference/go/systemone/v1`; all eight specify state image URLs without the opt-in header (`pi-ai/dist/providers/data/baseten.json:1`, `pi-ai/dist/providers/data/opencode-go.json:1`).

Radius gains seven static `pi-decision` and seven static `pi-image` entries (`pi-ai/dist/providers/data/radius.json:1`). Pi's existing Radius provider includes the static models until it knows the account catalog and already dispatches both API names (`pi-ai/dist/providers/radius.js:13-35,77-80`). Rust already parses corresponding dynamic metadata at `crates/felan-catalog/src/discovery/radius.rs:55-60`, but the typed availability predicates at `crates/felan-models-classifiers/src/discovery.rs:14-29` do not admit either API. The Felan host asks Pi for available image models and dispatches the selected model at `apps/felan/src/providers/models.ts:66-70,197-204`. Do not treat a catalog regeneration as Radius request parity. Add a loopback comparison for authenticated static models, remote replacement and actual typed dispatch. This work would use unchanged Pi transport modules and is a dependency of exposing the new static Radius entries, not a rewrite of the chat adapter.

This inventory compares the actual payloads, not the README lists. Each source JSON file has one line. Keys are API, model type and ID, so a change of API can appear as an addition and a removal under the same ID. The 26 files have 84 additions, 97 removals and 161 edited entries. Each added or removed model includes its token limits and cost when present. Edited models list every differing field, including changes other than price or token limits. A value marked `absent` has no key in that version.

### amazon-bedrock

`pi-ai/dist/providers/data/amazon-bedrock.json:1`

- Pi added `global.amazon.ergo-1.0`, chat via `bedrock-converse-stream`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":1,"output":3,"cacheRead":0.03,"cacheWrite":1.25}`.
- Pi added `us.amazon.ergo-1.0`, chat via `bedrock-converse-stream`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":1.1,"output":3.3,"cacheRead":0.033,"cacheWrite":1.375}`.

### anthropic

`pi-ai/dist/providers/data/anthropic.json:1`

- Pi removed `claude-sonnet-4-5`, chat via `anthropic-messages`, with `contextWindow: 200000`, `maxTokens: 64000`, `cost: {"input":3,"output":15,"cacheRead":0.3,"cacheWrite":3.75}`.
- Pi removed `claude-sonnet-4-5-20250929`, chat via `anthropic-messages`, with `contextWindow: 200000`, `maxTokens: 64000`, `cost: {"input":3,"output":15,"cacheRead":0.3,"cacheWrite":3.75}`.

### azure

`pi-ai/dist/providers/data/azure.json:1`

- For `gpt-daybreak-blue-latest`, chat via `azure-openai-responses`, `cost.cacheRead` changed from `0.4` to `0.5`; `cost.cacheWrite` changed from `5` to `6.25`; `cost.input` changed from `4` to `5`; `cost.output` changed from `20` to `30`; `cost.tiers` changed from `[{"inputTokensAbove":272000,"input":8,"output":30,"cacheRead":0.8,"cacheWrite":10}]` to `[{"inputTokensAbove":272000,"input":10,"output":45,"cacheRead":1,"cacheWrite":12.5}]`.

### baseten

`pi-ai/dist/providers/data/baseten.json:1`

- Pi added `zai-org/GLM-5.4`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 262144`, `cost: {"input":1.4,"output":4.4,"cacheRead":0.14,"cacheWrite":0}`.
- Pi added `decision-models/baseten-bison-latest`, classifier via `typesafe-system-one`, with `contextWindow: 135168`, `cost: {"input":0.1,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `decision-models/baseten-elephant-9b-latest`, classifier via `typesafe-system-one`, with `contextWindow: 16384`, `cost: {"input":0.035,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `decision-models/baseten-groundhog-latest`, classifier via `typesafe-system-one`, with `contextWindow: 16384`, `cost: {"input":0.035,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `decision-models/baseten-joey-2b-latest`, classifier via `typesafe-system-one`, with `contextWindow: 16384`, `cost: {"input":0.01,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `decision-models/baseten-mammoth-27b-latest`, classifier via `typesafe-system-one`, with `contextWindow: 16384`, `cost: {"input":0.1,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `deepseek-ai/DeepSeek-V4-Flash-0731`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 384000`, `cost: {"input":0.13,"output":0.26,"cacheRead":0.028,"cacheWrite":0}`.
- Pi removed `deepseek-ai/DeepSeek-V4.1-Flash`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 262144`, `cost: {"input":0.3,"output":1.2,"cacheRead":0.007,"cacheWrite":0}`.
- Pi removed `deepseek-ai/DeepSeek-V4.1-Flash-Fast`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":0.6,"output":2.4,"cacheRead":0.014,"cacheWrite":0}`.
- Pi removed `nvidia/NVIDIA-Nemotron-3-Ultra-550B-A55B`, chat via `openai-completions`, with `contextWindow: 202800`, `maxTokens: 202800`, `cost: {"input":0.6,"output":2.4,"cacheRead":0.12,"cacheWrite":0}`.
- Pi removed `openai/gpt-oss-120b`, chat via `openai-completions`, with `contextWindow: 128072`, `maxTokens: 128072`, `cost: {"input":0.1,"output":0.5,"cacheRead":0.1,"cacheWrite":0}`.
- Pi removed `zai-org/GLM-5.2-Fast`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 262144`, `cost: {"input":2.1,"output":6.6,"cacheRead":0.21,"cacheWrite":0}`.

### deepseek

`pi-ai/dist/providers/data/deepseek.json:1`

- For `deepseek-flash`, chat via `openai-completions`, `compat.supportsMidConvoSystemMessages` changed from `absent` to `true`.
- For `deepseek-v4-pro`, chat via `openai-completions`, `compat.supportsMidConvoSystemMessages` changed from `true` to `absent`.

### fireworks

`pi-ai/dist/providers/data/fireworks.json:1`

- Pi added `accounts/fireworks/routers/kimi-k3-spot`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 1048576`, `cost: {"input":2.1,"output":10.5,"cacheRead":0.21,"cacheWrite":0}`.
- For `accounts/fireworks/models/inkling-2-small`, chat via `anthropic-messages`, `maxTokens` changed from `131072` to `262144`.

### github-copilot

`pi-ai/dist/providers/data/github-copilot.json:1`

- For `gemini-4-argon`, chat via `openai-completions`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `gemini-4-carbon`, chat via `openai-completions`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.

### google-vertex

`pi-ai/dist/providers/data/google-vertex.json:1`

- Pi removed `gemini-2.5-flash`, chat via `google-vertex`, with `contextWindow: 1048576`, `maxTokens: 65536`, `cost: {"input":0.3,"output":2.5,"cacheRead":0.03,"cacheWrite":0}`.
- Pi removed `gemini-2.5-flash-lite`, chat via `google-vertex`, with `contextWindow: 1048576`, `maxTokens: 65536`, `cost: {"input":0.1,"output":0.4,"cacheRead":0.01,"cacheWrite":0}`.
- Pi removed `gemini-2.5-pro`, chat via `google-vertex`, with `contextWindow: 1048576`, `maxTokens: 65536`, `cost: {"input":1.25,"output":10,"cacheRead":0.125,"cacheWrite":0}`.
- For `gemini-4-argon`, chat via `google-vertex`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `gemini-4-carbon`, chat via `google-vertex`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.

### google

`pi-ai/dist/providers/data/google.json:1`

- For `gemini-2.5-pro`, chat via `google-generative-ai`, `cost.cacheRead` changed from `0.125` to `0.075`; `cost.input` changed from `1.25` to `0.75`; `cost.output` changed from `10` to `3.75`; `cost.tiers` changed from `[{"inputTokensAbove":200000,"input":2.5,"output":15,"cacheRead":0.25,"cacheWrite":0}]` to `absent`.
- For `gemini-4-argon`, chat via `google-generative-ai`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `gemini-4-carbon`, chat via `google-generative-ai`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.

### groq

`pi-ai/dist/providers/data/groq.json:1`

- For `openai/gpt-oss-120b`, chat via `openai-completions`, `compat.supportsStrictMode` changed from `true` to `false`; `cost.cacheRead` changed from `0.075` to `0.17`; `cost.input` changed from `0.15` to `0.33`; `cost.output` changed from `0.6` to `0.71`.
- For `openai/gpt-oss-20b`, chat via `openai-completions`, `compat.supportsStrictMode` changed from `true` to `false`; `cost.cacheRead` changed from `0.0375` to `0.09`; `cost.input` changed from `0.075` to `0.17`; `cost.output` changed from `0.3` to `0.36`.
- For `openai/gpt-oss-safeguard-20b`, chat via `openai-completions`, `compat.supportsStrictMode` changed from `true` to `false`; `cost.cacheRead` changed from `0.0375` to `0.09`; `cost.input` changed from `0.075` to `0.17`; `cost.output` changed from `0.3` to `0.36`.
- For `qwen/qwen3.8-27b`, chat via `openai-completions`, `compat.supportsStrictMode` changed from `true` to `false`.

### huggingface

`pi-ai/dist/providers/data/huggingface.json:1`

- Pi added `Amazon-FMR/Ergo`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":0.9,"output":2.7,"cacheRead":0.027,"cacheWrite":0}`.
- Pi added `LiquidAI/LFM2.5-24B-A2B`, chat via `openai-completions`, with `contextWindow: 128000`, `maxTokens: 128000`, `cost: {"input":0.05,"output":0.7,"cacheRead":0.025,"cacheWrite":0}`.
- Pi added `Qwen/Qwen2.5-72B-Instruct`, chat via `openai-completions`, with `contextWindow: 32768`, `maxTokens: 8192`, `cost: {"input":0.36,"output":0.4,"cacheRead":0,"cacheWrite":0}`.
- Pi added `Qwen/Qwen3-14B`, chat via `openai-completions`, with `contextWindow: 40960`, `maxTokens: 32768`, `cost: {"input":0.12,"output":0.24,"cacheRead":0,"cacheWrite":0}`.
- Pi added `Qwen/Qwen3-VL-8B-Instruct`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 32768`, `cost: {"input":0.25,"output":0.75,"cacheRead":0.12,"cacheWrite":0}`.
- Pi added `RadixArk/DaisyRose-27B`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 262144`, `cost: {"input":0.15,"output":1.875,"cacheRead":0.0375,"cacheWrite":0}`.
- Pi removed `MiniMaxAI/MiniMax-M2`, chat via `openai-completions`, with `contextWindow: 204800`, `maxTokens: 131072`, `cost: {"input":0.3,"output":1.2,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `MiniMaxAI/MiniMax-M2.1`, chat via `openai-completions`, with `contextWindow: 204800`, `maxTokens: 131072`, `cost: {"input":0.3,"output":1.2,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `NousResearch/Hermes-3-Llama-3.1-70B`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 16384`, `cost: {"input":0.7,"output":0.7,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `Qwen/Qwen3-235B-A22B-Thinking-2507`, chat via `openai-completions`, with `contextWindow: 128000`, `maxTokens: 81920`, `cost: {"input":0.45,"output":3.5,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `Qwen/Qwen3-8B`, chat via `openai-completions`, with `contextWindow: 40960`, `maxTokens: 32768`, `cost: {"input":0.07,"output":0.18,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `Qwen/Qwen3.5-122B-A10B`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 65536`, `cost: {"input":0.4,"output":3.2,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `Qwen/Qwen3.8-Flash-Next-FP8`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":0.15,"output":0.47,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `XiaomiMiMo/MiMo-V2.5`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 131072`, `cost: {"input":0.14,"output":0.28,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `XiaomiMiMo/MiMo-V2.5-Pro`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":1,"output":3,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `deepseek-ai/DeepSeek-R1`, chat via `openai-completions`, with `contextWindow: 64000`, `maxTokens: 32768`, `cost: {"input":0.7,"output":2.5,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `deepseek-ai/DeepSeek-V3-0324`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 131072`, `cost: {"input":1,"output":2.625,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `inclusionAI/Ling-3.0-flash-Fin`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 32768`, `cost: {"input":0.075,"output":0.22,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `inclusionAI/Ling-3.1-flash`, chat via `openai-completions`, with `contextWindow: 1000000`, `maxTokens: 32768`, `cost: {"input":0.3,"output":0.9,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `meta-llama/Llama-3.2-1B-Instruct`, chat via `openai-completions`, with `contextWindow: 60000`, `maxTokens: 32000`, `cost: {"input":0.027,"output":0.201,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `moonshotai/Kimi-K2-Instruct`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 16384`, `cost: {"input":0.57,"output":2.3,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `moonshotai/Kimi-K2-Instruct-0905`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 16384`, `cost: {"input":0.6,"output":2.5,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `moonshotai/Kimi-K2-Thinking`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 262144`, `cost: {"input":0.6,"output":2.5,"cacheRead":0.15,"cacheWrite":0}`.
- Pi removed `nvidia/NVIDIA-Nemotron-3.5-Super-VL-120B-A12B-NVFP4`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 8192`, `cost: {"input":0.2,"output":0.5,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `stepfun-ai/Step-3.5-Flash`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 256000`, `cost: {"input":0.1,"output":0.3,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `stepfun-ai/Step-3.7-Flash`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 256000`, `cost: {"input":0.2,"output":1.15,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `tencent/Hy3`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 128000`, `cost: {"input":0.14,"output":0.58,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `tencent/Hy4-preview`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 65536`, `cost: {"input":0.834,"output":2.501,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `zai-org/GLM-4.5`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 98304`, `cost: {"input":0.6,"output":2.2,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `zai-org/GLM-4.5-Air`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 98304`, `cost: {"input":0.13,"output":0.85,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `zai-org/GLM-4.5V`, chat via `openai-completions`, with `contextWindow: 65536`, `maxTokens: 16384`, `cost: {"input":0.6,"output":1.8,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `zai-org/GLM-4.6V`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 32768`, `cost: {"input":0.3,"output":0.9,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `zai-org/GLM-4.6V-Flash`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 32768`, `cost: {"input":0.3,"output":0.9,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `zai-org/GLM-5.1`, chat via `openai-completions`, with `contextWindow: 202752`, `maxTokens: 131072`, `cost: {"input":1,"output":3.2,"cacheRead":0.2,"cacheWrite":0}`.
- For `CohereLabs/command-a-plus-05-2026-bf16`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.15`.
- For `MiniMaxAI/MiniMax-M2.5`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.06`.
- For `MiniMaxAI/MiniMax-M3`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.05`.
- For `MiniMaxAI/MiniMax-M3.1-Flash`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.011`; `cost.input` changed from `0.075` to `0.11`; `cost.output` changed from `0.3` to `0.44`.
- For `Qwen/Qwen2.5-VL-72B-Instruct`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.4`.
- For `Qwen/Qwen3-235B-A22B-Instruct-2507`, chat via `openai-completions`, `contextWindow` changed from `131072` to `262144`; `cost.input` changed from `0.14` to `0.09`; `cost.output` changed from `0.8` to `0.55`.
- For `Qwen/Qwen3-Coder-480B-A35B-Instruct`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.1`; `name` changed from `"Qwen3-Coder-480B-A35B-Instruct"` to `"Qwen3-Coder 480B-A35B Instruct"`.
- For `Qwen/Qwen3-Coder-Next`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.07`.
- For `Qwen/Qwen3-VL-235B-A22B-Instruct`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.11`.
- For `Qwen/Qwen3.5-35B-A3B`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.05`.
- For `Qwen/Qwen3.5-397B-A17B`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.22`.
- For `Qwen/Qwen3.5-9B`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.0765`.
- For `Qwen/Qwen3.6-35B-A3B`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.035`.
- For `Qwen/Qwen3.8-2.4T-A95B`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.25`.
- For `Qwen/Qwen3.8-27B`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.018`; `maxTokens` changed from `32768` to `131072`.
- For `Qwen/Qwen3.8-Flash-Next`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.03`.
- For `XiaomiMiMo/MiMo-V2.6-Flash-MOPD`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.025`; `cost.input` changed from `0.5` to `0.25`; `cost.output` changed from `1` to `0.5`.
- For `XiaomiMiMo/MiMo-V2.6-Flash-RL`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.004`; `input` changed from `["text"]` to `["text","image"]`; `inputLimits` changed from `absent` to `{"images":{"resize":{"maxWidth":2000,"maxHeight":2000,"maxBytes":4718592,"jpegQuality":80}}}`.
- For `XiaomiMiMo/MiMo-V2.6-Pro-RL`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.00324`; `input` changed from `["text"]` to `["text","image"]`; `inputLimits` changed from `absent` to `{"images":{"resize":{"maxWidth":2000,"maxHeight":2000,"maxBytes":4718592,"jpegQuality":80}}}`.
- For `deepseek-ai/DeepSeek-R1-0528`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.35`.
- For `deepseek-ai/DeepSeek-V3.1`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.13`.
- For `deepseek-ai/DeepSeek-V3.2`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.13`.
- For `deepseek-ai/DeepSeek-V4-Flash`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.018`; `cost.input` changed from `0.07` to `0.09`; `cost.output` changed from `0.14` to `0.18`.
- For `deepseek-ai/DeepSeek-V4-Flash-0731`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.014`.
- For `deepseek-ai/DeepSeek-V4-Flash-Vision-Exp`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.00686`.
- For `deepseek-ai/DeepSeek-V4-Pro`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.2`.
- For `deepseek-ai/DeepSeek-V4-Pro-0813`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.1`.
- For `deepseek-ai/DeepSeek-V4.1-Flash`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.018`; `cost.input` changed from `0.14` to `0.051`; `cost.output` changed from `0.42` to `0.48`.
- For `deepseek-ai/DeepSeek-V4.1-Flash-1017`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.001`; `cost.input` changed from `0.05` to `0.02`; `cost.output` changed from `0.3` to `0.2`.
- For `google/gemma-3-4b-it`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.02`.
- For `google/gemma-4-26B-A4B-it`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.046`.
- For `google/gemma-4-31B-it`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.1`.
- For `ibm-granite/granite-4.2-8b`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.015`.
- For `inclusionAI/Ling-3.0-flash`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.012`.
- For `inclusionAI/Ling-3.0-flash-VL`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.012`.
- For `inclusionAI/LingSante-3.1-air-VL`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.012`.
- For `meta-llama/Llama-3.3-70B-Instruct`, chat via `openai-completions`, `cost.input` changed from `0.22` to `0.1`; `cost.output` changed from `0.5` to `0.32`; `maxTokens` changed from `4096` to `128000`.
- For `meta-llama/Llama-4-Maverick-17B-128E-Instruct`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.17`.
- For `meta-models/Muse-Glimmer-30B`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.03`; `cost.input` changed from `0.3` to `0.25`; `cost.output` changed from `1.2` to `1.1`.
- For `meta-models/Muse-Spark-Open-816B-A42B`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.15`.
- For `mistralai/Mistral-Large-4-1T-A52B`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.07`.
- For `moonshotai/Kimi-K2.6`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.114`.
- For `moonshotai/Kimi-K2.7-Code`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.12`.
- For `moonshotai/Kimi-K3`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.13`.
- For `moonshotai/Kimi-K3.1-Pro`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.124`.
- For `nvidia/NVIDIA-Nemotron-3-Nano-30B-A3B-BF16`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.012`.
- For `nvidia/NVIDIA-Nemotron-3-Ultra-550B-A55B-BF16`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.1`.
- For `nvidia/NVIDIA-Nemotron-3.5-Lightning-30B-A3B-BF16`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.01`; `cost.input` changed from `0.06` to `0.05`.
- For `nvidia/NVIDIA-Nemotron-3.5-Super-VL-120B-A12B-BF16`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.08`.
- For `openai/gpt-oss-120b`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.03`.
- For `openai/gpt-oss-20b`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.009`.
- For `reflection/Beam-1.0-501B-A23B`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.05`.
- For `tencent/Hy4`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.042`; `cost.input` changed from `0.7089` to `0.834`; `cost.output` changed from `2.12585` to `2.501`.
- For `tencent/Hy4-flash`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.003`; `cost.input` changed from `0.07` to `0.05`; `cost.output` changed from `0.281` to `0.2`.
- For `thinkingmachines/Inkling`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.17`.
- For `thinkingmachines/Inkling-2-Mini`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.012`.
- For `thinkingmachines/Inkling-2-Small`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.03`; `maxTokens` changed from `131072` to `262144`.
- For `thinkingmachines/Inkling-Small`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.1`.
- For `zai-org/GLM-4.6`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.08`.
- For `zai-org/GLM-4.7`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.08`.
- For `zai-org/GLM-5.2`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.105`.
- For `zai-org/GLM-5.3`, chat via `openai-completions`, `cost.input` changed from `0.0699` to `0.0698`; `cost.output` changed from `1.4` to `1.32`.
- For `zai-org/GLM-5.3-Flash`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.0075`; `cost.input` changed from `0.0356` to `0.0375`; `cost.output` changed from `0.0815` to `0.125`.

### mistral

`pi-ai/dist/providers/data/mistral.json:1`

- Pi added `zai-glm-5-4`, chat via `mistral-conversations`, with `contextWindow: 1048576`, `maxTokens: 128000`, `cost: {"input":1.4,"output":4.4,"cacheRead":0.14,"cacheWrite":0}`.
- Pi removed `glm-5-2`, chat via `mistral-conversations`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":1.4,"output":4.4,"cacheRead":0.14,"cacheWrite":0}`.
- Pi removed `zai-glm-5-2`, chat via `mistral-conversations`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":1.4,"output":4.4,"cacheRead":0.14,"cacheWrite":0}`.
- For `voxtral-small-2507`, chat via `mistral-conversations`, `cost.output` changed from `0.4` to `0.3`.
- For `voxtral-small-latest`, chat via `mistral-conversations`, `cost.output` changed from `0.4` to `0.3`.

### nvidia

`pi-ai/dist/providers/data/nvidia.json:1`

- Pi added `mistralai/mistral-large-4-1t-a52b`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 262144`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `moonshotai/kimi-k3.1-pro`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 65536`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `nvidia/nemotron-3.5-bolt-e4b`, chat via `openai-completions`, with `contextWindow: 65536`, `maxTokens: 65536`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `google/gemma-3-12b-it`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 16384`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `google/gemma-3-4b-it`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 16384`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `nvidia/cosmos-reason2-8b`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 16384`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.

### openai

`pi-ai/dist/providers/data/openai.json:1`

- For `gpt-daybreak-blue-latest`, chat via `openai-responses`, `cost.cacheRead` changed from `0.4` to `0.5`; `cost.cacheWrite` changed from `5` to `6.25`; `cost.input` changed from `4` to `5`; `cost.output` changed from `20` to `30`; `cost.tiers` changed from `[{"inputTokensAbove":272000,"input":8,"output":30,"cacheRead":0.8,"cacheWrite":10}]` to `[{"inputTokensAbove":272000,"input":10,"output":45,"cacheRead":1,"cacheWrite":12.5}]`.

### opencode-go

`pi-ai/dist/providers/data/opencode-go.json:1`

- Pi added `beam-contributor`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `glm-5.4`, chat via `openai-completions`, with `contextWindow: 1000000`, `maxTokens: 131072`, `cost: {"input":1.4,"output":4.4,"cacheRead":0.26,"cacheWrite":0}`.
- Pi added `hy4-flash`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 65536`, `cost: {"input":0.07,"output":0.281,"cacheRead":0.003,"cacheWrite":0}`.
- Pi added `step-5`, chat via `openai-completions`, with `contextWindow: 1000000`, `maxTokens: 65536`, `cost: {"input":1,"output":2.7,"cacheRead":0.1,"cacheWrite":0}`.
- Pi added `gemini-decision-1`, classifier via `typesafe-system-one`, with `contextWindow: 262144`, `cost: {"input":0.1,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `gpt-6-luna-decision`, classifier via `typesafe-system-one`, with `contextWindow: 922000`, `cost: {"input":0.1,"output":0,"cacheRead":0.01,"cacheWrite":0.125,"tiers":[{"inputTokensAbove":272000,"input":0.2,"output":0,"cacheRead":0.02,"cacheWrite":0.25}]}`.
- Pi added `jev-1.14`, classifier via `typesafe-system-one`, with `contextWindow: 64000`, `cost: {"input":0.042,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `beam-free`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `hungerg-free`, chat via `openai-completions`, with `contextWindow: 1000000`, `maxTokens: 65536`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `hy4-flash-free`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 65536`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `kimi-k2.7-code`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 262144`, `cost: {"input":0.95,"output":4,"cacheRead":0.19,"cacheWrite":0}`.
- Pi removed `step-5-preview`, chat via `openai-completions`, with `contextWindow: 1000000`, `maxTokens: 65536`, `cost: {"input":1,"output":2.7,"cacheRead":0.1,"cacheWrite":0}`.
- For `gemini-4-argon`, chat via `google-generative-ai`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.

### opencode

`pi-ai/dist/providers/data/opencode.json:1`

- Pi added `gemini-decision-1`, classifier via `typesafe-system-one`, with `contextWindow: 262144`, `cost: {"input":0.1,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `gpt-6-luna-decision`, classifier via `typesafe-system-one`, with `contextWindow: 922000`, `cost: {"input":0.1,"output":0,"cacheRead":0.01,"cacheWrite":0.125,"tiers":[{"inputTokensAbove":272000,"input":0.2,"output":0,"cacheRead":0.02,"cacheWrite":0.25}]}`.
- Pi added `jev-1.14`, classifier via `typesafe-system-one`, with `contextWindow: 64000`, `cost: {"input":0.042,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `beam-free`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `kimi-k2.7-code`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 262144`, `cost: {"input":0.95,"output":4,"cacheRead":0.19,"cacheWrite":0}`.
- For `gemini-4-argon`, chat via `google-generative-ai`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `gemini-4-carbon`, chat via `google-generative-ai`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `jev-1.13`, classifier via `typesafe-system-one`, `compat` changed from `absent` to `{"imageInput":"state-image-urls","sendImageOptInHeader":false}`; `contextWindow` changed from `32000` to `64000`; `input` changed from `["text"]` to `["text","image"]`.
- For `jev-1.13-free`, classifier via `typesafe-system-one`, `compat` changed from `absent` to `{"imageInput":"state-image-urls","sendImageOptInHeader":false}`; `contextWindow` changed from `32000` to `64000`; `input` changed from `["text"]` to `["text","image"]`.

### openrouter

`pi-ai/dist/providers/data/openrouter.json:1`

- Pi added `amazon/ergo-1.0`, chat via `openai-completions`, with `contextWindow: 1048568`, `maxTokens: 131072`, `cost: {"input":1,"output":3,"cacheRead":0.03,"cacheWrite":0}`.
- Pi added `deepseek/deepseek-v4.1-flash-1017:tee`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 943718`, `cost: {"input":0.3,"output":1.2,"cacheRead":0.006,"cacheWrite":0}`.
- Pi added `inclusionai/ling-3.2-air`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 32768`, `cost: {"input":0.5,"output":1,"cacheRead":0.05,"cacheWrite":0}`.
- Pi added `recursive/flint-v1.1:free`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 235929`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `scaledown/toolcall:free`, chat via `openai-completions`, with `contextWindow: 1000000`, `maxTokens: 900000`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `stepfun/step-5`, chat via `openai-completions`, with `contextWindow: 1000000`, `maxTokens: 64000`, `cost: {"input":1,"output":2.7,"cacheRead":0.1,"cacheWrite":0}`.
- Pi added `z-ai/glm-5.3-flash:tee`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 943718`, `cost: {"input":0.08,"output":0.5,"cacheRead":0.012,"cacheWrite":0}`.
- Pi added `z-ai/glm-5.4`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 943718`, `cost: {"input":1.4,"output":4.4,"cacheRead":0.26,"cacheWrite":0}`.
- Pi added `~deepseek/deepseek-flash-latest:tee`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 943718`, `cost: {"input":0.3,"output":1.2,"cacheRead":0.006,"cacheWrite":0}`.
- Pi added `~google/gemini-carbon-latest`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 943718`, `cost: {"input":4,"output":20,"cacheRead":0.2,"cacheWrite":0.375}`.
- Pi added `~google/gemini-hydrogen-latest`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 943718`, `cost: {"input":1.5,"output":7.5,"cacheRead":0.075,"cacheWrite":0.083333}`.
- Pi added `~google/gemini-neon-latest`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 65536`, `cost: {"input":3,"output":15,"cacheRead":0.15,"cacheWrite":0.083333}`.
- Pi added `~moonshotai/kimi-pro-latest`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 943718`, `cost: {"input":0.2403,"output":8.1523,"cacheRead":0.2,"cacheWrite":0}`.
- Pi added `~recursive/flint-latest:free`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 235929`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `~z-ai/glm-flash-latest:tee`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 943718`, `cost: {"input":0.08,"output":0.5,"cacheRead":0.012,"cacheWrite":0}`.
- Pi added `google/gemini-2.5-flash-image`, image via `openrouter-chat-images`, with `cost: {"input":0.3,"output":2.5,"cacheRead":0.03,"cacheWrite":0.083333,"imageOutput":30}`.
- Pi added `google/gemini-3-pro-image`, image via `openrouter-chat-images`, with `cost: {"input":2,"output":12,"cacheRead":0.2,"cacheWrite":0.375,"imageOutput":120}`.
- Pi added `google/gemini-3-pro-image-preview`, image via `openrouter-chat-images`, with `cost: {"input":2,"output":12,"cacheRead":0.2,"cacheWrite":0.375,"imageOutput":120}`.
- Pi added `google/gemini-3.1-flash-image`, image via `openrouter-chat-images`, with `cost: {"input":0.5,"output":3,"cacheRead":0,"cacheWrite":0,"imageOutput":60}`.
- Pi added `google/gemini-3.1-flash-image-preview`, image via `openrouter-chat-images`, with `cost: {"input":0.5,"output":3,"cacheRead":0,"cacheWrite":0,"imageOutput":60}`.
- Pi added `google/gemini-3.1-flash-lite-image`, image via `openrouter-chat-images`, with `cost: {"input":0.25,"output":1.5,"cacheRead":0,"cacheWrite":0,"imageOutput":30}`.
- Pi added `google/gemini-nano-banana-2.1`, image via `openrouter-chat-images`, with `cost: {"input":1.5,"output":7.5,"cacheRead":0,"cacheWrite":0,"imageOutput":30}`.
- Pi added `openai/gpt-5-image`, image via `openrouter-chat-images`, with `cost: {"input":10,"output":10,"cacheRead":1.25,"cacheWrite":0,"imageOutput":40}`.
- Pi added `openai/gpt-5.4-image-2`, image via `openrouter-chat-images`, with `cost: {"input":8,"output":15,"cacheRead":2,"cacheWrite":0,"imageOutput":30}`.
- Pi added `openrouter/auto`, image via `openrouter-chat-images`, with `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `openrouter/auto-beta`, image via `openrouter-chat-images`, with `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `openrouter/auto-code`, image via `openrouter-chat-images`, with `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `liquid/d1.3-ultra`, classifier via `typesafe-system-one`, with `contextWindow: 65536`, `cost: {"input":0.042,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `~perplexity/pplx-decider-flash-latest:free`, classifier via `typesafe-system-one`, with `contextWindow: 262144`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `~perplexity/pplx-decider-latest:free`, classifier via `typesafe-system-one`, with `contextWindow: 262144`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `anthropic/claude-sonnet-4.5:batch`, chat via `openai-completions`, with `contextWindow: 1000000`, `maxTokens: 64000`, `cost: {"input":1.5,"output":7.5,"cacheRead":0.15,"cacheWrite":1.875,"tiers":[{"inputTokensAbove":200000,"input":3,"output":11.25,"cacheRead":0.3,"cacheWrite":3.75}]}`.
- Pi removed `google/gemini-2.5-flash`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 65535`, `cost: {"input":0.3,"output":2.5,"cacheRead":0.03,"cacheWrite":0.083333}`.
- Pi removed `google/gemini-2.5-pro`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 65536`, `cost: {"input":1.25,"output":10,"cacheRead":0.125,"cacheWrite":0.375,"tiers":[{"inputTokensAbove":200000,"input":2.5,"output":15,"cacheRead":0.25,"cacheWrite":0.375}]}`.
- Pi removed `inclusionai/ling-3.0-tiny`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 250000`, `cost: {"input":0.015,"output":0.045,"cacheRead":0.003,"cacheWrite":0}`.
- Pi removed `inclusionai/ling-3.2-flash`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 262144`, `cost: {"input":0.3,"output":0.9,"cacheRead":0.06,"cacheWrite":0}`.
- Pi removed `moonshotai/kimi-k2`, chat via `openai-completions`, with `contextWindow: 131072`, `maxTokens: 98304`, `cost: {"input":0.57,"output":2.3,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `moonshotai/kimi-k2-0905`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 98304`, `cost: {"input":0.6,"output":2.5,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `nex-agi/nex-n2.5-pro`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 235929`, `cost: {"input":0.075,"output":0.25,"cacheRead":0.015,"cacheWrite":0}`.
- Pi removed `nex-agi/nex-n2.6`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 235929`, `cost: {"input":0.12,"output":0.4,"cacheRead":0.024,"cacheWrite":0}`.
- Pi removed `openai/gpt-4-turbo:batch`, chat via `openai-completions`, with `contextWindow: 128000`, `maxTokens: 4096`, `cost: {"input":5,"output":15,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `openai/gpt-4.1-nano:batch`, chat via `openai-completions`, with `contextWindow: 1047576`, `maxTokens: 32768`, `cost: {"input":0.05,"output":0.2,"cacheRead":0.0125,"cacheWrite":0}`.
- Pi removed `openai/o3-mini:batch`, chat via `openai-completions`, with `contextWindow: 200000`, `maxTokens: 100000`, `cost: {"input":0.55,"output":2.2,"cacheRead":0.275,"cacheWrite":0}`.
- Pi removed `openai/o4-mini:batch`, chat via `openai-completions`, with `contextWindow: 200000`, `maxTokens: 100000`, `cost: {"input":0.55,"output":2.2,"cacheRead":0.1375,"cacheWrite":0}`.
- Pi removed `qwen/qwen3-235b-a22b-thinking-2507`, chat via `openai-completions`, with `contextWindow: 128000`, `maxTokens: 16384`, `cost: {"input":0.45,"output":3.5,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `recursive/flint-v1.0:free`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 235929`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `stepfun/step-5-preview`, chat via `openai-completions`, with `contextWindow: 1000000`, `maxTokens: 64000`, `cost: {"input":1,"output":2.7,"cacheRead":0.1,"cacheWrite":0}`.
- Pi removed `upstage/solar-mini4`, chat via `openai-completions`, with `contextWindow: 524288`, `maxTokens: 131072`, `cost: {"input":0.05,"output":0.2,"cacheRead":0.005,"cacheWrite":0}`.
- Pi removed `z-ai/glm-5.2:batch`, chat via `openai-completions`, with `contextWindow: 1048576`, `maxTokens: 943718`, `cost: {"input":0.322,"output":0.989,"cacheRead":0.109,"cacheWrite":0}`.
- Pi removed `google/gemini-2.5-flash-image`, image via `openrouter-images`, with `cost: {"input":0.3,"output":2.5,"cacheRead":0.03,"cacheWrite":0.083333,"imageOutput":30}`.
- Pi removed `google/gemini-3-pro-image`, image via `openrouter-images`, with `cost: {"input":2,"output":12,"cacheRead":0.2,"cacheWrite":0.375,"imageOutput":120}`.
- Pi removed `google/gemini-3-pro-image-preview`, image via `openrouter-images`, with `cost: {"input":2,"output":12,"cacheRead":0.2,"cacheWrite":0.375,"imageOutput":120}`.
- Pi removed `google/gemini-3.1-flash-image`, image via `openrouter-images`, with `cost: {"input":0.5,"output":3,"cacheRead":0,"cacheWrite":0,"imageOutput":60}`.
- Pi removed `google/gemini-3.1-flash-image-preview`, image via `openrouter-images`, with `cost: {"input":0.5,"output":3,"cacheRead":0,"cacheWrite":0,"imageOutput":60}`.
- Pi removed `google/gemini-3.1-flash-lite-image`, image via `openrouter-images`, with `cost: {"input":0.25,"output":1.5,"cacheRead":0,"cacheWrite":0,"imageOutput":30}`.
- Pi removed `google/gemini-nano-banana-2.1`, image via `openrouter-images`, with `cost: {"input":1.5,"output":7.5,"cacheRead":0,"cacheWrite":0,"imageOutput":30}`.
- Pi removed `microsoft/mai-image-2.5`, image via `openrouter-images`, with `cost: {"input":5,"output":0,"cacheRead":0,"cacheWrite":0,"imageOutput":47}`.
- Pi removed `microsoft/mai-image-2.5-pro`, image via `openrouter-images`, with `cost: {"input":5,"output":0,"cacheRead":0,"cacheWrite":0,"imageOutput":108}`.
- Pi removed `openai/gpt-5-image`, image via `openrouter-images`, with `cost: {"input":10,"output":10,"cacheRead":1.25,"cacheWrite":0,"imageOutput":40}`.
- Pi removed `openai/gpt-5-image-mini`, image via `openrouter-images`, with `cost: {"input":2.5,"output":2,"cacheRead":0.25,"cacheWrite":0,"imageOutput":8}`.
- Pi removed `openai/gpt-5.4-image-2`, image via `openrouter-images`, with `cost: {"input":8,"output":15,"cacheRead":2,"cacheWrite":0,"imageOutput":30}`.
- Pi removed `openai/gpt-image-1`, image via `openrouter-images`, with `cost: {"input":10,"output":10,"cacheRead":1.25,"cacheWrite":0,"imageOutput":40}`.
- Pi removed `openai/gpt-image-1-mini`, image via `openrouter-images`, with `cost: {"input":2.5,"output":2.5,"cacheRead":0.25,"cacheWrite":0,"imageOutput":8}`.
- Pi removed `openrouter/auto`, image via `openrouter-images`, with `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `openrouter/auto-beta`, image via `openrouter-images`, with `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `openrouter/auto-code`, image via `openrouter-images`, with `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `recraft/recraft-v4.1-flash-v2:free`, image via `openrouter-images`, with `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- For `deepseek/deepseek-r1-0528`, chat via `openai-completions`, `contextWindow` changed from `128000` to `163840`; `cost.cacheRead` changed from `0` to `0.35`; `cost.input` changed from `0.571` to `0.5`; `cost.output` changed from `2.286` to `2.15`; `maxTokens` changed from `32000` to `32768`.
- For `deepseek/deepseek-v4-flash-0731`, chat via `openai-completions`, `cost.output` changed from `0.3` to `0.27`.
- For `deepseek/deepseek-v4-pro`, chat via `openai-completions`, `cost.cacheRead` changed from `0.21` to `0.2`; `cost.input` changed from `0.75557` to `0.888188`; `cost.output` changed from `1.5007` to `1.5082`.
- For `deepseek/deepseek-v4-pro-0813`, chat via `openai-completions`, `cost.cacheRead` changed from `0.0999` to `0.29`; `cost.input` changed from `0.0999` to `0.2863`; `cost.output` changed from `5` to `4.4`.
- For `deepseek/deepseek-v4.1-flash`, chat via `openai-completions`, `cost.cacheRead` changed from `0.001014` to `0.018`; `cost.input` changed from `0.0507` to `0.051`; `cost.output` changed from `0.2028` to `0.48`; `maxTokens` changed from `393216` to `943718`.
- For `deepseek/deepseek-v4.1-flash-1017`, chat via `openai-completions`, `cost.cacheRead` changed from `0.003` to `0.001`; `cost.input` changed from `0.15` to `0.02`; `cost.output` changed from `0.6` to `0.2`; `maxTokens` changed from `393216` to `384000`.
- For `google/gemini-4-argon`, chat via `openai-completions`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.cacheWrite` changed from `0.1875` to `0.375`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `google/gemini-4-argon:batch`, chat via `openai-completions`, `cost.cacheRead` changed from `0.05` to `0.1`; `cost.cacheWrite` changed from `0.1875` to `0.375`; `cost.input` changed from `1` to `2`; `cost.output` changed from `5` to `10`.
- For `google/gemini-4-carbon`, chat via `openai-completions`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.cacheWrite` changed from `0.1875` to `0.375`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `google/gemini-4-carbon:batch`, chat via `openai-completions`, `cost.cacheRead` changed from `0.05` to `0.1`; `cost.cacheWrite` changed from `0.1875` to `0.375`; `cost.input` changed from `1` to `2`; `cost.output` changed from `5` to `10`.
- For `google/gemma-3-27b-it`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.04`; `cost.output` changed from `0.16` to `0.45`; `maxTokens` changed from `16384` to `117964`.
- For `meta/muse-ember`, chat via `openai-completions`, `cost.cacheWrite` changed from `0.125` to `0`; `maxTokens` changed from `943718` to `524288`.
- For `meta/muse-glimmer-30b`, chat via `openai-completions`, `cost.cacheRead` changed from `0.04` to `0.03`; `cost.input` changed from `0.3` to `0.25`; `cost.output` changed from `1.2` to `1.1`; `maxTokens` changed from `16384` to `117964`.
- For `minimax/minimax-m3.1-flash`, chat via `openai-completions`, `cost.cacheRead` changed from `0.0075` to `0.015`; `cost.input` changed from `0.075` to `0.15`; `cost.output` changed from `0.3` to `0.6`.
- For `moonshotai/kimi-k2.7-code`, chat via `openai-completions`, `cost.cacheRead` changed from `0.12` to `0.15`; `cost.input` changed from `0.6` to `0.63`; `cost.output` changed from `3` to `3.5`.
- For `moonshotai/kimi-k3.1-pro`, chat via `openai-completions`, `cost.cacheRead` changed from `0.2` to `0.18`; `cost.input` changed from `0.2403` to `0.253`; `cost.output` changed from `8.4023` to `8.8`.
- For `nvidia/nemotron-3-ultra-550b-a55b`, chat via `openai-completions`, `cost.output` changed from `2.2` to `2.15`; `maxTokens` changed from `16384` to `235929`.
- For `nvidia/nemotron-3.5-lightning`, chat via `openai-completions`, `contextWindow` changed from `262144` to `1048576`; `cost.cacheRead` changed from `0.04` to `0.01`; `cost.input` changed from `0.07` to `0.05`; `cost.output` changed from `0.2` to `0.16`; `maxTokens` changed from `235929` to `943718`.
- For `openai/gpt-5.6-sol`, chat via `openai-completions`, `cost.cacheRead` changed from `0.4` to `0.5`; `cost.cacheWrite` changed from `5` to `6.25`; `cost.input` changed from `4` to `5`; `cost.output` changed from `20` to `30`; `cost.tiers` changed from `[{"inputTokensAbove":272000,"input":8,"output":30,"cacheRead":0.8,"cacheWrite":10}]` to `[{"inputTokensAbove":272000,"input":10,"output":45,"cacheRead":1,"cacheWrite":12.5}]`.
- For `openai/gpt-5.6-sol-pro`, chat via `openai-completions`, `cost.cacheRead` changed from `0.4` to `0.5`; `cost.cacheWrite` changed from `5` to `6.25`; `cost.input` changed from `4` to `5`; `cost.output` changed from `20` to `30`; `cost.tiers` changed from `[{"inputTokensAbove":272000,"input":8,"output":30,"cacheRead":0.8,"cacheWrite":10}]` to `[{"inputTokensAbove":272000,"input":10,"output":45,"cacheRead":1,"cacheWrite":12.5}]`.
- For `openai/gpt-5.6-sol-pro:batch`, chat via `openai-completions`, `cost.cacheRead` changed from `0.2` to `0.25`; `cost.cacheWrite` changed from `2.5` to `3.125`; `cost.input` changed from `2` to `2.5`; `cost.output` changed from `10` to `15`; `cost.tiers` changed from `[{"inputTokensAbove":272000,"input":4,"output":15,"cacheRead":0.4,"cacheWrite":5}]` to `[{"inputTokensAbove":272000,"input":5,"output":22.5,"cacheRead":0.5,"cacheWrite":6.25}]`.
- For `openai/gpt-5.6-sol:batch`, chat via `openai-completions`, `cost.cacheRead` changed from `0.2` to `0.25`; `cost.cacheWrite` changed from `2.5` to `3.125`; `cost.input` changed from `2` to `2.5`; `cost.output` changed from `10` to `15`; `cost.tiers` changed from `[{"inputTokensAbove":272000,"input":4,"output":15,"cacheRead":0.4,"cacheWrite":5}]` to `[{"inputTokensAbove":272000,"input":5,"output":22.5,"cacheRead":0.5,"cacheWrite":6.25}]`.
- For `openai/gpt-oss-120b`, chat via `openai-completions`, `cost.cacheRead` changed from `0.05` to `0.03`; `cost.input` changed from `0.05` to `0.03`; `cost.output` changed from `0.25` to `0.187`.
- For `openai/gpt-oss-20b`, chat via `openai-completions`, `cost.cacheRead` changed from `0.03` to `0.09`; `cost.input` changed from `0.03` to `0.17`; `cost.output` changed from `0.13` to `0.36`; `maxTokens` changed from `117964` to `65536`.
- For `openai/gpt-oss-safeguard-20b`, chat via `openai-completions`, `cost.cacheRead` changed from `0.0375` to `0.09`; `cost.input` changed from `0.075` to `0.17`; `cost.output` changed from `0.3` to `0.36`.
- For `qwen/qwen3.5-9b`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.0765`; `cost.input` changed from `0.1` to `0.085`; `cost.output` changed from `0.25` to `0.125`; `maxTokens` changed from `235929` to `40960`.
- For `qwen/qwen3.6-27b`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.025`; `cost.input` changed from `0.32` to `0.25`; `cost.output` changed from `3.2` to `2`; `maxTokens` changed from `81920` to `65536`.
- For `qwen/qwen3.6-35b-a3b`, chat via `openai-completions`, `cost.cacheRead` changed from `0.035` to `0.096`; `cost.input` changed from `0.1` to `0.107`; `cost.output` changed from `0.89` to `0.804`; `maxTokens` changed from `235929` to `65536`.
- For `qwen/qwen3.8-2.4t-a95b`, chat via `openai-completions`, `contextWindow` changed from `262144` to `1000000`; `maxTokens` changed from `65536` to `900000`.
- For `tencent/hy3`, chat via `openai-completions`, `cost.cacheRead` changed from `0.020625` to `0.033`; `cost.input` changed from `0.0825` to `0.132`; `cost.output` changed from `0.33` to `0.528`.
- For `tencent/hy4-flash`, chat via `openai-completions`, `cost.cacheRead` changed from `0.0015` to `0.003`; `cost.input` changed from `0.035` to `0.07`; `cost.output` changed from `0.1405` to `0.281`.
- For `tencent/hy4-preview`, chat via `openai-completions`, `cost.cacheRead` changed from `0.0378` to `0.042`; `cost.input` changed from `0.7506` to `0.834`; `cost.output` changed from `2.2509` to `2.501`.
- For `thinkingmachines/inkling-2-small`, chat via `openai-completions`, `cost.input` changed from `0.3` to `0.15`; `cost.output` changed from `1` to `0.5`.
- For `upstage/solar-mini-4-5`, chat via `openai-completions`, `name` changed from `"Upstage: Solar Mini 4.5 (Preview)"` to `"Upstage: Solar Mini 4.5"`.
- For `xiaomi/mimo-v2.6-flash-mopd`, chat via `openai-completions`, `cost.cacheRead` changed from `0.05` to `0.025`; `cost.input` changed from `0.5` to `0.25`; `cost.output` changed from `1` to `0.5`.
- For `z-ai/glm-4.7`, chat via `openai-completions`, `contextWindow` changed from `204800` to `202752`; `cost.cacheRead` changed from `0.11` to `0.08`; `cost.input` changed from `0.6` to `0.4`; `cost.output` changed from `2.2` to `1.75`.
- For `z-ai/glm-5.2`, chat via `openai-completions`, `cost.cacheRead` changed from `0.14` to `0.006`; `cost.input` changed from `0.62` to `0.007`; `cost.output` changed from `2.42` to `5.8`.
- For `z-ai/glm-5.3`, chat via `openai-completions`, `cost.input` changed from `0.0699` to `0.0697`.
- For `z-ai/glm-5.3-flash`, chat via `openai-completions`, `contextWindow` changed from `1048575` to `1048576`; `maxTokens` changed from `943717` to `943718`.
- For `~deepseek/deepseek-flash-latest`, chat via `openai-completions`, `cost.cacheRead` changed from `0.01` to `0.001`; `cost.input` changed from `0.036` to `0.02`; `cost.output` changed from `0.5` to `0.2`; `maxTokens` changed from `943718` to `384000`.
- For `~deepseek/deepseek-pro-latest`, chat via `openai-completions`, `cost.cacheRead` changed from `0.0999` to `0.29`; `cost.input` changed from `0.0999` to `0.2863`; `cost.output` changed from `5` to `4.4`.
- For `~deepseek/deepseek-v4-flash-latest`, chat via `openai-completions`, `cost.cacheRead` changed from `0.001442` to `0.035`; `cost.input` changed from `0.04532` to `0.0456`; `cost.output` changed from `0.13596` to `0.27`; `maxTokens` changed from `131072` to `943718`.
- For `~google/gemini-pro-latest`, chat via `openai-completions`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.cacheWrite` changed from `0.1875` to `0.375`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `~moonshotai/kimi-latest`, chat via `openai-completions`, `cost.cacheRead` changed from `0.18` to `0.14`; `cost.input` changed from `0.1824` to `0.1453`; `cost.output` changed from `11.0055` to `12.2894`.
- For `~z-ai/glm-latest`, chat via `openai-completions`, `cost.cacheRead` changed from `0.0689` to `0.13`; `cost.input` changed from `0.0699` to `0.7`; `cost.output` changed from `1.4` to `2.2`; `input` changed from `["text"]` to `["text","image"]`; `inputLimits` changed from `absent` to `{"images":{"resize":{"maxWidth":2000,"maxHeight":2000,"maxBytes":4718592,"jpegQuality":80}}}`.
- For `baseten/bison-1`, classifier via `typesafe-system-one`, `contextWindow` changed from `32768` to `135168`.
- For `heygen/heygen-decision-1`, classifier via `typesafe-system-one`, `cost.input` changed from `0.07` to `0.14`.
- For `heygen/heygen-decision-1-turbo`, classifier via `typesafe-system-one`, `cost.input` changed from `0.042` to `0.09`.

### qwen-token-plan-cn

`pi-ai/dist/providers/data/qwen-token-plan-cn.json:1`

- For `deepseek-v4-flash-0731`, chat via `openai-completions`, `thinkingLevelMap.low` changed from `null` to `"low"`.
- For `deepseek-v4-pro-0813`, chat via `openai-completions`, `thinkingLevelMap.low` changed from `null` to `"low"`.

### qwen-token-plan-individual-cn

`pi-ai/dist/providers/data/qwen-token-plan-individual-cn.json:1`

- For `deepseek-v4-flash-0731`, chat via `openai-completions`, `thinkingLevelMap.low` changed from `null` to `"low"`.
- For `deepseek-v4-pro-0813`, chat via `openai-completions`, `thinkingLevelMap.low` changed from `null` to `"low"`.

### qwen-token-plan-individual

`pi-ai/dist/providers/data/qwen-token-plan-individual.json:1`

- For `deepseek-v4-flash-0731`, chat via `openai-completions`, `thinkingLevelMap.low` changed from `null` to `"low"`.
- For `deepseek-v4-pro-0813`, chat via `openai-completions`, `thinkingLevelMap.low` changed from `null` to `"low"`.

### qwen-token-plan

`pi-ai/dist/providers/data/qwen-token-plan.json:1`

- For `deepseek-v4-flash-0731`, chat via `openai-completions`, `thinkingLevelMap.low` changed from `null` to `"low"`.
- For `deepseek-v4-pro-0813`, chat via `openai-completions`, `thinkingLevelMap.low` changed from `null` to `"low"`.

### radius

`pi-ai/dist/providers/data/radius.json:1`

- Pi added `clef`, classifier via `pi-decision`, with `contextWindow: 65537`, `cost: {"input":0.24,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `clef-flash`, classifier via `pi-decision`, with `contextWindow: 24576`, `cost: {"input":0.038,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `gemini-decision-1`, classifier via `pi-decision`, with `contextWindow: 262144`, `cost: {"input":0.1,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `gpt-6-luna-decisions`, classifier via `pi-decision`, with `contextWindow: 1050000`, `cost: {"input":0.1,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `jev`, classifier via `pi-decision`, with `contextWindow: 262144`, `cost: {"input":0.042,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `microsoft-decision-1.1`, classifier via `pi-decision`, with `contextWindow: 32768`, `cost: {"input":0.042,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `pplx-decider-flash`, classifier via `pi-decision`, with `contextWindow: 262144`, `cost: {"input":0.01,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `flux-3-image`, image via `pi-image`, with `cost: {"input":0,"output":0,"imageOutput":9.82,"cacheRead":0,"cacheWrite":0,"perImage":{"default":0.048,"bySize":{"768":0.041,"1k":0.048,"1.5k":0.07,"2k":0.1,"4k":0.607}}}`.
- Pi added `flux-3-image-klein`, image via `pi-image`, with `cost: {"input":0,"output":0,"imageOutput":1.92,"cacheRead":0,"cacheWrite":0,"perImage":{"default":0.009,"bySize":{"768":0.008,"1k":0.009,"1.5k":0.011,"2k":0.014,"4k":0.036}}}`.
- Pi added `gemini-3-pro-image`, image via `pi-image`, with `cost: {"input":2,"output":12,"imageOutput":120,"cacheRead":0.2,"cacheWrite":0.375}`.
- Pi added `gemini-3.1-flash-image`, image via `pi-image`, with `cost: {"input":0.5,"output":3,"imageOutput":60,"cacheRead":0,"cacheWrite":0}`.
- Pi added `gemini-3.1-flash-lite-image`, image via `pi-image`, with `cost: {"input":0.25,"output":1.5,"imageOutput":30,"cacheRead":0,"cacheWrite":0}`.
- Pi added `gemini-nano-banana-2.1`, image via `pi-image`, with `cost: {"input":1.5,"output":7.5,"imageOutput":30,"cacheRead":0,"cacheWrite":0}`.
- Pi added `gpt-5.4-image-2`, image via `pi-image`, with `cost: {"input":8,"output":15,"imageOutput":30,"cacheRead":2,"cacheWrite":0}`.
- Pi added `gemini-4-neon-fast`, chat via `pi-messages`, with `contextWindow: 1048576`, `maxTokens: 65536`, `cost: {"input":5.4,"output":27,"cacheRead":0.27,"cacheWrite":0}`.
- Pi added `glm-5.4`, chat via `pi-messages`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":1.4,"output":4.4,"cacheRead":0.26,"cacheWrite":0}`.
- Pi removed `claude-sonnet-4-5`, chat via `pi-messages`, with `contextWindow: 200000`, `maxTokens: 64000`, `cost: {"input":3,"output":15,"cacheRead":0.3,"cacheWrite":3.75}`.
- For `gemini-4-argon`, chat via `pi-messages`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `glm-5.3-flash`, chat via `pi-messages`, `contextWindow` changed from `1048575` to `1048576`.
- For `gpt-5.6-sol`, chat via `pi-messages`, `cost.cacheRead` changed from `0.4` to `0.5`; `cost.cacheWrite` changed from `5` to `6.25`; `cost.input` changed from `4` to `5`; `cost.output` changed from `20` to `30`; `cost.tiers` changed from `[{"inputTokensAbove":272000,"input":8,"output":30,"cacheRead":0.8,"cacheWrite":10}]` to `[{"inputTokensAbove":272000,"input":10,"output":45,"cacheRead":1,"cacheWrite":12.5}]`.
- For `precise`, chat via `pi-messages`, `cost.cacheRead` changed from `0.4` to `0.5`; `cost.cacheWrite` changed from `5` to `6.25`; `cost.input` changed from `4` to `5`; `cost.output` changed from `20` to `30`; `cost.tiers` changed from `[{"inputTokensAbove":272000,"input":8,"output":30,"cacheRead":0.8,"cacheWrite":10}]` to `[{"inputTokensAbove":272000,"input":10,"output":45,"cacheRead":1,"cacheWrite":12.5}]`.
- For `recursive/flint`, chat via `pi-messages`, `maxTokens` changed from `65536` to `235929`; `providers` changed from `[{"id":"recursive","name":"Recursive","credential":"radius","source":"radius"}]` to `[{"id":"openrouter","name":"OpenRouter","credential":"radius","source":"radius"}]`; `thinkingLevelMap.high` changed from `null` to `"high"`; `thinkingLevelMap.medium` changed from `null` to `"medium"`.

### together

`pi-ai/dist/providers/data/together.json:1`

- Pi removed `Prism-ML/Ternary-Bonsai-27B`, chat via `openai-completions`, with `contextWindow: 262144`, `maxTokens: 65536`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- For `thinkingmachines/Inkling-2-Small`, chat via `openai-completions`, `maxTokens` changed from `131072` to `262144`.

### vercel-ai-gateway

`pi-ai/dist/providers/data/vercel-ai-gateway.json:1`

- Pi added `amazon/ergo-1.0`, chat via `anthropic-messages`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":1,"output":3,"cacheRead":0.03,"cacheWrite":1.25}`.
- Pi added `recursive/flint-v1.1`, chat via `anthropic-messages`, with `contextWindow: 262144`, `maxTokens: 262144`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `reflection/beam-contributor`, chat via `anthropic-messages`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `scaledown/toolcall`, chat via `anthropic-messages`, with `contextWindow: 1000000`, `maxTokens: 4096`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `stepfun/step-5`, chat via `anthropic-messages`, with `contextWindow: 1000000`, `maxTokens: 64000`, `cost: {"input":1,"output":2.7,"cacheRead":0.1,"cacheWrite":0}`.
- Pi added `subquadratic/subq-savant-1.4`, chat via `anthropic-messages`, with `contextWindow: 4194304`, `maxTokens: 4194304`, `cost: {"input":0.1,"output":0.5,"cacheRead":0.01,"cacheWrite":0}`.
- Pi added `zai/glm-5.4`, chat via `anthropic-messages`, with `contextWindow: 1048576`, `maxTokens: 262144`, `cost: {"input":1.4,"output":4.4,"cacheRead":0.14,"cacheWrite":0}`.
- Pi added `liquid/d1.3-ultra`, classifier via `typesafe-system-one`, with `contextWindow: 65536`, `cost: {"input":0.042,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi added `subquadratic/subq-snap-1.2`, classifier via `typesafe-system-one`, with `contextWindow: 393216`, `cost: {"input":0.04,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `google/gemini-2.5-flash-batch`, chat via `anthropic-messages`, with `contextWindow: 1000000`, `maxTokens: 64000`, `cost: {"input":0.15,"output":1.25,"cacheRead":0.03,"cacheWrite":0}`.
- Pi removed `google/gemini-2.5-pro-batch`, chat via `anthropic-messages`, with `contextWindow: 1048576`, `maxTokens: 65535`, `cost: {"input":0.625,"output":5,"cacheRead":0.125,"cacheWrite":0,"tiers":[{"inputTokensAbove":200000,"input":1.25,"output":7.5,"cacheRead":0.25,"cacheWrite":0}]}`.
- Pi removed `recursive/flint-v1.0`, chat via `anthropic-messages`, with `contextWindow: 262144`, `maxTokens: 262144`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `reflection/beam-free`, chat via `anthropic-messages`, with `contextWindow: 1048576`, `maxTokens: 131072`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `nace-ai/drex-max-finance`, classifier via `typesafe-system-one`, with `contextWindow: 262144`, `cost: {"input":0.03,"output":0,"cacheRead":0,"cacheWrite":0}`.
- Pi removed `nace-ai/drex-max-v1.1`, classifier via `typesafe-system-one`, with `contextWindow: 262144`, `cost: {"input":0.03,"output":0,"cacheRead":0,"cacheWrite":0}`.
- For `deepseek/deepseek-v4.1-flash`, chat via `anthropic-messages`, `cost.cacheRead` changed from `0.006` to `0.007`; `maxTokens` changed from `1048576` to `32768`.
- For `deepseek/deepseek-v4.1-flash-1017-ultrafast`, chat via `anthropic-messages`, `cost.cacheRead` changed from `0.048` to `0.024`; `cost.input` changed from `2.4` to `1.2`; `cost.output` changed from `9.6` to `4.8`.
- For `google/gemini-4-argon`, chat via `anthropic-messages`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `google/gemini-4-carbon`, chat via `anthropic-messages`, `cost.cacheRead` changed from `0.1` to `0.2`; `cost.input` changed from `2` to `4`; `cost.output` changed from `10` to `20`.
- For `humansand/ampersand-v0.1`, chat via `anthropic-messages`, `cost.cacheRead` changed from `0` to `0.2`; `cost.input` changed from `0` to `1`; `cost.output` changed from `0` to `5.2`.
- For `reflection/beam`, chat via `anthropic-messages`, `cost.cacheRead` changed from `0` to `0.015`; `cost.input` changed from `0` to `0.125`; `cost.output` changed from `0` to `0.4`.
- For `sakana/namazu`, chat via `anthropic-messages`, `cost.cacheRead` changed from `0.15` to `0.3`; `cost.input` changed from `0.95` to `1.9`; `cost.output` changed from `4` to `6`.
- For `tencent/hy4-flash`, chat via `anthropic-messages`, `cost.cacheRead` changed from `0.0015` to `0.003`; `cost.input` changed from `0.035` to `0.07`; `cost.output` changed from `0.1405` to `0.281`.
- For `nace-ai/drex-max-v1.2`, classifier via `typesafe-system-one`, `cost.input` changed from `0.03` to `0.04`.

### zai-coding-cn

`pi-ai/dist/providers/data/zai-coding-cn.json:1`

- Pi removed `glm-4.6v`, chat via `openai-completions`, with `contextWindow: 128000`, `maxTokens: 32768`, `cost: {"input":0.3,"output":0.9,"cacheRead":0.05,"cacheWrite":0}`.
- Pi removed `glm-5.3-highspeed`, chat via `openai-completions`, with `contextWindow: 1000000`, `maxTokens: 131072`, `cost: {"input":0,"output":0,"cacheRead":0,"cacheWrite":0}`.
- For `glm-5.4`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.26`; `cost.input` changed from `0` to `1.4`; `cost.output` changed from `0` to `4.4`.

### zai

`pi-ai/dist/providers/data/zai.json:1`

- For `glm-4.7`, chat via `openai-completions`, `contextWindow` changed from `204800` to `202752`.
- For `glm-5-turbo`, chat via `openai-completions`, `contextWindow` changed from `200000` to `202752`.
- For `glm-5.4`, chat via `openai-completions`, `cost.cacheRead` changed from `0` to `0.26`; `cost.input` changed from `0` to `1.4`; `cost.output` changed from `0` to `4.4`.

## Pi recorder inventory

`/usr/bin/grep -rl --exclude-dir=node_modules --include='*.mjs' --include='*.ts' '@earendil-works/pi-' crates migration` found 51 paths. All are listed below, including path helpers, version readers and tests that are not recorders. Extra rows name recorders that build scoped paths in pieces or import a local helper. Paths in the first column are the evidence for the module names. Module paths in the second column omit their `dist/` or `dist/core/` prefix where the package is clear. "No direct diff" does not mean the file's transitive imports stay unchanged. Fixed version assertions and fixed install paths need to select 1.8.0 before recording. The worktree resolves `packages/agent-core/node_modules/@earendil-works/pi-tui` to 1.8.0 but still has a separate `node_modules/.pnpm/@earendil-works+pi-tui@1.7.0` directory. A pinned script can successfully read the old package.

| Worktree file | Pi modules | Does 1.8.0 touch them? |
| --- | --- | --- |
| `crates/felan-agent/tests/generate-lifecycle.mjs:2-8` | Agent core `agent.js`, `agent-loop.js`, `stream-fn.js`; AI `utils/event-stream.js`. | No direct diff. |
| `crates/felan-agent/tests/generate-tools.mjs:2` | Agent core `agent-loop.js`. | No direct diff. |
| `crates/felan-agent/tests/generate.mjs:2-3` | Agent core `agent.js`; AI `utils/event-stream.js`. | No direct diff. |
| `crates/felan-auth/tests/device.mjs:4-16` | AI `auth/oauth/github-copilot.js`, `kimi-coding.js`, `meta.js`. | No direct diff. Update its 1.7.0 package lookup. |
| `crates/felan-auth/tests/keys.mjs:1-3` | AI `auth/helpers.js`, `auth/resolve.js`; coding agent `auth-storage.js`. | No direct diff. |
| `crates/felan-auth/tests/lock.mjs:8` | Coding agent `auth-storage.js`. | No direct diff. |
| `crates/felan-auth/tests/openai.mjs:1-8` | AI `auth/oauth/anthropic.js`, `openai-codex.js`, `openai-chatgpt.js`. | Yes, comments only in ChatGPT; Codex and Anthropic reach the shared callback change. Existing input flows do not assert spare socket shutdown. |
| `crates/felan-auth/tests/other.mjs:4-19` | AI `auth/oauth/openrouter.js`, `radius.js`, `xai.js`. | No direct diff. OpenRouter and Radius reach the shared callback change. Update the 1.7.0 lookup. |
| `crates/felan-catalog/tests/host.mjs:8,90,138` | Coding agent `model-resolver.js`, `models-store.js`. | Yes, resolver. Recheck initial-model and Felan default cases and generated built-ins. |
| `crates/felan-compaction/tests/generate.mjs:65-82` | Coding agent `agent-session.js`, `session-manager.js`, `settings-manager.js`, `compaction/index.js`, `extensions/loader.js`, `event-bus.js`; AI `api/openai-completions.js`; agent core `index.js`. | Yes, session, loader and Completions; compaction entry point reaches branch summarization. Add retry, overflow and branch cancellation cases. |
| `crates/felan-daemon/tests/export-template.mjs:7-13` | Coding agent `core/export-html/index.js`. | Yes. Recheck the exported HTML with fixture data and no service calls. |
| `crates/felan-daemon/tests/record-oauth-pages.mjs:4-6` | AI `utils/oauth-page.js`, `auth/oauth/callback-server.js`. | Yes, callback server; existing pages are not a lifetime case. |
| `crates/felan-ext-discretestack/tests/record-overlays.mjs:21` | Coding agent `model-registry.js`. | No direct diff. Its built-in definitions and provider models can change. |
| `crates/felan-ext-memory/tests/processing-oracle.mjs:7,24` | AI `api/openai-completions.js`. | Yes. Refresh or compare this oracle with the new adapter; its scripted text extraction is not an OpenRouter reasoning fixture. |
| `crates/felan-extension/tests/channels.mjs:3-4` | Coding agent `extensions/loader.js`, `extensions/runner.js`, `event-bus.js`. | Yes, loader and runner. Existing channel recording does not call `appendUsage`. |
| `crates/felan-extension/tests/generate.mjs:4,24-30,385` | Coding agent `extensions/loader.js`, `extensions/runner.js`, `event-bus.js`; reads `extensions/types.d.ts`. | Yes, loader, runner and types. Check type extraction and add an active extension `appendUsage` case if the contract is exposed. |
| `crates/felan-models-anthropic/tests/generate.mjs:7-31` | AI `api/anthropic-messages.js`, `utils/transcript.js`, `utils/event-stream.js`, `utils/version.js`. | Yes, version assertion and default identity; no direct adapter diff. |
| `crates/felan-models-anthropic/tests/record-federation.mjs:44-49` | AI `api/anthropic-messages.js`, `utils/event-stream.js`, `utils/version.js`, `providers/anthropic.js`. | Yes, version; catalog data behind the Anthropic provider also changed. |
| `crates/felan-models-bedrock/tests/generate.mjs:10,36-43,57-58` | AI `api/bedrock-converse-stream.js`, `utils/transcript.js`, `utils/event-stream.js`, `utils/version.js`. | Yes, version. Bedrock throttle retry classification belongs to the engine and compaction check too. |
| `crates/felan-models-classifiers/tests/record.mjs:6-31,311` | AI `api/typesafe-system-one.js`, `api/llama-cpp-classify.js`, `api/openai-decisions.js`, `api/openrouter-images.js`, `providers/cloudflare-workers-ai.js`, `providers/github-copilot.js`, `providers/all.js`, `models.js`. | Yes, image route directly. `providers/all.js` reaches new definitions and data. Add the chat-image API import and cases for both image routes and the new classifier providers. |
| `crates/felan-models-google/tests/generate.mjs:13-25` | AI `api/google-generative-ai.js`, `api/google-vertex.js`, `utils/transcript.js`, `utils/event-stream.js`, `utils/version.js`. | Yes, version; both APIs reach `google-shared.js`. Add URL-safe signature replay for both. |
| `crates/felan-models-llama/cases/record.mjs:11-13,110-112` | Coding agent `extensions/llama/client.js`, `huggingface.js`, `provider.js`. | Yes, provider. Retarget the hard-coded lookup. Check `client.d.ts` separately. |
| `crates/felan-models-mistral/tests/record.mjs:6,14-19` | AI `api/mistral-conversations.js`, `utils/transcript.js`, `utils/event-stream.js`, `utils/version.js`, `auth/resolve.js`, `providers/mistral.js`. | Yes, version and Mistral catalog data through the provider. |
| `crates/felan-models-pi-messages/tests/record.mjs:6-17` | AI `providers/radius.js`, `utils/transcript.js`, `utils/event-stream.js`, `auth/resolve.js`, `utils/version.js`; the Radius provider supplies `pi-messages`. | Yes, version and Radius catalog data. |
| `crates/felan-models-responses/tests/generate-websocket.mjs:8-28` | AI `package.json` for dependency resolution, `api/openai-codex-responses.js`, `utils/event-stream.js`, `utils/transcript.js`. | Yes, Codex continuation and default identity. Add the changed-limit case. |
| `crates/felan-models-responses/tests/generate.mjs:7-27` | AI `api/openai-responses.js`, `api/openai-codex-responses.js`, `api/azure-openai-responses.js`, `utils/transcript.js`, `utils/event-stream.js`. | Yes, Codex adapter directly; identity can change across requests. Run the separate WebSocket recorder for continuation. |
| `crates/felan-models/tests/generate-registry.mjs:16-23,109-111` | Coding agent `model-runtime.js`, `model-registry.js`, `model-config.js`, `model-resolver.js`; agent core `stream-fn.js`. | Yes, resolver default directly and static data through the runtime. |
| `crates/felan-models/tests/generate.mjs:1-14,403-450` | AI `api/openai-completions.js`, `utils/transcript.js`, `utils/event-stream.js`, `api/json-request.js`. | Yes, Completions stream and its helper behavior. Existing cases reach native finish reasons and same-entry reasoning merge. |
| `crates/felan-runtime/tests/reference.mjs:231` | Coding agent `utils/shell.js`. | Yes. Add a Windows shell transport case. The existing oracle only returns shell and args. |
| `crates/felan-session/tests/generate.mjs:16,237` | Coding agent `session-manager.js`; AI `utils/uuid.js?fixture`. | Yes, session manager; no UUID diff. The new cases should compare opened file location, effective cwd, and the next write or fork. |
| `crates/felan-tools/tests/generate.mjs:124,442` | Coding agent `utils/photon.js`, `core/tools/file-mutation-queue.js`. | No direct diff. The recorder also calls Felan tool implementations; exercise the new Pi bash behavior only on a path that uses that Pi tool. |
| `crates/felan-tui-agents/cases/record.mjs:12-24` | Coding agent interactive `theme/theme.js`; TUI `index.js`, `tui-alt-screen.js`. | Yes, TUI entry point and keybindings. Theme and alt-screen modules have no direct diff. Recheck agent navigator inputs. |
| `crates/felan-tui-core/cases/reference.mjs:3-9` | TUI loader and version gate, not a standalone recorder. | Update the 1.7.0 lookup. Consumer rows below identify the imports that changed. |
| `crates/felan-tui-dialogs/cases/record.mjs:10-22` | TUI `index.js` for `TuiMainScreen`, `Text`, capability and keybinding setup. | Yes, entry point and keybindings; no direct screen or `Text` diff. Recheck existing dialog inputs. |
| `crates/felan-tui-editor/cases/record.mjs:6-12` | TUI `components/editor.js`, `input.js`, `settings-list.js`, `autocomplete.js`, `keybindings.js`. | Yes, all but settings list. Update the pinned path and extend the inputs per the TUI table. |
| `crates/felan-tui-forms/cases/record.mjs:11-24` | Coding agent interactive `theme/theme.js`; TUI `index.js` for screen, capabilities and keybindings. | Yes, TUI entry point and keybindings. Theme has no direct diff. Recheck form inputs. |
| `crates/felan-tui-input/cases/record.mjs:9-10` | TUI `keys.js`, `stdin-buffer.js`, `keybindings.js`, `kill-ring.js`, `undo-stack.js`. | Yes, keys and keybindings. Update the path and add the changed inputs. |
| `crates/felan-tui-markdown/cases/latex-data.mjs:4` | TUI `dist/` path helper, not a direct Pi import. | Retarget the 1.7.0 path; the consumer below imports Markdown and terminal image. |
| `crates/felan-tui-mermaid/cases/record.mjs:11-17` | Coding agent interactive `theme/theme.js`, `components/mermaid.js`; TUI public entry point for `Marked`, `setCapabilities`. | Yes, TUI entry point; no direct theme or Mermaid change. Compare the Markdown transformer cases through the new Markdown renderer. |
| `crates/felan-tui-panels/cases/record.mjs:28-31` | TUI `index.js` for capability and keybinding setup. Coding-agent path resolves `chalk`, not a coding-agent module import. | Yes, TUI entry point and keybindings. Recheck panel keybinding cases. |
| `crates/felan-tui-screen/cases/record.mjs:7-12` | TUI `tui-main-screen.js`, `tui.js`, `terminal-image.js`, `program-status.js`, `program-resume.js`. | Yes, terminal image; screen files did not change directly. Update the pinned path. |
| `crates/felan-tui-view/cases/hyperlinks-support.mjs:8-23` | Coding agent interactive `theme/theme.js`; TUI `index.js` for capabilities and keybindings. | Yes, TUI entry point and keybindings. Verify Markdown link behavior in its consumers. |
| `crates/felan-tui-view/cases/record-activity.mjs:6-12` | TUI `index.js` for `setCapabilities`. | Yes, entry point; capability setter did not change directly. No new tool activity input implied by the direct imports. |
| `crates/felan-tui-view/cases/record-theme.mjs:6-18` | Coding agent `components/keybinding-hints.js`, `theme/theme-tokens.js`; TUI `index.js` for `setCapabilities`, `Markdown`. | Yes, TUI entry point, Markdown and keys used by hints. Coding-agent theme and hint files have no direct diff. |
| `crates/felan-tui-view/cases/record-transcript.mjs:8-24` | Coding agent interactive `theme/theme.js`; TUI `index.js` for capabilities, keybindings and `Text`. | Yes, TUI entry point and keybindings. Recheck rendered transcript Markdown where Felan components use it. |
| `crates/felan-tui-widgets/cases/record.mjs:4-22` | TUI `components/{text,truncated-text,spacer,box,select-list,v-stack,h-stack,scroll-view,mouse-region,loader,cancellable-loader,image,alt-screen-flash}.js`, `terminal-image.js`, `tui.js`, `layout.js`. | Yes, `terminal-image.js` and key handling in widget dependencies. Update the pinned path. |
| `crates/felan-tui/cases/record-capabilities.mjs:6-7` | TUI `terminal-image.js`. | Yes, capability detection. Add the changed terminal environment. |
| `crates/felan-tui/cases/record-mounts.mjs:13` | TUI `index.js` for capabilities, cell dimensions and keybindings. | Yes, entry point and keybindings. Recheck mount inputs that use affected keys. |
| `migration/tools/session-compare/compare.test.mjs:281-282` | Coding agent `session-manager.js`, `compaction/compaction.js`. | Yes, session manager. This is a comparator test, not a recording. |
| `migration/tools/session-compare/derived-fixture-values.mjs:1-2` | Coding agent `compaction/compaction.js`, `session-manager.js`. | Yes, session manager. Recompute derived fixtures if the projection result changes. |
| `migration/tools/session-compare/provider.mjs:100-104` | AI `package.json` version, not an executable import. | Yes. The comparison's expected version advances as soon as the installed reference does. |

These recorders or path helpers do not match the literal grep, but still use Pi:

| Worktree file | Pi modules | Does 1.8.0 touch them? |
| --- | --- | --- |
| `crates/felan-auth/tests/generate.mjs:65-73,154` | Coding agent `auth-storage.js`; AI `utils/version.js`; dynamically imports the local `openai`, `device`, `other` and `keys` helpers above. | Yes, the version and the callback dependency of some provider helpers. Update the installed version assertion. |
| `crates/felan-catalog/scripts/reference.mjs:5-12` | Constructs the AI and coding-agent package roots for callers. No executable Pi import itself. | Check that it resolves to 1.8.0. |
| `crates/felan-catalog/scripts/generate.mjs:2-24` | AI `providers/all.js`, `env-api-keys.js`, `providers/model-schema.js` and package manifest; coding agent `model-resolver.js`, `model-config.js` and manifest. | Yes, resolver, manifests and provider data. Regenerate the full catalog. |
| `crates/felan-catalog/tests/builtin.mjs:3-9` | AI `providers/all.js`, `models.js`, `env-api-keys.js`, `providers/model-schema.js`. | No direct diff. Provider data changes the model and thinking-level matrix. |
| `crates/felan-catalog/tests/discovery.mjs:3-8` | Coding agent `remote-catalog-provider.js`; AI `providers/openrouter.js`, `providers/radius.js`. | Yes, remote catalog and OpenRouter. Recheck loopback paths and conditional headers. |
| `crates/felan-catalog/tests/legacy-radius.mjs:3-8` | Coding agent `model-runtime.js`, `auth-storage.js`, `models-store.js`. | No direct diff. Recheck Radius fixture output against the new fallback catalog. |
| `crates/felan-catalog/tests/record-federation-auth.mjs:3-10` | Coding agent `model-runtime.js`, `auth-storage.js`. | No direct diff. The test selects credentials, not model catalog membership. |
| `crates/felan-catalog/tests/registry.mjs:3-10` | Coding agent `model-runtime.js`, `model-registry.js`, `auth-storage.js`, `models-store.js`; AI `providers/all.js`. | No direct diff. Recheck new catalog membership and order. |
| `crates/felan-catalog/tests/resolver.mjs:1-5` | AI `providers/all.js`; coding agent `model-resolver.js`. | Yes, resolver and catalog inputs. |
| `crates/felan-catalog/tests/restored.mjs:1-5` | AI `providers/all.js`; coding agent `remote-catalog-provider.js`. | Yes, remote catalog and timestamp/data selection. |
| `crates/felan-catalog/tests/scope.mjs:4-7` | Uses coding agent `model-resolver.js` to resolve its `minimatch` dependency, rather than importing Pi code. | Yes, the resolver now resolves `minimatch` 11.0.9 instead of 11.0.3. Re-record and check scope matching and bounded expansion. |
| `crates/felan-catalog/tests/selection.mjs:3-9` | Coding agent `model-runtime.js`, `model-registry.js`, `model-resolver.js`; AI `models.js`. | Yes, resolver and transitive built-ins. Recheck default and exact model results. |
| `crates/felan-daemon/src/provider/local/extension_services/image-provider.mjs:2-10` | AI `providers/all.js`; coding agent `model-runtime.js`, `auth-storage.js`. | No direct diff. Provider data and dispatch change behind the model runtime. Recheck this oracle with both image APIs. |
| `crates/felan-daemon/src/provider/local/models/radius-alias.mjs:4-10` | Coding agent `model-runtime.js`, `auth-storage.js`. | No direct diff. Recheck the Radius aliases with the new catalog. |
| `crates/felan-engine/tests/nested.mjs:2-5` | Coding agent `nested-tool-calls.js`; agent core `agent-loop.js`. | No direct diff. |
| `crates/felan-extension/tests/bindings.mjs:21-27` | Coding agent `extensions/loader.js`, `extensions/runner.js`, `extensions/wrapper.js`, `event-bus.js`. | Yes, loader and runner. Existing tool wrapping does not call `appendUsage`. |
| `crates/felan-ext-codemode/record.mjs:8-15,32-38` | Codemode `runtime/prelude-source.js`, `source.js` and source reads of `identifier.js`, `declarations.js`; coding agent `extensions/codemode/tool.js`, `extensions/codemode/execute.js`, `settings-defaults.js`, and source reads of the execute, tool and tool-search files. | Yes, prelude and execute directly. The execute change forwards model session IDs only when models are enabled. Felan disables them, but execution still reaches the changed VM. Refresh embedded source and recorded cases together. |
| `crates/felan-tui-core/cases/record-colors.mjs:2-8` | TUI `colors.js`, `fuzzy.js`, `oklab.js`, `terminal-colors.js`. | No direct diff. Retarget the shared version gate. |
| `crates/felan-tui-core/cases/record-component.mjs:2-5` | TUI `tui.js`. | No direct diff. |
| `crates/felan-tui-core/cases/record-images.mjs:3-6` | TUI `terminal-image.js`. | Yes, capabilities. Use an environment that reaches the changed detection branch. |
| `crates/felan-tui-core/cases/record-text.mjs:2-7` | TUI `utils.js`, `word-navigation.js`, `tui.js`. | No direct diff. |
| `crates/felan-tui-core/cases/unicode.mjs:2-6` | TUI `utils.js`; `get-east-asian-width` is a non-Pi dependency resolved beside it. | No direct diff. Retarget the shared version gate. |
| `crates/felan-tui-markdown/cases/record.mjs:4-10` | TUI `components/markdown.js`, `terminal-image.js`, `latex.js`. | Yes, Markdown and terminal image. Add block HTML and display math inside a styled quote, and re-record the existing quoted list. |
| `crates/felan-tui-view/cases/record-hyperlinks.mjs:1` | Uses the Pi-loading `hyperlinks-support.mjs` helper already listed. | Yes, TUI entry point. Link-specific behavior did not change; the Markdown recorder owns the new enclosing-style inputs. |

## Port units

Size denotes scope. Small means one narrow behavior or version pin with a recorder. Medium means related behavior across modules in one crate. Large means multiple wire formats or a new dispatch path. Each unit owns the named crate and files or comparison cases, not changes assigned to another unit. The reference scripts should record only in isolated fixture environments.

| Unit | Scope | Size |
| --- | --- | --- |
| `felan-catalog` | Regenerate `data/catalog.json`, verify full order and the OpenCode default, migrate stale OpenRouter image API labels on restore and refresh, and compare scope matching against `minimatch` 11.0.9. Keep Felan default overrides separate. Own the catalog oracles and recordings. | Medium |
| `felan-models` | Patch Completions streamed reasoning, the OpenRouter finish classification, default identity in `src/transport.rs`, and this crate's request and registry recordings. | Medium |
| `felan-models-responses` | Preserve Codex WebSocket continuation across an output-token limit change. Update the fallback identity and this crate's request recordings. | Small |
| `felan-models-google` | Accept URL-safe thought signatures, update the fallback identity and record Gemini and Vertex. | Small |
| `felan-models-anthropic`, `felan-models-bedrock`, `felan-models-mistral`, `felan-models-pi-messages` | One independent small unit per adapter. Update only its default identity and version-gated recorder. Recheck changes to model data consumed by the recorder. | Small each |
| `felan-models-classifiers` | Own all typed adapter HTTP behavior and API discovery predicates. Split both OpenRouter image paths, refresh usage and error cases, and record System One calls for Baseten and OpenCode Go. Check the existing Radius exclusions with the new catalog, then add Radius transport parity if exposure is required. Update the fallback identity in the same crate. | Large |
| `felan-daemon`, model host | Own local typed image dispatch, Radius exposure and catalog-user-agent tests in `src/provider/local/models*` and the installed-reference comparison version in `migration/tools/session-compare/provider.mjs`. Verify the Windows command-backed auth path with fixtures. Coordinate API names with `felan-models-classifiers`. Update the image-list and classify scenarios in `migration/session-cases/scenarios-k12/` after both crates agree. | Medium |
| `felan-auth` | Update this crate's Pi version gate and pinned OAuth module lookup. Compare the existing auth recordings. The daemon owns callback socket lifetimes. | Small |
| `felan-daemon`, HTML export | Regenerate `src/session_files/html` with `tests/export-template.mjs`. Check embedded highlight.js and the cost marker against `session-export-html`. Own that comparison and the export template, not runtime interpolation changes. | Small |
| `felan-daemon`, OAuth callbacks | Own `src/provider/local/setup/login.rs`, the OAuth page recorder and one spare-socket shutdown regression. Check existing lifecycle before changing the Rust listener. | Small |
| `felan-compaction` | Add the three retry texts and OpenCode Go overflow pattern to this crate's tables. Make branch collection take the actual destination leaf, including root. Own the compaction recorder and unit fixtures. | Medium |
| `felan-engine` | Update this crate's retry and overflow recognition, queue a prompt when another run wins during auth, and resolve the destination leaf before summary and hooks. Implement engine-side usage append against the extension contract if needed. Own the engine oracle and the `input-queue`, `session-tree`, native-compaction and tmux `compact-branch` proof cases. Do not edit the compaction copy of the patterns. | Medium |
| `felan-session` | Separate the opened path, effective cwd, and custom session directory; test the first write and subsequent fork or clone in the session recorder. Do not replace Felan registry admission. | Medium |
| `felan-extension` | Check whether a supported extension needs `appendUsage`. Own any matching `SessionAccess` contract and extension oracle cases, and coordinate the engine implementation. Do not copy Pi's JavaScript loader and runner. | Small |
| `felan-runtime` | Compare native Windows Bash lookup and transport in the runtime references, with argv, environment and WSL stdin cases. Keep Felan host behavior distinct from Pi's standalone tool. | Small |
| `felan-models-llama` | Include autoloadable unloaded models without a preset and use `context_length` when loaded metadata is absent. Update the llama recorder and K16 discovery comparison. | Medium |
| `felan-ext-codemode` | Update the parameterless wrapper and regenerate the prelude. Add local shadowing regression cases. Keep the optional `models` global disabled. Own `record.mjs` and codemode cases. | Small |
| `felan-tui-dialogs` | Check tree search and prompt prefill against Felan's own client recorder. Do not copy the standalone Pi tree or WSL shortcuts where Felan's behavior still differs. | Small |
| `felan-tui-input` | Own `src/keys.rs`, shared default bindings, and key parser and keybinding recordings. | Small |
| `felan-tui-editor` | Own the editor, `Input`, autocomplete, fd stub and editor recordings. Depend on the new keybinding defaults rather than duplicating them. | Medium |
| `felan-tui-markdown` | Adjust style inheritance, retarget the Pi reference and record the affected ANSI output. | Small |
| `felan-tui-core` | Change GNU Screen detection and own terminal-image recordings and the shared core reference path. | Small |
| `felan-tui`, `felan-tui-screen`, `felan-tui-widgets` | Retarget only this crate's relevant pinned recorder or refresh its output after the input, editor and terminal-image changes. The implementation remains in the owning crates. The `felan-tui` unit can check the existing tree copy gap separately from the Pi MCP and standalone UI changes. | Small each |

No unit for Pi's stateless MCP, standalone session replacement, standalone terminal-loss handling, or V8 skill string allocation. The Windows command-backed auth check belongs to the daemon model host unit. The extension and engine usage work is conditional on a supported caller; the built-in host does not need JavaScript wrapper parity.

## State on 2026-12-06

The 71 rows include 34 done, 6 already present, 27 not applicable and 4 open.

- Windows command-backed credentials. K27 left Bash environment and legacy WSL stdin transport to W1 `T-EBEF90` in `30532471`.
- Text clipboard. The U8 follow-up needs native tree copy and a WSL test. The callback at `crates/felan-tui/src/commands.rs:806` fails.
- Windows shell lookup and transport. W1 `T-EBEF90` needs native comparisons. The recorder at `crates/felan-runtime/tests/reference.mjs:229-235` omits command transport.
- WSL detection. The U8 tree-copy follow-up needs a `WSL_INTEROP` fallback fixture for the clipboard path.
