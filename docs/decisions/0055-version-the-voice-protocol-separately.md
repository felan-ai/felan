# ADR 0055: Version the voice protocol separately

> Status: Accepted
> Date: 2026-12-21
> Deciders: Felan maintainers
> Related: [ADR 0025](0025-separate-daemon-and-client-distributions.md), [ADR 0046](0046-attach-clients-to-compatible-daemon-builds.md), [ADR 0054](0054-run-felan-voice-as-its-own-background-client.md), [protocol plan](../research/felan-system-map.html#voice-versioning)

## Context

The voice hello has always used protocol 1. Front ends infer compatibility from
the build string and window support from its `-window` suffix. Status parsers
are strict. Every Felan rebuild replaces an idle engine.

The separately maintained Mac app has Swift wire types. It waits for the
engine's greeting and requires protocol 1.

## Decision

Create runtime-neutral `@felan-ai/voice-protocol` at 0.1.0 for wire types,
languages, framing, limits and parsers, with JSON Schema for non-TypeScript
front ends. It never depends on session-protocol.

Use wire major 2 with named features:

- `window` gates the `window` command.
- `settings` gates `status.settings`, `status.choices` and the `settings`
  command, including key updates.
- `language` gates `settings.language`, `choices.languages` and `language` in
  settings updates.
- `updates` gates `settings.updates` and `updates` in settings updates.

Preserve the engine-first handshake:

1. The engine sends the unchanged protocol 1 hello, including the `-window`
   build suffix and no extra fields.
2. The front end answers with a protocol 1 hello, optionally naming its build,
   or a protocol 2 hello listing features.
3. The engine answers protocol 2 with its hello, package version, build and
   features, then status. Protocol 1 gets full status directly.
4. An unknown integer major gets `mismatch` listing supported majors 1 and 2,
   then the engine closes.

Ignore unknown feature names and use only shared features for protocol 2.
The engine omits non-shared status fields per connection. Strict parsers reject
unknown or non-shared fields and commands. The build decides replacement,
never negotiated features. A client replaces an idle engine if the installed
version is newer or the versions match and the build timestamps differ. A client
keeps a newer engine and never interrupts a call. Protocol 1 engines count as
older and retain the `-window` convention.

Follow the repository's 0.x SemVer rules. Compatible changes take a patch;
breaking API or wire changes take the next minor. Breaking wire changes also
increment the wire major. Additive capabilities get feature names.

Session-protocol 0.6.0 removes `VoiceConfigSchema`, `VoiceConfig`,
`VOICE_LANGUAGES`, `VoiceLanguage`, the `voice` config key and typed connect
fields. A bounded `session` object replaces those connect fields under ADR 0054.
`host.voice.models` and `host.voice.route` stay unchanged. The session wire
version remains 1, independent of voice.

## Alternatives considered

- Keep build-string checks. They cannot negotiate fields or commands.
- Put the major in the socket path. The old engine keeps reacting to the key
  until its idle exit.
- Send a protocol 2 greeting first. The Mac app would reject it before replying.

## Consequences

- The Mac app works over protocol 1 until it adopts protocol 2. The greeting
  can then change. Protocol 2 clients accept any hello with an integer protocol
  as the greeting, not as proof of compatibility.
- A pre-protocol-2 engine closes the connection after a protocol 2 client hello.
  The new front end reconnects over protocol 1 and stops it when idle, but keeps
  an active call. The release after this one deletes that migration path.
- Exact pins make session-protocol releases require voice-app and Felan
  releases, without changing the voice wire.
- A voice setting change releases voice-protocol, voice-app and Felan instead
  of eight packages. Provider session-body changes need only voice-app and Felan.
