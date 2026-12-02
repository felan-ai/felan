# Fusion

Load `felan_ext_fusion::FusionExtension` with `felan_extension::Runner::load`. It registers `/fusion` and `/fusion-models`. It registers no tools, completions, capabilities or system prompt additions. The `fusion` settings declare the participant list, comparison model, concurrency, timeout, answer length limit and thinking level. The defaults and labels are in `src/config.json`. Switch, fork, tree and shutdown hooks cancel outstanding work and close open UI elements.

## Host requirements

Supply a session with branch history, custom entry writes and idle state. Bind the optional `MODELS_SERVICE` for authenticated text model discovery and completion. Without it the commands still register but warn instead of running. Provide forms and actionable progress, view and document elements through `Binding::ui`. Deferral or cancellation of a form does not authorize inference. The configuration writer persists a saved lineup outside the current branch. If that write fails, the lineup remains in the session and the UI reports the error.

The first approved stage runs independent requests with bounded concurrency, then asks the comparison model to compare the answers. Review actions can retry failed participants, comparison or synthesis. Only an explicit synthesis action or its retry sends the fused text as a displayed custom message. Neither prompts nor output run as commands. The extension stores reviews in `felan.fusion-review.v1` entries and lineups in `felan.fusion-lineup.v1` entries.

## Not ported

- `createFusionExtension(host)` and its named JavaScript exports. Rust registers the same commands as the TypeScript default, `registerGenericFusion`. It does not host legacy Pi dialogs.
- The Pi scoped model registry and `resolveFusionModels`. The portable commands use `ModelsService::get_available` and `ModelsService::complete_simple`.
- The legacy picker and review decision codecs. The portable UI checks declared actions, target items and revisions instead.
- Waiting for each uncancellable JavaScript promise after its caller has stopped. Rust drops cancelled futures. A host that detaches work must observe the cancellation token. The replay checks every outstanding request token and rejects late publication.

## Differences

The engine's typed assistant message always includes usage. The replay checks unknown cost on saved review data instead of returning an invalid assistant message. A Rust string cannot retain a lone UTF-16 surrogate after truncation. Such a boundary produces a replacement character.

## Checking against TypeScript

Run `node rust/crates/felan-ext-fusion/tests/generate.mjs` at the repository root. Add `--write` to regenerate the checked-in cases from `packages/ext-fusion/dist`. The recorder uses isolated directories, scripted models and a recording UI. It makes no provider requests outside the fixture. On Unix the Rust suite replays each session without Node. It also checks the live recorder when Node and the built packages are available. The comparison normalizes newly allocated UI IDs and the review timestamp. It checks close counts and cancellation of each outstanding request at explicit synchronization points. A paused Tokio clock makes fixture model durations reproducible.

## TypeScript test map

The filenames and case titles below come from `packages/ext-fusion/test`. Parameterized titles identify the declaration rather than repeating the title for each parameter.

The map covers all 55 declarations, including the parameterized persistence-failure test. Backticked scenario names refer to `tests/scenarios.json`, replayed by `parity::recorded_scenarios`. Rows marked "Not ported" are the remaining test gaps.

### `config.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| requires explicit participants and defaults fusion to the current model | `configuration_and_reviews`, defaults and the empty participant case. |
| accepts provider model IDs containing nested slashes | `configuration_and_reviews`, nested participant and comparison references. |
| rejects duplicate, malformed, excessive and invalid bounded configuration | `configuration_and_reviews`, invalid fields in `config.json`. |

### `extension.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| declares optional Models and preserves configuration metadata and legacy exports | `configuration_and_reviews` checks the optional service and defaults. Not ported: JavaScript named exports and the metadata on the legacy factory. |
| registers commands without an optional runtime and warns without executing | `recorded_session`, command metadata, missing-Models warning and zero calls. |
| the named legacy factory awaits review before completing the command | Not ported. Uses the legacy Pi presentation factory. |
| the named legacy factory ignores selection that resolves after session shutdown | Not ported. Uses the legacy Pi presentation factory. |
| offers the saved lineup, preselects it on change, and waits for approval | Not ported. Uses the legacy Pi presentation factory. |
| does not make requests when saved-lineup confirmation is canceled | Not ported. Uses the legacy Pi presentation factory. `paginated lineup` covers cancellation after restoring the portable lineup. |
| compares answers, persists review, and only sends a message after explicit Fuse | Not ported. Uses the legacy Pi presentation factory. `recorded_session` covers the default command. |
| reopens an unfinished branch review without model requests | Not ported. Uses the legacy Pi presentation factory. `reopen review` covers the default command. |
| starts a new prompt after completed fusion and leaves cancellation request-free | Not ported. Uses the legacy Pi presentation factory. `new prompt after synthesis` covers the default command. |
| retries only failed participants and preserves successful answers | Not ported. Uses the legacy Pi presentation factory. `retry failed participant and synthesis` covers the default command. |
| rejects unavailable UI and busy runs before requesting models | Not ported. Uses the legacy Pi presentation factory. `unavailable UI` and `recorded_session` cover the default command. |
| uses an explicit presentation host in a print-mode daemon without inferring approval | Not ported. Uses the legacy Pi presentation factory. |
| does not spend when the user declines the request-count confirmation | Not ported. Uses the legacy Pi presentation factory. `decline confirmation` covers the default command. |
| saves a changed model lineup without inference and uses it for the next run | Not ported. Uses the legacy Pi presentation factory. `recorded_session` covers the default command. |
| does not adopt a lineup dialog result after the session changes | Not ported. Uses the legacy Pi presentation factory. |
| aborts in-flight model requests when session replacement begins | Not ported. Uses the legacy Pi presentation factory. |
| does not start requests if the session changes while model selection or confirmation is open | Not ported. Uses the legacy Pi presentation factory. |
| fences stale review actions after a session replacement | Not ported. Uses the legacy Pi presentation factory. |

### `generic.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| requires only optional Models and never consumes a legacy Fusion host | `configuration_and_reviews` and `recorded_session`, service declarations and the missing-service path. |
| does not treat unavailable standalone UI as approval to call models | `unavailable UI` |
| does not infer approval from deferred form delivery | `defer confirmation` |
| compares through the portable Models API without automatically synthesizing or applying output | `reopen review` |
| requires comparison, retries it explicitly, then synthesizes only on the declared action | `retry comparison` |
| retries only failed participants and retains synthesis instructions on retry | `retry failed participant and synthesis` |
| aborts before joining every outstanding provider call and never compares late cancelled results | `cancel panel` checks both request tokens, no comparison, no entry and a closed progress handle. Not ported: waiting for each uncancellable JavaScript promise to settle. |
| propagates action cancellation into inference and restores review controls after the provider settles | `cancel synthesis action`, including the action error, restored document and absence of a fused message. |
| allows the separate progress element to cancel a synthesis while its review action is pending | `cancel synthesis`, including the outstanding provider token and retry control. |
| saves a paginated searchable lineup in the session without inference and restores it on the next command | `paginated lineup` and `recorded_session`. The former also rejects a stale revision. |
| retains unavailable saved models as removable rows with recovery guidance and rejects invalid saves | `recover unavailable lineup` |
| still requires two available models before opening the picker | `one available model` |
| awaits global lineup persistence before closing the model picker | `await save` records the branch entry and open view before the writer completes, then checks the close count. |
| retains branch state and reports global persistence failure: %s | `save failure: configuration persistence is unsupported` and `save failure: host policy denied the write` |
| joins shutdown while inference ignores cancellation and fences late review publication | `shutdown during panel` checks cancellation, late publication, handle closure and admission after shutdown. Not ported: waiting for a detached provider promise after the Rust future has stopped. |
| closes a late-created progress handle exactly once during shutdown | `shutdown during presentation` holds the host presentation future open until the shutdown hook runs. |
| rechecks current Models availability before dispatch rather than trusting saved model metadata | `model removed after selection` |
| paginates full review text and renders model output as escaped untrusted content | `review_boundaries`, `escaped paginated review`. Compares every page, including escaped controls and Unicode page breaks. |
| keeps unknown provider cost unknown and rejects undeclared or malformed actions | `review_boundaries`, `unknown usage`, and `validate review actions`. Missing usage is tested on saved review data. `AssistantMessage` requires a usage object. |

### `models.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| resolves authenticated models and preserves nested provider/model IDs | `inherited comparison and nested model IDs` covers the portable command. Not ported: Pi streaming. |
| rejects models outside the authenticated session scope | `model removed after selection` checks service availability before dispatch. Not ported: the separate Pi model scope. |
| rejects unavailable inherited fusion model before any request | `no current comparison` opens the picker and permits cancellation with no requests. Not ported: the legacy synchronous exception. |
| rejects duplicate participants and cancellation before discovery | `configuration_and_reviews` covers duplicate participants. Not ported: aborting the legacy Pi registry before discovery. |

### `orchestration.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| runs bounded participant requests on identical input, compares answers, and keeps synthesis explicit | `bounded panel` measures the peak number of concurrent calls, checks each prompt, and synthesizes on the review action. `retry comparison` also checks the action list after a comparison failure. |
| continues after a participant failure when at least two answers succeed | `partial panel` |
| requires two successful answers and preserves original results if comparison fails | `retry failed participant and synthesis` and `retry comparison` |
| bounds retained output and propagates cancellation without turning it into partial success | `bounded panel` checks truncated answer text and `cancel panel` checks that an interrupted panel does not produce a partial review. |
| rejects overlong prompts or a missing comparison model before participant calls | `overlong prompt` and `no current comparison` exercise these inputs before inference. Not ported: the legacy runtime accepts a missing `fusionModel` field, unlike the portable runtime. |

### `presentation.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| validates choices against the displayed model scope and preserves order | Not ported. These are legacy picker and decision payloads. The portable UI validates wire actions against a declared element revision. |
| does not let an alternate-model selection mutate the participant lineup or inherit silently | Not ported. These are legacy picker and decision payloads. The portable UI validates wire actions against a declared element revision. |
| limits actions to the current phase and available review data | Not ported. These are legacy picker and decision payloads. The portable UI validates wire actions against a declared element revision. |
| preserves large structured Unicode reviews with portable UTF-8 accounting | `review_boundaries`, `large Unicode` and `oversized Unicode`, compare validity and serialized byte counts. The legacy `parseFusionReview` export is not ported. |

### `session-state.test.ts`

| TypeScript test | Rust coverage |
| --- | --- |
| loads only the latest validated review from the active branch | `invalid newest branch entry` and `reopen review` |
| rejects malformed and oversized persisted state | `review_boundaries`, negative duration, oversized prompt and oversized answer. |
