# ADR 0054: Run Felan Voice as its own background client

> Status: Accepted
> Date: 2026-12-21
> Deciders: Felan maintainers
> Related: [ADR 0022](0022-shared-daemon-launch-environment-and-explicit-lifetime.md), [ADR 0025](0025-separate-daemon-and-client-distributions.md), [ADR 0030](0030-launch-daemon-replacements-from-clients.md), [ADR 0046](0046-attach-clients-to-compatible-daemon-builds.md), [ADR 0048](0048-authenticate-windows-daemon-ipc-with-a-private-secret.md), [ADR 0055](0055-version-the-voice-protocol-separately.md), [step 1 plan](../research/felan-system-map.html#voice-detail)

## Context

Felan ships the voice engine as `felan voice --background`. After five idle
minutes without a front end, it exits and loses the conversation. The session
daemon has no idle exit under ADR 0022.

The session daemon stores voice settings in global config. The session protocol
types settings and call fields. Releases 0.5.1 through 0.5.3 changed only voice,
but each released eight packages.

## Decision

Create `apps/voice`, published as `@felan-ai/voice-app` at 0.1.0. It owns the call
engine, session tools, provider session body, settings, control server, lock and
`logs/voice.log`. A test keeps `engine/` and `sessions/` free of Node code for
browser use in step 4. Internally, sessions have a host and session ID, with
this machine as the only host.

Start through `@felan-ai/felan/voice-host`, like `daemon-host`. Felan supplies an
attach-only session client and legacy settings reader. `SessionClient` stays in
Felan. Felan pins the voice app exactly for one installation under ADR 0025.

Spawn detached with a readiness pipe on fd 3. Keep the control lock and run
until explicitly stopped, ending any call first. Front ends start the session
daemon; the voice app only attaches and reconnects. Without the daemon, report
"Waiting for the session daemon." and prevent calls. Automatically replace a
different voice build only when no call runs.

Add `felan voice status|start|stop|restart|logs|foreground`. Status and logs
start nothing. Restart waits for a call to end unless `--force` applies. Keep
the terminal front end, `--call` and `--focus`. Retain `--background` as quiet
`start` for the Mac app.

Store settings in owner-only `<agentDir>/voice/settings.json`. When it is
missing, copy valid settings once through the host's direct read of the legacy
`voice` value in Felan's global settings file. Leave that file unchanged.
Front ends, including `/voice setup`, use the voice protocol for settings.

Tokens and the broker stay in the session daemon. `host.voice.connect` carries
one JSON `session` object built by the voice app, at most 64 KiB encoded. The broker
retains the URL, headers, token, account ID and model, and rejects a top-level
`session.model`.

## Alternatives considered

- Keep the idle exit. Breaks still discard the conversation.
- Use a self-contained voice app. First move `SessionClient` out of Felan.
- Keep settings in daemon config. Settings still release the session stack.
- Keep typed connect fields. Call changes still release the session stack.
- Let the voice app launch the session daemon. It needs Felan's host composition and
  launch environment under ADR 0030.
- Install the voice app separately. This needs another upgrade path.

## Consequences

- Idle breaks preserve the in-memory conversation, but process restarts do not.
- A process with Accessibility access runs longer. The key monitor still arms
  only while a front end reports focus. The helper opens audio devices only for
  a call or push-to-talk.
- Conversation, announcement and turn caps bound retained history. Measuring
  memory over days of uptime remains follow-up work.
- Exact pins still link package releases.
- Voice settings no longer travel through the session daemon's config.
- The Windows voice pipe still lacks authentication, unlike the session daemon
  pipe in ADR 0048. This risk remains unchanged.
