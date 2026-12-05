# Felan session protocol v1

Use `JsonLineDecoder::push` to consume UTF-8 bytes and `finish` to check the final frame boundary. A decoding error closes that decoder. Pass each decoded object to `parse_client_envelope` or `parse_server_envelope`. An accepted response needs the outstanding request's `Operation` to select its result grammar.

The crate-level parsers return serde types. They check the wire grammar and cross-field rules before constructing those types. Direct serde deserialization is not a substitute for these checks. Use `Operation::ALL` to enumerate the catalog and `operation_definition` to look up scope, mutation and storage. `parse_operation_result::<literal::Attach>` returns `AttachResult`.

Use the parsers in `wire` when normalized JSON must retain the sender's property order. Serde structs write fields in declaration order. Unknown session changes retain their ordered properties. `to_string`, `serialize` and `encode_frame` write JavaScript number spellings and object key order through `felan-json`.

The library reads no files. The schema definitions in `src/wire/schema/definitions.rs` share child nodes. `Schema` handles the keywords and patterns used by v1. It is not a general TypeBox or JSON Schema compiler. The crate has no runtime dependency on Node.js or on the contract directory.

## Conformance

`cargo test -p felan-protocol --test contract -- --nocapture` reads each file in [the v1 corpus](../../contract/protocol-v1/README.md). It checks normalized key order and all three error fields. It also checks that the serde models preserve the normalized values for successful parses. `tests/framing.rs` checks additional malformed JSON frames against results recorded from the TypeScript decoder.

The 58 functions have Rust counterparts. Of 21,510 cases, 19,726 ran and passed. The runner skipped 1,784 cases whose arguments have no Rust string or parsed JSON representation. It counts the first unrepresentable argument tag in each skipped case. It does not skip a failed assertion. An explicit `undefined` in an optional argument slot maps to `None`. A present object property with value `undefined` cannot be represented in a JSON object.

Malformed in-memory UTF-16 strings differ from JSON text containing surrogate escapes. The decoder tests execute the latter, as well as numbers such as `1e400`. It checks JSON syntax before reporting protocol validation errors. The test target alone uses base64 and DEFLATE to expand recorded arguments and results.

| Function | Cases | Passed | Skipped by tag |
| --- | ---: | ---: | --- |
| `JsonLineDecoder` | 441 | 441 | None |
| `ProtocolValidationError` | 6 | 4 | `utf16le`: 2 |
| `assertJson` | 48 | 22 | `ancestor`: 1, `date`: 1, `function`: 1, `getter`: 1, `number:nonfinite`: 2, `object:prototype`: 1, `undefined`: 1, `utf16le`: 18 |
| `canonicalRequestPayload` | 169 | 143 | `getter`: 12, `utf16le`: 14 |
| `classifyRevision` | 9 | 9 | None |
| `classifyTextDelta` | 13,171 | 12,157 | `utf16le`: 1014 |
| `codePointLength` | 13 | 5 | `deflate-utf16le`: 4, `utf16le`: 4 |
| `compareRequestPayload` | 58 | 53 | `utf16le`: 5 |
| `encodeFrame` | 43 | 32 | `date`: 1, `number:nonfinite`: 1, `undefined`: 1, `utf16le`: 8 |
| `enumOf` | 8 | 7 | `utf16le`: 1 |
| `isPublishedChangeType` | 4 | 3 | `utf16le`: 1 |
| `parseActiveMessageDisplay` | 14 | 13 | `utf16le`: 1 |
| `parseClientEnvelope` | 1,273 | 1,161 | `getter`: 12, `undefined`: 1, `utf16le`: 99 |
| `parseControlRequest` | 126 | 117 | `utf16le`: 9 |
| `parseControlResponse` | 150 | 139 | `utf16le`: 11 |
| `parseHostPairingError` | 50 | 48 | `utf16le`: 2 |
| `parseHostPairingPollRequest` | 8 | 7 | `utf16le`: 1 |
| `parseHostPairingPollResponse` | 12 | 11 | `utf16le`: 1 |
| `parseHostPairingStartRequest` | 12 | 11 | `utf16le`: 1 |
| `parseHostPairingStartResponse` | 19 | 18 | `utf16le`: 1 |
| `parseHostRegistration` | 94 | 85 | `utf16le`: 9 |
| `parseHostTokenClaims` | 28 | 26 | `utf16le`: 2 |
| `parseHostTokenRequest` | 12 | 11 | `utf16le`: 1 |
| `parseHostTokenResponse` | 26 | 24 | `utf16le`: 2 |
| `parseInteraction` | 336 | 301 | `utf16le`: 35 |
| `parseMessageDisplay` | 19 | 17 | `number:nonfinite`: 1, `utf16le`: 1 |
| `parseOperationResult` | 832 | 772 | `utf16le`: 60 |
| `parsePresentation` | 93 | 84 | `utf16le`: 9 |
| `parsePublishedEvent` | 110 | 102 | `utf16le`: 8 |
| `parsePublishedSession` | 394 | 372 | `utf16le`: 22 |
| `parsePublishedTaskDetails` | 265 | 242 | `utf16le`: 23 |
| `parseRealtimeNotification` | 49 | 43 | `utf16le`: 6 |
| `parseRemoteCommand` | 137 | 124 | `undefined`: 1, `utf16le`: 12 |
| `parseRemoteCommandOutcome` | 25 | 23 | `utf16le`: 2 |
| `parseRemoteConfigureParams` | 116 | 104 | `utf16le`: 12 |
| `parseRemoteStatus` | 202 | 184 | `utf16le`: 18 |
| `parseSchema` | 527 | 471 | `hole`: 1, `key-hook`: 2, `number:nonfinite`: 2, `undefined`: 1, `utf16le`: 50 |
| `parseServerEnvelope` | 1,410 | 1,304 | `utf16le`: 106 |
| `parseSessionEvent` | 225 | 189 | `undefined`: 16, `utf16le`: 20 |
| `parseSessionSnapshot` | 129 | 121 | `utf16le`: 8 |
| `parseStoredEventRow` | 164 | 148 | `utf16le`: 16 |
| `parseStoredRequestRecord` | 38 | 35 | `utf16le`: 3 |
| `parseUiForm` | 115 | 98 | `ancestor`: 1, `bigint`: 1, `date`: 1, `function`: 1, `number:nonfinite`: 2, `undefined`: 2, `utf16le`: 9 |
| `parseUiPresentation` | 186 | 139 | `ancestor`: 4, `bigint`: 4, `date`: 4, `function`: 4, `number:nonfinite`: 9, `undefined`: 8, `utf16le`: 14 |
| `readMessageDisplay` | 17 | 14 | `getter`: 1, `utf16le`: 2 |
| `requestRetainUntil` | 4 | 3 | `utf16le`: 1 |
| `requestTimestamp` | 5 | 4 | `utf16le`: 1 |
| `stopReasonOf` | 4 | 3 | `utf16le`: 1 |
| `text` | 4 | 4 | None |
| `trimSnapshotLists` | 21 | 20 | `utf16le`: 1 |
| `unboundedText` | 3 | 3 | None |
| `utf8Bytes` | 22 | 14 | `deflate-utf16le`: 4, `utf16le`: 4 |
| `validateBase64` | 57 | 53 | `utf16le`: 4 |
| `validateInteractionAnswer` | 106 | 96 | `utf16le`: 10 |
| `validatePrompt` | 9 | 8 | `utf16le`: 1 |
| `validateUiAction` | 31 | 29 | `utf16le`: 2 |
| `validateUiFormAnswer` | 56 | 51 | `utf16le`: 5 |
| `validateUiMarkdown` | 5 | 4 | `utf16le`: 1 |

| Skip tag | Cases |
| --- | ---: |
| `ancestor` | 6 |
| `bigint` | 5 |
| `date` | 7 |
| `deflate-utf16le` | 8 |
| `function` | 6 |
| `getter` | 26 |
| `hole` | 1 |
| `key-hook` | 2 |
| `number:nonfinite` | 17 |
| `object:prototype` | 1 |
| `undefined` | 31 |
| `utf16le` | 1,674 |
