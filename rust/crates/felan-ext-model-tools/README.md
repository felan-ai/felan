# Model tools

Register `ModelToolsExtension` to load `@felan-ai/ext-model-tools`. `classify` uses the session runtime's classifier. `generate_images` requires the optional `felan.models@1` service to return at least one authenticated image model. Empty or failed discovery at load registers a `session_start` handler that tries again. Once the tool registers, it checks availability again on every call.

The extension registers no commands, config fields, capabilities or prompt snippets. `src/definitions.json` contains the exact registered tool names, descriptions, labels and schemas from the built TypeScript package. Image references go through `AgentRuntime::read_file`. Outputs go into session storage under `model-tools/images/<uuid>/`. The extension validates every output before creating its directory. If a write fails, it removes only the directory it created.

## Verification

`tests/generate.mjs` sets up an isolated home, loads the TypeScript extension and gives it recording implementations of the runtime and models service. No case starts a daemon or contacts a provider. The fake clock and UUID sequence only affect the reference recorder. `replay_model_tools` compares the Rust call sequence, declarations, serialized text, result shape, usage, saved bytes and failure messages against those recordings. It checks generated UUIDs for v4 and uniqueness before substituting the recorded IDs. It compares elapsed time by type rather than by wall-clock duration unless the classifier supplies its own measurement.

Run `node tests/generate.mjs` in this directory to check the fixtures. Add `--write` to regenerate them. `typescript_oracle_is_current` also runs the check during Cargo tests. The recorded cases still run when Node or the TypeScript dist is missing.

## TypeScript test map

The table names the TypeScript tests by subject, in source order. Case names refer to rows replayed by `replay_model_tools`.

| Source test | Rust test or recorded case |
| --- | --- |
| `models.test.ts`: optional service absent | `registration-true-null` and the requirements assertion |
| No feature-specific service export | The crate exports only `ModelToolsExtension`. The npm export map has no Rust equivalent. |
| Service receiver and cancellation | `list`, `discover-abort` |
| No host binding | `registration-false-null` |
| Queries only authenticated image models | `list`, `registration-false-ok` |
| Redacts discovery errors | `discover-err` |
| Forwards abort and rejects late results | `discover-abort`, `preAbort` |
| `classify.test.ts`: absent without a classifier | `registration-false-*` |
| Custom classifier, all judgments and metadata | `all-judgments` |
| Effective runtime rather than models service classifier | `all-judgments`, `registration-false-ok` |
| Does not invent identity, token counts or prices | `no-metadata` |
| Pi classifier bridge with no second model selection | `pi-bridge`. The generator exercises the Pi bridge against a fake provider. Rust tests the resulting classifier contract. |
| Rejects malformed requests before inference | `bad-questions-*`, `bad-request-*`. These cover JSON inputs. |
| Rejects circular state | The Rust input type cannot contain cycles. See below. |
| Preserves reserved question IDs | `reserved` |
| Redacts failure and rejects invalid answers | `classifierError`, `missing`, `badChoice`, `badConfidence` |
| Admission and early or late cancellation | `deny`, `earlyCancel`, `lateCancel` |
| `image-data.test.ts`: raster signatures and decode | `images::tests::recorded_raster_signatures` |
| Unsupported and truncated signatures | `images::tests::recorded_raster_signatures` |
| `images.test.ts`: safe listing without inference | `list` |
| Does not forward extra metadata | `list`, `generated` |
| Text, images, distinct artifacts and real accounting | `generated`, two generations |
| Runtime reads and MIME detection | `reference` |
| Unsafe paths | `path-*` |
| Malformed arguments | `invalid-image-*` |
| Missing model and discovery errors | `discover-none`, `discover-err` |
| Rejects references for a text-only model | `text-only-model` |
| Redacts read failures and rejects non-image bytes | `reference-fail`, `reference-bad` |
| Validates all output before writing | `invalid-output-*` |
| Redacts provider failures and rejects text-only replies | `providerError`, `failed`, `empty` |
| Pre-aborted, late-aborted and provider-aborted calls | `preAbort`, `lateAbort`, `aborted` |
| Does not reuse or delete an existing directory | `collision` |
| Removes its partial artifacts on failure or cancellation | `rollback`, `cancelWrite` |
| Does not invent usage or zero prices | `reference`, `unpriced`, `invalid-usage` |
| Registers immediately when models exist | `registration-false-ok` |
| Registers once after a failed or empty discovery | `registration-false-err,ok`, `registration-false-none,ok` |
| Overlapping session starts | `overlapping-starts` |
| Keeps tool unavailable on failed or empty session discovery | `registration-false-none,err`, `registration-false-none,none` |
| Missing service registers no tool or handler | `registration-false-null` |
| Classifier independent of image discovery | All `registration-true-*` and `registration-false-*` pairs |

## Not ported

No extension registrations or executable tool paths are omitted. The public TypeScript factory and standalone discovery helper are not separate Rust entry points. The host supplies dependencies through `Binding`. Rust cannot accept a function, `undefined`, `NaN`, a `Date` object or a cycle as JSON tool input. A numeric `text` field is not a `ContentBlock::Text`, so the fake exercises the invalid output path with a thinking block instead. A Rust host supplies typed classifier and image responses. Parsing an untyped provider response belongs to that provider.

## Differences

The Rust tool contract always supplies a cancellation token. Calls therefore pass `Some(signal)` even when the caller did not request cancellation. Load-time and session-start discovery pass `None`. Locally measured durations use a monotonic clock. A callback can return any supported classifier, but the Rust extension does not embed Pi. The service and runtime traits define what a Rust host can supply, including unsigned classifier token counts and a required cost object on image usage.
