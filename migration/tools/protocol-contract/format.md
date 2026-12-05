# Session protocol v1

`schema/<ExportName>.json` contains the JSON Schema from each TypeBox export. Of the 135 export names ending in `Schema`, only `parseSchema` is skipped. It is a function and has its own cases. `schema/operations.json` maps each operation name to its `catalog` entry, `params` schema and `result` schema. `constants.json` contains the other data exports, including the three operation tables. The JSON preserves the `x-maxBytes`, `x-maxEncodedBytes` and `x-jsonValue` keywords. A generic JSON Schema validator alone does not enforce the protocol's byte limits, normalization or cross-field checks.

## Run the reference

From the repository root with Node.js 22.23.4, installed workspace dependencies and an existing `packages/session-protocol/dist/index.js`:

```sh
node migration/tools/protocol-contract/export.mjs
node migration/tools/protocol-contract/check-ts.mjs
```

The exporter runs every `packages/session-protocol/test/*.test.ts` file, including the opt-in performance tests. The standalone browser smoke page and timing script are not Vitest suites. Its Vite plugin wraps the test imports of the package entry without changing the tests or the package. Calls made inside the implementation are not separate test inputs. Capture uses a fixed Date, and records performance test inputs outside their timed loops. No performance measurements enter the contract. The exporter checks replay against each captured outcome before it adds derived cases. It does not start a client or daemon.

## Read a case

Each line of `cases/<fn>.jsonl` is one independent invocation. `fn` is the export name. `args` holds the arguments in order. `expect` holds either `{"ok":true,"value":...}` or `{"ok":false,"error":{"name":...,"code":...,"message":...}}`. An error without a code has an encoded undefined code. Compare the returned data, including JSON property order, or the three error fields. Schema factory results contain their public JSON Schema, not TypeBox's non-enumerable metadata. A `ProtocolValidationError` constructor result contains the same three observable error fields. Nothing compares stacks or memory addresses.

For `JsonLineDecoder`, construct one decoder per line. Each entry in `args` is `["push",bytes]` or `["finish"]`. The outer `expect.value` holds one success or error in the same order. Continue after a failed step, since later calls must observe the decoder's closed state. A push returns an array of frames. Replay may overwrite its input buffer immediately after the call, as the fragmentation test does. A successful finish returns undefined.

The ID contains the function, source and the first 20 hex digits of SHA-256 over the UTF-8 bytes of `JSON.stringify(args)` in its encoded form. `suite` identifies the test file. `operation` and `example` add inputs not already in the suite. `derived` identifies a mutation and the source input's hash. Identical argument lists appear only once per function. Each accepted source input supplies one mutation per applicable category and a pair per distinct text limit found in its fields. These probe omissions, type changes, unknown discriminator values and fields, UTF-8 text limits, depths 32 and 33, malformed UTF-16, UUID letter case and protocol versions. A mutation need not fail. For example, a parser may strip an unknown field. Each of the 55 operations has an accepted and a rejected input for each envelope parser and the result parser.

## Decode values

Plain JSON denotes itself. An object whose only key is `$felan` contains a tagged array. The first entry names its encoding. The remaining entries are arguments:

| Tag | Arguments and decoded value |
| --- | --- |
| `schema` | The name of a schema export or `OperationSchemas.<op>` or `ResultSchemas.<op>`. Names beginning with `test.` refer to the suite's locally constructed schemas in `test-schemas.json`. |
| `undefined` | The JavaScript undefined value. An absent argument is still absent. |
| `bytes` | Base64 for a Uint8Array, whether an argument or a result. |
| `utf16le` | Base64 for literal UTF-16LE code units. Do not repair unpaired surrogates. |
| `repeat` | An encoded string and an integer repetition count. Concatenate the decoded string that many times. |
| `deflate-bytes`, `deflate-utf16le` | Base64 followed by raw DEFLATE decompression, RFC 1951. Interpret the result as bytes or UTF-16LE code units, respectively. |
| `deflate-array` | Base64 and raw DEFLATE contain the UTF-8 JSON text of an encoded array. Parse and decode that array. |
| `number` | `-0`, `Infinity`, `-Infinity` or `NaN`. |
| `bigint`, `date` | A decimal integer string, or the epoch milliseconds of a Date object. Neither is a JSON number input. |
| `function`, `hole` | A non-JSON callable, or an absent array element that still counts toward its length. |
| `ancestor` | A positive distance to a containing object or array. One means the current container. Used to represent cycles, not copied subtrees. |
| `object` | A prototype and a list of own descriptors in key order. `plain` means the standard object prototype, null means no prototype, and an encoded object means a custom prototype. Each descriptor is `[encodedKey,encodedValue,enumerable]`. This also escapes literal `$felan` keys. |
| `getter`, `key-hook` | Descriptor values inside `object`. A getter must not be read. The non-enumerable `toJSON` test hook returns an object with the containing property's `key`. Do not execute arbitrary fixture code. |

Expand compression before comparing values. Most cases contain only wire data. Cases with accessors, cycles, functions or malformed UTF-16 describe the behavior at the JavaScript API boundary, before a value can appear on the wire.
