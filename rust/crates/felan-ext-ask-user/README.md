# felan-ext-ask-user

Load `AskUserExtension::default()` with `felan_extension::Runner::load`. Supply the package's UI in `Binding::ui`. The extension requires no services or config. It registers one capability and one sequential tool, `ask_user`.

Use `AskUserExtension::with_host` to replace the form interaction. `AskUserHost::ask` receives the normalized questions, per-call hints, call and session IDs, the extension context, cancellation token and progress callback. The tool validates the host's reply before it returns text and details. Invalid progress does not produce an update.

`data::read_ask_user_form` returns the question array in its original JSON property order, or `None` for an unsupported form. Pass that array and a generic form answer to `data::decode_ask_user_form_answer`. `data::encode_ask_user_form_answer` takes the form and question answers, or JSON null for cancellation. Neither codec parses Markdown or calls the host. Protocol checks come from `felan_protocol::wire`.

## Reference checks

`tests/generate.mjs` loads the built TypeScript package into an isolated temporary home. It captures the registered definition in `src/definition.json` and the package's outputs in `tests/fixtures/`. It does not start a client, daemon or model provider. Run these commands in the crate directory:

```sh
node tests/generate.mjs          # compare with the recorded bytes
node tests/generate.mjs --write  # regenerate from the TypeScript package
```

`cargo test -p felan-ext-ask-user` checks the recorded cases without Node. On Unix it also compares five large form and answer cases against the live package, so the repository need not store repeated 100 KiB questions. The live check prints a skip reason if Node or the built package is missing. Runner tests use the Unix `HostAgentRuntime` without performing host I/O.

`s01_tool_definition_bytes` passes the Rust declaration through the OpenAI request builder and checks for its exact bytes in the s01 request body. `s04_interaction_and_provider_reply` compares the generated form with `interaction.requested`, round-trips the recorded `interaction.answer`, and executes the tool with that answer. Its result text must match the next recorded provider request.

## TypeScript test map

Locations below are in `packages/ext-ask-user/test`. Rust tests are in `tests/parity.rs`. A location that uses `it.each` includes the whole parameter table.

| TypeScript location | Behavior | Rust test |
| --- | --- | --- |
| `index.test.ts:14` | Registration, schema, execution mode, prompt guidance | `registers_portable_sequential_tool`, `s01_tool_definition_bytes` |
| `index.test.ts:49` | No host display defaults, per-call hints reach the host | `host_execution_progress_and_abort` |
| `index.test.ts:59` | Inherited defaults and stable IDs | `options_and_request_normalization` |
| `index.test.ts:101` | Primitive and alias option titles | `options_and_request_normalization` |
| `index.test.ts:135` | Argument preparation before agent validation | `prepared_proxy_arguments_pass_agent_validation` |
| `index.test.ts:150` | Unusable option diagnostic | `options_and_request_normalization` |
| `index.test.ts:160` | Normalized request, progress, final answer | `host_execution_progress_and_abort` |
| `index.test.ts:185` | Cancelled, unavailable and deferred results | `host_execution_progress_and_abort` |
| `index.test.ts:200` | Invalid or incomplete host answers | `host_execution_progress_and_abort` |
| `index.test.ts:212` | Missing deferred interaction ID | `host_execution_progress_and_abort` |
| `index.test.ts:221` | Abort while the host is pending | `host_execution_progress_and_abort` |
| `form.test.ts:50` | Single choice, multiple choices, freeform, comment, four-question wizard | `form_codec_and_v2_contract` |
| `form.test.ts:62` | Stable option IDs and omitted answers | `form_codec_and_v2_contract` |
| `form.test.ts:74` | Host IDs and repeated question text | `form_codec_and_v2_contract` |
| `form.test.ts:85` | Reordered keys, missing or malformed hint | `form_codec_and_v2_contract` |
| `form.test.ts:102` | Field and action semantics | `form_codec_and_v2_contract` |
| `form.test.ts:119` | Identity errors, invalid or conflicting responses, UTF-8 byte limit | `form_codec_and_v2_contract` |
| `form.test.ts:142` | All skipped, invalid generic envelopes | `form_codec_and_v2_contract` |
| `form.test.ts:152` | Version 2 hint, fields and actions | `form_codec_and_v2_contract` |
| `ui.test.ts:38` | No services or config, timeout, signal, required freeform | `registers_portable_sequential_tool`, `generic_ui_results` |
| `ui.test.ts:62` | Wizard modes and stable options, comment, freeform, skip | `form_codec_and_v2_contract`, `generic_ui_results` |
| `ui.test.ts:100` | Choice-only forms without defaults | `form_codec_and_v2_contract`, `generic_ui_results` |
| `ui.test.ts:112` | Invalid generic answers and text length | `generic_ui_results`, `live_node_oracle_and_large_forms` |
| `ui.test.ts:134` | Invalid single selection and disabled comment | `generic_ui_results` |
| `ui.test.ts:141` | Empty inactive fields, all skipped and conflicting values | `generic_ui_results` |
| `ui.test.ts:153` | Deferred identity | `generic_ui_results` |
| `ui.test.ts:158` | All six cancellation reasons | `generic_ui_results` |
| `ui.test.ts:168` | Cancel action and malformed envelopes | `generic_ui_results` |
| `ui.test.ts:182` | Abort before and during the UI request | `generic_ui_results` |
| `ui.test.ts:198` | Long display content, literal Markdown and control characters | `live_node_oracle_and_large_forms` |
| `ui.test.ts:212` | Large question and 100 options | `live_node_oracle_and_large_forms` |
| `ui.test.ts:221` | Oversized hint rejected before delivery | `live_node_oracle_and_large_forms` |
| `package.test.ts:8` | Portable root, package name and license | `registers_portable_sequential_tool`, `package_and_data_entry`. npm publish settings and version pins do not apply to a private Cargo crate. |
| `package.test.ts:30` | Public data entry and hint | `package_and_data_entry`, `form_codec_and_v2_contract`, `options_and_request_normalization` |
| `package.test.ts:38` | License and provenance | `package_and_data_entry` compares `LICENSE` and `NOTICE` with the originals. |

## Host contract limits

- `RequestOptions::timeout_ms` is `Option<u64>`. The normalized request retains the original number. The default UI adapter truncates fractional milliseconds and saturates above `u64::MAX`. Forwarding every TypeScript timeout unchanged needs a number-valued field in `felan-extension`.
- `ExtensionUi` takes a typed `UiForm`. Its JSON fields can serialize in a different order than the TypeScript object. The raw form and codec functions retain the compared bytes. Unknown UI result states and cancellation reason variants fail at Rust deserialization rather than inside the TypeScript switch.
- Cancellation drops a pending Rust host future. An ignored JavaScript promise can continue after the tool returns. The external host must use the supplied signal to stop detached work.
- Inputs to tool execution follow the argument schema after option preparation. The port does not implement JavaScript coercion of arbitrary schema-invalid fields or values that `serde_json::Value` cannot represent. Case-insensitive matching assumes the reference Node process uses default Unicode lowercasing rather than locale-specific casing rules.
- The original validates cancellation reasons after `String(reason)` but returns the uncoerced reason. The port keeps this behavior for single-element JSON arrays, including nested arrays. A differential case covers `['abort']`.
