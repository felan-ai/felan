# DiscreteStack

Load `DiscreteStackExtension` with `felan_extension::Runner::load`. It registers one native provider and requires no configuration or services. `data` exports the two model definitions, endpoints and environment variable names without reading any host state.

`DiscreteStackExtension::default()` uses the environment through the bound `AgentRuntime`. To add stored credentials and runtime keys, pass a `CredentialLookup` to `DiscreteStackExtension::with_credentials`. The host supplies the effective credential after it applies any runtime override and resolves any stored key template. Pass `None` for no credential. An empty, unresolved or unsupported stored credential still owns the provider and blocks fallback to the environment. The extension never reads or writes `auth.json` itself.

The host can use `LOGIN_NAME` for the login method label. `login` asks the supplied prompt callback for a secret and returns the credential for the host to save. It does not mark the key as managed. A managed key must carry `DISCRETESTACK_KEY_TYPE=provider` in the same source as the key. `check_auth` reports availability without interpreting the key type. Requests with an invalid key type fail before transport begins.

The provider routes requests through `felan_models::OpenAiCompletions`. `resolve_discrete_stack_auth` returns the endpoint, source and normalized key type. The key type also survives a round trip through `ModelProvider::resolve_auth` and a subsequent `StreamOptions` override. The adapter sends `x-session-id` when the request has a session ID and cache retention is active. The gateway uses it to keep cache partitions separate when several sessions share a key.

## Catalog overlays

A host can load `models.json` and pass its catalog to `DiscreteStackProvider::apply_model_overlays`. The packaged daemon does not call this method yet. Call it again after reloading the catalog. It updates the provider's chat model list and restores the built-in list if no overlay applies or if composition fails. The returned error identifies an invalid overlay. The configured API key still chooses the personal or managed request endpoint even when a listed model has a different base URL.

## Reference checks

Run `node tests/generate.mjs` in this directory to check the recording. Add `--write` to regenerate it. The generator loads the built TypeScript extension and Pi's model runtime into a temporary home. It uses fake keys, replaces `fetch`, and removes its temporary files. It does not start Felan.

Run `cargo test -p felan-ext-discretestack` from the repository root. The recording covers both registrations, 20 credential cases, a login and environment refresh, and 14 chat cases. Rust checks the recorded chat URL, method, authorization and cache partition headers, exact body bytes, and completion result. A test adapter replaces the authority with a loopback address but keeps the selected path. The live generator check skips with a reason if Node or the built TypeScript packages are absent. The recorded cases still replay without Node.

Run `node tests/record-overlays.mjs` with Node 22.23.4 to verify the four catalog cases. Add `--write` to regenerate the recording. The recorder loads the original extension through Pi's registry with synthetic `models.json` files and blocks network requests. Rust replays all nine model entries and the composition diagnostic.

## TypeScript test map

The TypeScript locations are in `packages/ext-discretestack/test`. The Rust tests are in `src/parity.rs`.

| TypeScript location | Behavior | Rust test |
| --- | --- | --- |
| `index.test.ts:7` | Default and named factory each register one native provider and its login method | `registers_only_the_native_provider`, `login_returns_a_personal_credential_and_environment_changes_are_visible` |
| `package.test.ts:8` | Manifest metadata, MIT license, source notice | `model_data_and_package_attribution`. npm versions, peer dependencies, export maps and publish settings do not apply to the private Rust crate. |
| `package.test.ts:35` | Built entrypoints and standalone provider data | `model_data_and_package_attribution`, `registers_only_the_native_provider`. No JavaScript import scan or `.d.ts` checks apply to compiled Rust exports. |
| `provider.test.ts:73` | Model IDs and order, limits, prices, thinking levels and compatibility flags | `model_data_and_package_attribution` |
| `provider.test.ts:114` | Missing key and environment personal key after refresh | `credential_availability_and_resolution`, `login_returns_a_personal_credential_and_environment_changes_are_visible` |
| `provider.test.ts:133` | Managed environment key | `credential_availability_and_resolution`, `streams_recorded_chat_requests_through_the_completions_adapter` |
| `provider.test.ts:143` | Login prompts for a secret and the saved personal key ignores the ambient key type | `login_returns_a_personal_credential_and_environment_changes_are_visible` checks the saved shape and reopens it through a fake credential lookup. |
| `provider.test.ts:164` | Managed stored key | `credential_availability_and_resolution` |
| `provider.test.ts:175` | Runtime key ignores the ambient key type | `credential_availability_and_resolution` uses a fake host runtime credential override. |
| `provider.test.ts:185` | Invalid key type leaves the models available and rejects the request | `credential_availability_and_resolution`, `streams_recorded_chat_requests_through_the_completions_adapter` |
| `provider.test.ts:196` | Both key types send authenticated requests to the matching endpoint | `streams_recorded_chat_requests_through_the_completions_adapter` |
| `provider.test.ts:208` | Passing resolved credentials back keeps the managed endpoint | `credential_availability_and_resolution`, `streams_recorded_chat_requests_through_the_completions_adapter` |
| `provider.test.ts:223` | Separate session cache partitions, no legacy affinity headers | `streams_recorded_chat_requests_through_the_completions_adapter` |
| `provider.test.ts:237` | No affinity header without a session ID | `streams_recorded_chat_requests_through_the_completions_adapter` |
| `provider.test.ts:244` | Both models send the correct reasoning effort and request fields | `streams_recorded_chat_requests_through_the_completions_adapter` |

## Host contract limits

- The packaged daemon loads the extension, supplies its credential lookup and handles the login prompt and credential persistence. No daemon or client runs in these tests.
- `ModelProvider` exposes configured status as a Boolean and `RequestAuth` has no endpoint or source field. The provider keeps the endpoint selection in its stream and returns the normalized key type in `RequestAuth.env`. Use `resolve_discrete_stack_auth` when the caller needs the endpoint and source. An unavailable credential returns an empty `RequestAuth` through the shared contract. The DiscreteStack method returns `None` as in the original.
- Standalone registration uses the built-in list until the host supplies overlays. Request-time overlay auth and headers, and dispatch to other APIs named in `models.json`, are not part of this catalog integration.
- Rust errors retain the diagnostic text but not JavaScript's `ModelsError` class, code, stack or nested `cause`. The tests compare the provider's error message and verify the original key type diagnostic. The wire comparison covers the four headers DiscreteStack uses or deliberately omits. It does not compare the SDK's default headers, live gateway behavior or retry timing.
