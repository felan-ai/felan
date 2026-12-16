# Codex

Load `felan_ext_codex::CodexExtension` with `felan_extension::Runner::load`. It registers the sequential `apply_patch` tool and its partial-failure result hook. Model IDs qualify if they are `gpt` or start with `gpt-`, ignoring ASCII case. The provider must be exactly `openai` or `openai-codex`. On those models the extension removes active `edit` and `write` and appends `apply_patch`. Other tools keep their order. Leaving GPT restores only the originally active ordinary editing tools. The extension adds no commands, shortcuts, capabilities or prompt hooks. `src/patch-definition.json` contains the tool schema, description, prompt snippet and guideline captured from TypeScript.

The `codex` settings cover legacy fast mode, priority, verbosity, cached WebSockets, deferred post-run compaction and image generation. See `src/config.json` for defaults, allowed values and deprecation text. On eligible Responses requests, the provider-request hook sets verbosity and, when priority or legacy fast mode calls for it, service tier. It changes `strict: null` to `strict: false` only on function tools. The execution contribution reports native thinking-update support on eligible Responses models. Compaction handlers track agent runs and session replacement, defer eligible threshold compaction, and refuse a run hold while the current run owes compaction.

Priority `ultrafast` uses exact lowercase `gpt-<major>-astra` or `gpt-<major>-sol` identifiers with an optional `.minor` after the major. Astra qualifies at version 6 and later, and Sol at version 6.1 and later. Numeric components use ASCII digits without leading zeros. A minor of `0` is valid. Suffixes and extra version components do not qualify. Other eligible models fall back to `priority`. Explicit `normal` selects `default` even with legacy fast mode enabled.

## Host requirements

Bind workspace file I/O through `AgentRuntime`, active tool selection through `HostActions`, and session state, transcript access and compaction through the hook context. Bind context UI to display compaction errors. File changes run through the bound runtime, including exclusive adds and move rollback. The extension registers the image provider only if `MODELS_SERVICE` is present and `imageGeneration` is enabled. The service supplies initial availability. The model registry supplied on `session_start` supplies auth status and resolves the `openai-codex` token on request. Image generation uses the Codex subscription endpoint and an account ID from that token. The extension invokes no external program. Tests use synthetic tokens and never contact ChatGPT.

## Not ported and differences

The packaged daemon wraps live streams and calls `CodexExtension::prepare_response_options` to apply the session's `transport`, `serviceTier` and `textVerbosity` policy. It passes the resulting `StreamOptions` to the original adapter once. The request hook still handles tier, verbosity and strictness in the final JSON payload.

The native policy changes explicit `websocket` to `websocket-cached` only for `openai-codex` on `openai-codex-responses` with caching enabled. It leaves `sse`, `auto`, `websocket-cached`, an absent transport and other providers' transports unchanged. The adapter can still choose a WebSocket when transport is absent. The policy preserves an incoming service tier if neither priority nor legacy fast mode supplies one. It sets native `textVerbosity` only on eligible `openai-codex-responses` calls, including that API on the `openai` provider.

Image provider auth in Rust returns a key and a configured flag, not Pi's auth mechanism, source label or JavaScript `AbortSignal` argument. The image provider contract has no caller-supplied HTTP headers or fetch function. The native implementation sets the subscription headers and does not follow redirects with credentials. Dropping an unsuccessful HTTP response replaces JavaScript stream cancellation. The Rust compaction hook compares the full event entry with the transcript entry by ID and value rather than by object identity. It identifies cancellation by signal or error text rather than JavaScript error class. Patch queues coordinate overlapping calls to this extension; the runtime does not expose Pi's shared mutation queue for arbitrary tools. File I/O diagnostics come from the selected runtime.

## Checking against TypeScript

Run `node crates/felan-ext-codex/tests/generate.mjs` at the repository root. Add `--write` to regenerate the definitions and fixtures. The recorder imports the built TypeScript package in isolated directories. The Rust suite compares recorded hook, request, tool and image results, including the serialized image request body and the patch tool metadata. It replays checked-in data without Node and checks the live recorder when available.

`tests/requests.mjs` supplies the model identifiers shared with `tests/cases.mjs`. The recorder prints the identifier, priority, request-step and policy-case counts. The priority cases check the request tier and both native transports across all three eligible routes, explicit priorities and legacy fast settings. They include the four formerly listed identifiers, later versions, explicit zero minors, malformed identifiers and version components longer than a fixed-width integer.

From the repository root, export `CARGO_TARGET_DIR=/tmp/felan-rust-target/x24 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo`. Run `cargo-fmt fmt -p felan-ext-codex -- --check`, `cargo-clippy clippy --locked -p felan-ext-codex --all-targets -- -D warnings` and `/opt/homebrew/bin/cargo nextest run --locked -p felan-ext-codex --features migration --no-fail-fast`. The migration feature also checks that the original reproduces the fixtures.

## TypeScript test map

The 75 titles below come from `packages/ext-codex/test`. Parameterized titles match the declarations. Fixture row numbers start at 1. Compaction traces replay the run state, transcript entry comparison and notification decisions. They do not exercise engine compaction or the host's asynchronous callback delivery.

### `config.test.ts`

All six map to `configuration` in `src/parity.rs`, with inputs in `tests/config.json`.

| TypeScript title | Rust case |
| --- | --- |
| `marks the legacy boolean deprecated without dropping stored values` | `fast` deprecation metadata and `{fast:true}` through validation and resolution. |
| `provides the normal settings defaults` | The empty object resolves to all recorded defaults. |
| `validates programmatic settings` | Combined overrides and invalid verbosity and booleans. |
| `declares and validates the image generation setting` | Default, `true`, `false` and invalid `imageGeneration` inputs. |
| `accepts a CodexConfig without image generation settings` | Omission and defaulting in the empty object and `{fast:true}`. The TypeScript type assignment does not apply to Rust. |
| `preserves omission and validates exactly the three priority choices` | Priority has no default, remains absent on omission, and accepts only `normal`, `fast` and `ultrafast`. |

### `extension.test.ts`

Request cases use `recorded_request_hooks_and_native_options` in `src/request_tests.rs` and named traces in `tests/request.json`. Tool activation and registration use `registered_hooks_and_active_tools` in `src/parity.rs` and `tests/policy.json`. Compaction cases use `compaction_decisions_and_notifications` in `src/parity.rs` and named traces in `tests/compaction.json`. Image auth cases use `image_provider_registration_and_login` in `src/auth_tests.rs` and `tests/auth.json`.

| TypeScript title | Rust test or case |
| --- | --- |
| `resolves ultrafast and fallback afresh after model selection through the provider hook` | `tier after model select`. |
| `replaces only ordinary coding tools and preserves unrelated tools for eligible models` | `registered_hooks_and_active_tools`, activation from the full ordinary tool list. |
| `normalizes Codex function-tool strictness through the provider hook` | `strictness hook`. |
| `preserves Pi-native reasoning updates on %s/%s` | `reasoning update` for all three provider and API pairs, plus hook absence in `registered_hooks_and_active_tools`. Compares JSON values, not JS reference identity or Pi's `appendEntry` spy. |
| `restores ordinary tools when switching away and activates on a later GPT selection` | `registered_hooks_and_active_tools`, active lists as the model switches between eligible and ineligible choices. |
| `keeps ordinary tools for non-GPT OpenAI models` | `registered_hooks_and_active_tools`, `openai/o3` activation steps. |
| `defers eligible threshold compaction until the agent settles by default` | `default`. |
| `refuses a run hold while it owes the run a deferred compaction` | `default` before threshold, while deferred, and after settlement. |
| `schedules at most one post-agent compaction per agent run` | `default`, repeated threshold before and after completion, followed by a new run. |
| `does not report user-aborted post-agent compaction as a failure` | `aborted`. |
| `does not follow a completed immediate compaction with post-agent compaction` | `immediate`. |
| `lets %s compaction supersede a deferred threshold without another post-agent compaction` | `manual` and `overflow`. |
| `ignores completion callbacks from a replaced session` | `replacement`. |
| `ignores %s callbacks after session shutdown invalidates the context` | `stale success`, `stale error` and `cancelled after shutdown`. Tests callback rejection in the state machine, not Pi's stale-context exception. |
| `ignores a successful compaction event from a replaced session` | `foreign entry`, `foreign entry without successor` and `foreign entry with reused id`. |
| `recognizes a successful compaction after its branch advances` | `branch advanced`. |
| `supersedes stale Pi compaction attribution after a failure` | `retry` and `failed immediate with deferred retry`. Neither extension handles the failure event itself. |
| `preserves a queued run compaction request until the previous compaction completes` | `queued` and `queued while busy`. |
| `keeps Pi threshold timing when post-agent compaction is disabled` | `disabled`. |
| `does not defer threshold compaction for non-GPT models` | `ineligible`. |
| `does not defer manual or overflow compaction` | `explicit compaction`. |
| `clears deferred state if the model changes before settlement` | `change model`. |
| `declares optional Models access without losing its execution contribution` | `registered_hooks_and_active_tools`, optional `MODELS_SERVICE` and one execution contribution. |
| `registers only a native image provider by default` | `image_provider_registration_and_login`, no text models, image discovery and one Codex availability lookup. The Pi unregister assertion is not ported. |
| `does not register when disabled or Models is absent: %j` | `image_provider_registration_and_login`, `disabled` and `absent`. |
| `uses the initial availability result %s before session_start` | `image_provider_registration_and_login`, initial checks for `true`, `false` and `rejected`, with one lookup and no token. Rust has no Pi auth source label. |
| `uses registry auth status after session_start despite initial availability %s` | `image_provider_registration_and_login`, configured and unconfigured registry auth for both initial states. Does not spy on the token accessor. |
| `resolves the current session registry token only after session_start` | `image_provider_registration_and_login`, initial no token, trimmed token, absent token and subsequent session start. Does not cover every Pi auth-object shape. |

### `images.test.ts`

Image HTTP cases use `recorded_image_requests` in `src/images.rs` and `tests/images.json`. Registry cases use `image_provider_registration_and_login` in `src/auth_tests.rs` and `tests/auth.json`.

| TypeScript title | Rust test or case |
| --- | --- |
| `generates images with Codex headers, byte-derived MIME, usage and response id` | `recorded_image_requests`, rows 1 and 45. Caller headers and JS signal identity are not ported, and the fixture omits timestamps. |
| `edits images using data URLs and the selected model id` | `recorded_image_requests`, row 2. |
| `handles %s reference images` | `recorded_image_requests`, rows 3 and 4 for five and six images. |
| `rejects $label before fetching` | `recorded_image_requests`, rows 5 to 14 for validation before send. The fixtures do not repeat every invalid JWT spelling. |
| `sanitizes HTTP %s failures with body=%s` | `recorded_image_requests`, rows 15 to 18 for status mapping. No JS response-body read or cancel spies. |
| `preserves the HTTP error when cancelling the response body fails` | Not ported. Rust drops an unsuccessful response without calling a fallible JavaScript `ReadableStream.cancel()`. |
| `returns a sanitized error for malformed JSON` | `recorded_image_requests`, row 19. |
| `rejects absent or invalid image data %#` | `recorded_image_requests`, rows 24 to 38 and 44. No mixed valid and invalid array fixture. |
| `accepts nonempty base64 in four-character blocks: %s` | `recorded_image_requests`, rows 39 to 43. |
| `never rejects or includes fetch error details` | `recorded_image_requests`, row 20. Rust injects a send failure with no detail field. |
| `honors a caller abort during the request` | `recorded_image_requests`, row 22. Uses a Rust cancellation token instead of checking JavaScript signal identity. |
| `does not fetch when the caller has already aborted` | `recorded_image_requests`, row 21. |
| `reports its five-minute timeout as an error` | `recorded_image_requests`, row 23 with paused Tokio time and a pending send. Does not assert the timer duration. |
| `detects MIME from bytes or format %#` | `recorded_image_requests`, rows 45 to 56. No high-bit GIF lookalike fixture. |
| `omits absent or invalid usage %#` | `recorded_image_requests`, rows 2 and 57 to 62. The JS mock's non-finite numbers are not valid JSON. |
| `preserves zero usage and every returned image` | `recorded_image_requests`, row 63 for all-zero usage and row 1 for two images. |
| `lists only image models and offers no login flow` | `image_provider_registration_and_login`, image model metadata and empty text model list. The Rust provider does not expose a Pi `login` method. |
| `checks availability without resolving tokens and passes through the abort signal` | `image_provider_registration_and_login` covers initial availability independently of the resolved token. Abort-signal forwarding and the token accessor spy are not ported. |
| `resolves the current token through the credentials bridge` | `image_provider_registration_and_login`, absent and changing registry tokens. The Pi credentials callback and its signal and source-label assertions are not ported. |
| `returns error streams for both chat entry points` | `image_provider_registration_and_login` checks the final error from Rust's single `stream` entry point. The separate Pi `streamSimple` and event count are not ported. |
| `integrates with Pi availability and auth using only in-memory storage` | Not ported as a single flow. `image_provider_registration_and_login` covers Rust registry auth and model discovery. `recorded_image_requests` separately covers request construction and stubbed sends, without Pi's model runtime. |

### `policy-request-transport.test.ts`

The new policy cases use `tests/request.json`. Tests of `prepare_response_options` do not invoke a provider.

| TypeScript title | Rust test or case |
| --- | --- |
| `'resolves %s with legacy fast=%s consistently on ' + provider + '/' + api` | `recorded_priority_and_eligibility`, all priority and legacy settings on `openai/openai-responses`, `openai/openai-codex-responses` and `openai-codex/openai-codex-responses`. Checks payload tier and native tier for SSE and WebSocket options. |
| `explicit normal overrides existing premium routing while omitted priority preserves it` | `recorded_request_hooks_and_native_options`, `premium tier overridden` and `premium tier preserved`. |
| `does not change ineligible requests for %s` | `recorded_request_hooks_and_native_options`, `ineligible normal`, `ineligible fast` and `ineligible ultrafast`. |
| `handles %s/%s` | `recorded_priority_and_eligibility`, `eligibility` rows for all provider and ID pairs. |
| `requires a selected model` | `recorded_priority_and_eligibility`, missing model. |
| `adds fast mode and merges verbosity into eligible Responses payloads` | `recorded_request_hooks_and_native_options`, `verbosity merge`. |
| `leaves non-GPT, other-provider, and non-Responses requests untouched` | `recorded_request_hooks_and_native_options`, `ineligible payloads`. |
| `normalizes nullable strictness for %s/%s function tools` | `recorded_request_hooks_and_native_options`, `strictness` on both eligible APIs. Tests final payloads, not frozen JavaScript inputs. |
| `does not normalize malformed or already-compatible tool payloads` | `recorded_request_hooks_and_native_options`, `malformed and compatible tools`. |
| `does not normalize tools for an ineligible model or non-object payload` | `recorded_request_hooks_and_native_options`, `ineligible payloads`. |
| `maps %s with force=%s` | `recorded_request_hooks_and_native_options`, `transport cache true` and `transport cache false`. |
| `sets native options only for eligible requests` | `recorded_request_hooks_and_native_options`, `native fields`, including the existing session ID. |
| `wraps each session independently without extra provider calls` | Not ported. `StreamOptions` cannot carry the native fields and the Codex execution contribution does not wrap `StreamFn`. |

### `tools.test.ts`

Patch fixtures in `tests/patch.json` replay the registered tool and its result hook through `recorded_patch_calls_and_files` in `src/parity.rs`. The fixture compares results and files rather than the internal TypeScript `ApplyPatchError` class.

| TypeScript title | Rust test or case |
| --- | --- |
| `applies add, update, and delete sections through AgentRuntime` | `recorded_patch_calls_and_files`, row 1. |
| `treats an adjacent Delete File and Add File for the same path as one replacement` | `recorded_patch_calls_and_files`, row 2. |
| `leaves the original file in place when an adjacent replacement write fails` | `recorded_patch_calls_and_files`, row 16. |
| `rejects a repeated path when Delete File and Add File are not adjacent` | `recorded_patch_calls_and_files`, row 3. |
| `uses exclusive creation for concurrent Add File patches` | `recorded_concurrent_exclusive_add` in `src/parity.rs` replays `tests/concurrent-add.json`. Checks one success, one rejection, both exclusive write flags and final bytes. |
| `rolls back a move destination when source removal fails` | `recorded_patch_calls_and_files`, row 17. |
| `reports the destination when move rollback also fails` | `recorded_patch_calls_and_files`, row 18, including the partial-failure hook. |
