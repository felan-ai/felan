# Felan voice protocol

`@felan-ai/voice-protocol` defines the control socket between the voice engine and its front ends. It exports wire types, strict parsers, feature negotiation, JSON Schema and newline-delimited UTF-8 framing. It has no Node dependencies and does not depend on the session protocol. It does not own sockets, connection lifetime or audio.

## Handshake

The engine speaks first. Its greeting keeps the exact protocol 1 shape so existing Felan clients and the Mac app can read it:

```json
{"type":"hello","protocol":1,"build":"0.1.0+123-window"}
```

1. The engine sends `engineGreeting(build)`. The helper appends `-window` unless the build already ends with it. Protocol 2 front ends use `parseEngineGreeting`, which accepts any integer protocol and ignores extra greeting fields.
2. The front end answers with `clientHello(features)` for protocol 2, or `legacyClientHello(build?)` for protocol 1. The Mac app sends `{"type":"hello","protocol":1,"build":"felan-mac/1.2.3"}`. A legacy build is optional and has at most 256 UTF-16 code units.
3. The engine uses `parseClientHello`. For protocol 2 it replies with `engineHello({ version, build, features })`, then the initial status. `version` is the voice app package version, not the protocol package version. For protocol 1 it sends the initial status directly, without a second hello. For any other integer major it sends `mismatchFrame(VOICE_PROTOCOLS)`, then closes the connection.
4. A protocol 2 front end uses `parseEngineHello` to read the engine hello or mismatch. Both peers use `sharedFeatures` for subsequent commands and statuses.

The protocol 2 exchange after the greeting is:

```json
{"type":"hello","protocol":2,"features":["window","settings"]}
{"type":"hello","protocol":2,"version":"0.1.0","build":"0.1.0+123","features":["window","settings","language","updates"]}
```

Unknown feature names are ignored. Hello feature lists have at most 64 entries, each at most 64 UTF-16 code units. Engine hello versions and builds have at most 256 UTF-16 code units. Hello parsers reject extra fields except in the initial engine greeting and an unsupported client's hello.

For a protocol 1 engine, a front end calls `legacyFeatures(build?)`. It gets `settings`, `language` and `updates`, plus `window` only when the build ends with `-window`. An engine talking to a protocol 1 front end uses all `VOICE_FEATURES`.

## Features

`VOICE_FEATURES` lists features in canonical order. `sharedFeatures(a, b)` returns their intersection in that order, without duplicates.

| Feature | Allowed wire fields and commands |
| --- | --- |
| `window` | The `window` command. |
| `settings` | `status.settings`, `status.choices` and the `settings` command, including `key` in a settings update. |
| `language` | `settings.language`, `choices.languages` and `language` in a settings update. These also require `settings`. |
| `updates` | `settings.updates` and `updates` in a settings update. These also require `settings`. |

`statusFrame` validates the full status, then omits fields that the connection did not negotiate. Parsers reject unknown fields and fields outside the negotiated set. `commandFrame` rejects invalid commands and commands that require an unshared feature. Settings updates must contain at least one field. A `key` must be a well-formed string of at most 32 UTF-8 bytes. Null clears `voice` to the provider default or `language` to automatic.

`parseStatusFrame` fills missing `settings.updates` with `immediate` and missing `choices.languages` with `[]`. These defaults belong to the returned TypeScript value, not the wire frame. Pass that value through `statusFrame` before sending it again.

## Public API

All exports are available through the package root:

| Exports | Purpose |
| --- | --- |
| `VOICE_PROTOCOL`, `VOICE_PROTOCOLS` | Current wire major `2` and accepted engine majors `[1, 2]`. |
| `VOICE_FEATURES`, `VoiceFeature`, `sharedFeatures`, `legacyFeatures` | Feature names, intersection and legacy feature detection. |
| `engineGreeting`, `parseEngineGreeting` | Initial engine greeting. |
| `clientHello`, `legacyClientHello`, `parseClientHello` | Client negotiation and unsupported-major detection. |
| `engineHello`, `parseEngineHello`, `mismatchFrame` | Protocol 2 engine reply and mismatch. |
| `statusFrame`, `parseStatusFrame` | Status frame objects, validation, feature filtering and client defaults. |
| `commandFrame`, `parseCommandFrame` | Command frame objects and negotiated validation. |
| `MAX_VOICE_FRAME_BYTES`, `encodeVoiceFrame`, `VoiceFrameDecoder` | Byte limit, JSON encoding and incremental decoding. |
| `VOICE_PROTOCOL_SCHEMAS` | TypeBox JSON Schemas for the greeting, both client hellos, engine hello, mismatch, command frame and status frame. Command and status schemas include all features. |
| `VOICE_LANGUAGES`, `VoiceLanguage` | Supported pinned languages and their display labels. |
| `VoiceStatus`, `VoiceCommand`, `VoiceKeyAction`, `VoiceSettings`, `VoiceSettingsUpdate`, `VoiceChoices`, `VoiceCaption`, `VoiceSessionSummary`, `VoiceSessionState`, `VoiceUpdateDelivery` | Readonly wire contracts. |

Parsers return `undefined` for invalid input. Frame constructors throw for invalid input and return objects, not bytes. Call `encodeVoiceFrame` to serialize them. An unsupported client major returns `{ protocol, unsupported: true }`. A parsed mismatch returns `{ mismatch: true, supported }`.

Frames must be smaller than `MAX_VOICE_FRAME_BYTES`, or 256 KiB, excluding the newline. `encodeVoiceFrame` returns a `Uint8Array` with the trailing newline. `VoiceFrameDecoder.push(chunk)` returns all complete frames and keeps partial bytes across calls. It checks bytes before decoding, rejects invalid UTF-8, preserves a BOM so JSON parsing rejects it, and throws for invalid JSON or an oversized frame. Discard the decoder and close the connection after an error. The transport must handle an incomplete frame when the peer disconnects.

The build writes the same schemas to `@felan-ai/voice-protocol/schema.json` for Swift and other non-TypeScript front ends. Hello string schemas include `x-maxUtf16CodeUnits` because JSON Schema's `maxLength` does not express the legacy UTF-16 limit. The settings update `key` schema uses `x-maxBytes` for its UTF-8 byte limit. Other front ends must enforce these limits and reject malformed Unicode in `key`. Negotiated command and status parsers apply the feature table above in addition to the all-feature schemas.

## Versioning

Change the wire major only for a breaking wire change. Add a negotiated feature for an additive wire change. Keep the engine's first frame readable by protocol 1 clients until the Mac app uses protocol 2. Package versions follow SemVer. While the package is 0.x, a breaking wire or API change takes the next minor; compatible changes take a patch. The first npm publish requires the bootstrap procedure in `docs/maintainers/releasing.md` in the Felan repository.
