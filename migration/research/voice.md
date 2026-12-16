# Felan Voice inventory and Rust design

## Scope and evidence

This is a source review and a proposed design, not an implementation or a live-service verification. The reference is commit `4706dedd`, not the moving `main` branch. Earlier Voice commits named by the assignment are historical context, not alternate expected behavior. All original-source references below mean that commit. `V/` means `apps/felan/src/voice/`, `H/` means `packages/voice/`, and `T/` means `apps/felan/test/voice/`. `R/` identifies a file read in this Rust worktree. A table row's source path and inclusive line range are also its evidence citation. Proposed Rust paths do not claim that those modules exist.

The worktree is `<worktree>`, branch `feat/rust-port`. Its HEAD was `ce367bdd` at the final source-presence check. Other sessions are changing this worktree. This review does not modify or take ownership of their changes. The requested `migration/research/main-sync3-felan.md` was absent both on disk and in the inspected HEAD tree. The protocol section below therefore names only Voice's requirements and inspected gaps. It does not reconstruct that missing note.

The constraints are binding. Keep one shipped `felan` executable, use adapter crates below application composition, keep expected results recorded from the original, preserve compared JSON formatting and string units, and allow no unapproved unsafe code or non-system dynamic libraries. See `R/crates/AGENTS.md:3-22`, `R/migration/AGENTS.md:9-15,24-38`, `R/migration/RULES.md:5-13`, `R/docs/rust/DECISIONS.md:125-129,149-153,186-203`, and `R/docs/rust/GLOSSARY.md:7-35`. ADR-044 also requires `felan-tls` for HTTP and WebSocket clients, and ADR-045 makes pooled HTTP clients runtime-local. See `R/crates/AGENTS.md:17-18` and `R/docs/rust/DECISIONS.md:266-274`.

Only this note was written. No package installation, build, daemon, client, original recorder, comparison, or network request ran. In particular, crate downloads, repository activity, actual linkage, audio quality, credentials, and OS permissions remain unverified.

## What the user does

### Starting, talking and stopping

The documented setup is `/login` with OpenAI Codex, then `/voice setup` if the user wants to change the model, voice, language, update timing or standalone shortcut. Setup does not collect an API key. The only implemented speech catalog entry is `openai-codex/gpt-live-1.1-codex`, labelled `GPT-Live`, billed to the plan. Availability checks subscription use, not a live speech handshake. See `docs/user-guide/commands-and-shortcuts.md:50-69`, `apps/felan/src/tui/voice.ts:95-150`, and `apps/felan/src/providers/host-voice.ts:6-35`.

- `felan voice` opens the standalone alternate-screen client. Its flags are `--background`, `--call`, `--focus <session-id>` and the supported but help-omitted absolute `--daemon-runtime <dir>`. Duplicate or unknown flags fail. `--background` has no voice screen. `--call` starts a call and `--focus` selects a session. An already-running engine plus `--background` returns before applying those other flags. See `apps/felan/src/cli-main.ts:106-125` and `V/main.ts:59-115`.
- `/voice` in the session TUI starts a call focused on its attached session. `/voice stop` ends the call without stopping the session's work. It connects without launching an engine if none exists. Closing the TUI closes its control connection, not the background voice engine. See `apps/felan/src/tui/voice.ts:64-93,171-201`, `apps/felan/src/tui/run.ts:90-92,240`, and `docs/user-guide/commands-and-shortcuts.md:57-58`.
- Standalone defaults are right Option on macOS and `F8` elsewhere. Hold to talk and release to close input, or double-tap to toggle a call. A short physical press is below 250 ms. A second matching gesture at or before 400 ms can toggle a call. Repeated down events do not start extra gestures. Without release reporting, terminal keys send `tap`, which latches push-to-talk until the next tap. The native right Option monitor is separate from terminal key parsing. See `V/contracts.ts:188-219`, `V/engine/gesture.ts:3-50`, and `V/terminal/index.ts:34-58`.
- `q`, Escape and Ctrl+C leave the standalone screen. If that foreground process owns the engine, it also closes the engine. If it attached to another engine, it closes only its connection. SIGINT and SIGTERM stop the owning runner. An unattended background owner exits after five uninterrupted minutes with phase `off` and no handshaken control clients. A call ending is distinct from an engine exiting. See `V/terminal/index.ts:34-58,84-99` and `V/main.ts:46-55,106-147,162-190`.

The screen reports connecting, listening, speaking and off, shows mute and call state, model/provider and audio destination, focused and waiting/working/idle sessions, recent user/Felan/action captions, notices and errors. It prioritizes waiting sessions. Examples are `Voice ready`, `Listening`, `In a call · listening`, `Felan is speaking`, and `No sessions yet.` This is a line-based Pi TUI view, not a waveform or an audio-level display. See `V/terminal/view.ts:6-143` and `V/contracts.ts:223-249`.

Released push-to-talk retains the muted connection for 60 seconds; pending delegation work postpones warm expiry. A call has no equivalent warm idle timeout. Engine connection attempts have a 45-second deadline, startup session context waits at most five seconds, and a completed user turn can hold announcements for a five-second reply fallback. A connection failure ends the attempt; the user can start another one, rather than the engine silently reconnecting speech. See `V/engine/index.ts:34-37,317,358-359,373-385,425-443,501-507,649-683`.

Right Option is armed only while a standalone voice terminal reports focus. The server combines focus across control connections. macOS Accessibility is needed for the global event tap; the documentation tells the user to grant the terminal app access. Terminal focus uses `ESC[?1004h` and `ESC[?1004l`, with `ESC[I` and `ESC[O` reports intercepted before Pi consumes them. tmux needs `set -g focus-events on`. Kitty key reporting supports releases; legacy terminals use taps. Other dictation applications lose that key only on a best-effort basis. See `V/terminal-focus.ts:3-24`, `V/terminal/index.ts:34-99`, `V/control/server.ts:58-107`, `H/native/src/keys/macos.rs:131-245`, and `docs/user-guide/local-cli.md:470-478`.

### What it says about sessions

The call is not a Felan coding session. GPT-Live handles conversation and delegates requests about work to a client-side session router. The instructions tell it to use first-person, brief speech, not read code, paths, IDs or reasoning, and not claim a result before one arrives. Greetings can receive a direct answer. These are model instructions, not proof that the service always follows them. See `V/engine/instructions.ts:10-24`.

Each new connection gets a bounded session overview, the focused session's latest user request and assistant answer if readable, prior spoken conversation as initial messages, and earlier actions/updates as labelled background data. Conversation survives call disconnects and push-to-talk reuse while the engine process lives, but not process exit. The engine retains at most 80 conversation entries with text truncated to 1,000 JavaScript UTF-16 code units; the screen retains 40 captions with 2,000-code-unit text. Initial speech history uses at most the last 40 spoken entries, each at most 2,048 UTF-8 bytes, and removes trailing unanswered user entries. See `V/engine/conversation.ts:7-23`, `V/engine/captions.ts:4-7,22-57,74-77`, and `V/engine/instructions.ts:62-101`.

Session tools list/read/create/focus sessions, send a prompt or steer/follow-up, read/answer questions, cancel an explicitly named run and change a session's model. Idle sends use `prompt`; active or waiting sends use `steer` by default, or explicit `follow_up`. Session creation chooses an explicit absolute cwd, then the focused session's cwd, then the voice process cwd. Reads exclude tools and code excerpts. Session listing excludes children. See `V/sessions/tools.ts:31-41,153-190,218-278,295-303`, `V/sessions/client.ts:46-60`, and `V/sessions/text.ts:5-28`.

Messages sent by voice append a visible `<voice_call>` note. It warns about transcription errors, asks for a one- or two-sentence spoken opening and includes up to six recent spoken lines, each excerpted to 300 code units and together at most 1,500 bytes. Full framing repeats after 30 minutes per target session, measured only after an accepted send. See `V/sessions/voice-request.ts:4-19` and `V/sessions/tools.ts:206-209,249-252,271-278`.

The watcher polls every 2,500 ms, reads two pages of up to 50 top-level sessions, and holds at most eight owned attachments. It observes run transitions, new questions and assistant messages ending in `toolUse`. It does not announce pre-existing questions or replay every historical finished run on startup. It keeps a settled snapshot long enough to read a just-finished run, excludes the old assistant answer, and distinguishes interruptions, errors and length limits from success. See `V/sessions/index.ts:17-22,51-75`, `V/sessions/client.ts:46-85`, and `V/sessions/watcher.ts:44-57,60-146`.

Results of work started by voice and new blocking questions are speakable. Other runs are silent commentary. Progress for a voice-started run stays attached to its delegation as silent commentary. Updates use `[Felan update, not the user]`, quote session data, deduplicate deliveries, and wait until neither user speech, held input, provider speech/playback, delegation work nor the reply wait is active. `after-you-speak` additionally requires a later completed user turn. Pending announcements survive call closure within the same engine and can play next time; this is not durable delivery across process restarts. See `V/engine/instructions.ts:5-7,26-57`, `V/engine/index.ts:589-646,653-697`, and `docs/user-guide/commands-and-shortcuts.md:78-99`.

The engine declines a delegation received without evidence of user speech since the last update, and treats update text as data. This reduces update-triggered actions but is not a general speech-authentication mechanism. See `V/engine/index.ts:525-584,611,639` and `V/engine/delegation.ts:51-60`.

### Answering a question

Voice advertises only `select`, `confirm`, `input` and `form`. It does not advertise editor, tool-approval or dependency interaction kinds. The question must be pending or deferred in that session, not host-scoped, and not `local-console`. Unsupported forms and multiple simultaneously pending interactions require Felan. An `ask_user` wizard is one form interaction with several numbered questions. Voice exposes at most 20 numbered options per question and reports how many remain in Felan. See `V/sessions/index.ts:7-8`, `V/sessions/client.ts:33-35`, `V/sessions/questions.ts:15-35`, and `V/sessions/tools.ts:280-293`.

`read_question` returns numbered choices. `answer_question` accepts up to four entries, each a question number plus unique option numbers or text, never both. It validates question numbers, available options, single/multiple choice and freeform permission, maps selections back to choice IDs or ask-user option titles, and encodes unmentioned wizard questions as skipped. Confirmation text accepts the explicit English yes/no variants implemented in the code. Model language selection does not change this parser. See `V/sessions/tools.ts:19-24,43-79,94-137`.

The router instructions require a read before answering, explicit user intent, readback, and no destructive confirmations. The code only rejects a changed question if it has a prior read recorded; it does not require that a read occurred. The broad ordinary `confirm` kind also does not itself classify destructive intent. Do not describe the prompt policy as an authorization guarantee. Preserve the current behavior in recordings, then propose any stricter gate as a separate original bug fix under ADR-021. See `V/engine/instructions.ts:14-24` and `V/sessions/tools.ts:119-124,280-293`.

## Process model

1. A foreground `felan voice` process can own the voice engine, or attach to an existing owner through local control IPC. A TUI launches a detached `felan voice --background` owner when needed. See `V/main.ts:86-139` and `V/control/ensure.ts:17-73`.
2. The engine process owns conversation, session tools/watcher, gestures, announcements and the session-protocol client. It creates a native audio-helper child for a call and a separate `keys` helper for macOS right Option. See `V/main.ts:59-96`, `V/engine/index.ts:216-238,329-411`, `H/src/index.ts:76-81`, and `H/src/key-monitor.ts:32-36`.
3. The native audio process captures the microphone, processes/encodes audio, maintains WebRTC, receives/decodes audio and plays the speaker. It talks directly to OpenAI using SDP-negotiated media and the `oai-events` data channel, not through either local IPC socket. See `H/native/src/peer.rs:43-103` and `H/native/src/media.rs:86-166,187-291`.
4. The voice engine asks the Felan daemon to negotiate the authenticated speech call and run the text router. Here the voice broker means `connect`/`route` RPC plus the host Voice implementation, not the daemon's interaction-arbitration broker. The Codex credential stays in the daemon-side host provider. See `V/broker.ts:6-18`, `V/contracts.ts:124-127`, and `apps/felan/src/providers/host-voice.ts:19-114`.
5. The TUI runs a control client and setup UI, not the speech engine or device callbacks. The daemon sees an ordinary headless session client with four interaction kinds, attachments and `host.voice.*` requests, not microphone samples or a new client kind named voice. See `apps/felan/src/tui/voice.ts:64-93,171-201`, `V/main.ts:59-76`, and `V/sessions/index.ts:7-8`.

## External interfaces

### Speech signaling and routing

The implemented speech service is GPT-Live through the Codex subscription. It is not OpenAI's API-key Realtime WebSocket API. Other model/provider ideas in design material are not implemented catalog entries. See `apps/felan/src/providers/host-voice.ts:6-35,65-75`.

| Interface | Exact behavior and source |
| --- | --- |
| Call URL | `POST https://chatgpt.com/backend-api/codex/realtime/calls?intent=quicksilver&architecture=avas`. A daemon-resolved `auth.baseUrl` can replace the base after trailing-slash removal. Redirects are manual. `apps/felan/src/providers/host-voice.ts:8,53-76`. |
| Authentication | `models.getAuth('openai-codex', { signal })` supplies `auth.apiKey`, optional headers and base URL. Trim the token, decode its JWT-shaped payload, read `https://api.openai.com/auth.chatgpt_account_id`, and reject an absent account ID. Forward non-null provider headers, then overwrite `authorization: Bearer <token>`, `chatgpt-account-id`, `originator: felan`, `openai-alpha: quicksilver=v2`, and `content-type: application/json`. No voice-specific API-key environment variable exists in these sources. The credential storage filename is delegated to ModelRuntime/login and is not read by Voice. `apps/felan/src/providers/host-voice.ts:42-65,219-228`. |
| Request body | `{sdp: offer, session: {model: 'gpt-live-1.1-codex', instructions, audio?: {output: {voice}}, initial_items?: [...], delegation: {type: 'client', ack_filler: true}}}`. An initial item is `type: 'message'`, `role: 'user'|'assistant'`, and a single `input_text` or `output_text` content item. `apps/felan/src/providers/host-voice.ts:67-75`. |
| Answer | HTTP 201 only, streamed strict UTF-8 SDP of at most 65,536 bytes, beginning `v=0`, with no token echo. Reject oversized advertised or actual length, cancel the reader, and return only `{answer}` over session protocol. The whole credential lookup/request/read has a default 20,000 ms deadline. `apps/felan/src/providers/host-voice.ts:37-40,79-92,192-216`. |
| Safe failures | Preserve `Your Codex login expired. Run /login.`, `GPT-Live access was denied (HTTP 403).`, `GPT-Live is rate limited. Try again shortly.`, generic HTTP status failures, cancellation, timeout and invalid-answer errors. Do not forward provider response bodies or credentials. `apps/felan/src/providers/host-voice.ts:9-12,39-40,77-92`. |
| Router | A text completion through `ModelRuntime.completeSimple`, not another speech connection. Prefer `gpt-6.1-sol`, `gpt-6.2-sol`, then `gpt-6-sol` in `openai-codex`; otherwise the first `^gpt-\d` model without `codex|mini|nano`. Use low reasoning, 1,024 max tokens and a 45-second deadline. Voice does not fix a separate router HTTP URL; the selected model adapter owns that endpoint. Do not invent one from the speech URL. `apps/felan/src/providers/host-voice.ts:17,94-114`. |
| Router replay | User/assistant messages, function calls and paired results become model context. Strip Pi call-ID suffixes, derive collision-safe SHA-256 IDs when needed, reject orphan/duplicate outstanding results, parse invalid argument JSON as an empty object, omit thinking, and return at most 16 message/function-call items. `apps/felan/src/providers/host-voice.ts:119-189`. |

The broker RPC cancellation only races the waiting client promise against abort. It does not send a separate RPC cancellation command. Do not retry an uncertain mutating session action. See `V/broker.ts:8-32`, `V/engine/delegation.ts:145-169`, and `V/engine/instructions.ts:22`.

### WebRTC media and provider events

The helper opens device streams before creating the peer, binds IPv4 UDP `0.0.0.0:0`, uses default interceptors, registers Opus and creates the `oai-events` data channel with default options. The source supplies no explicit STUN/TURN server. Offer creation waits at most three seconds for ICE gathering and returns one complete SDP offer. There is no trickle-ICE helper command. Remote destinations and ports come from the answer, not a fixed HTTPS media endpoint. `apply_answer` applies that SDP; data-channel opening reports `connected` and enables sending. See `H/native/src/peer.rs:20,43-103,153-185`, `H/native/src/peer_events.rs:68-112`, and `H/native/src/encoder.rs:141-150`.

Opus advertises 48 kHz, two SDP channels, payload type 111 and `minptime=10;useinbandfec=1`. Actual capture encoding is mono VoIP, 960 samples per 20 ms packet. Sends obtain the negotiated payload type and use a random SSRC. Receive decodes stereo, averages to mono, reorders packets, uses FEC or PLC for gaps and resamples for the output device. Playout follows decoded duration rather than RTP timestamps. See `H/native/src/media.rs:86-166,187-291`, `H/native/src/codex_audio/processing.rs:128-137`, and `H/native/src/playout.rs:7-11,44-53,71-145`.

Exactly these provider event types are consumed by the engine parser. Unknown events are ignored, rather than accepted as an OpenAI Realtime API compatibility layer. See `V/engine/protocol.ts:40-90`.

| Received type | Fields used |
| --- | --- |
| `input_transcript.added` | `item.text`, optional valid `item.turn_id` or `item.user_bidi_turn_id`; produces a user delta. `V/engine/protocol.ts:45-51`. |
| `output_transcript.added` | The same fields, producing a Felan delta. `V/engine/protocol.ts:45-51`. |
| `turn.created` | `turn.role` equal to `user` or `assistant`; marks speech start. `V/engine/protocol.ts:59-61`. |
| `turn.done` | `turn.role`, optional `turn.transcript` and valid `turn.id`; duplicate completed IDs are suppressed per connection. `V/engine/protocol.ts:53-57`, `V/engine/index.ts:545-565`. |
| `delegation.created` | `item.id`, `item.type: 'delegation'`, `item.target: 'client'`, `item.content[]` entries of `type: 'input_text'` with text; collect at most 4,096 UTF-8 bytes. `V/engine/protocol.ts:63-80`. |
| `session.closed` | Becomes `Voice connection dropped`. `V/engine/protocol.ts:83-84`. |
| `error` | `error.message` or top-level `message`, terminal-sanitized and bounded; otherwise `Voice service error`. `V/engine/protocol.ts:85-87`. |

The engine sends only `session.context.append` or `delegation.context.append` application events, with `channel: 'speakable'|'commentary'`, `content: [{type: 'input_text', text}]` and, for delegation context, `delegation_item_id`. Router replies split into at most 500-byte UTF-8 chunks. Updates/progress also have 500-byte formatting budgets. It does not send `response.cancel`, `response.create` or PCM buffers on the data channel. See `V/engine/index.ts:446-468,598-640` and `V/engine/instructions.ts:26-57`.

Delegations run serially, with at most eight queued requests, 4,096 remembered identities per connection, six routing steps, 64 input items, four remembered exchanges, a 60-second deadline that includes queue time and 30 seconds per tool. Tool output is at most 16,384 bytes. Mutating success binds the target session to the delegation; immediate acknowledgement then uses commentary and the later result is speakable. See `V/engine/delegation.ts:5-17,51-79,83-158` and `V/engine/index.ts:387-410,598-617`.

### Microphone, speaker and interruption

There is no `sox`, `ffmpeg`, browser audio device or OS speech synthesizer in this path. CPAL opens the default host's microphone and speaker. The helper API can enumerate and select exact device IDs, but the application `AudioPeer` adapter exposes only `inputMuted`, so current Voice uses default devices and has no saved device settings. Enumeration caps each direction at 32 devices, IDs at 512 bytes and names at 512 bytes. See `H/native/src/audio.rs:89-128`, `H/src/index.ts:15-26,88-104`, and `V/audio.ts:14-23`.

Device default configuration must have nonzero channels, 8,000 through 384,000 Hz, and `f32`, `i16` or `u16` samples. Capture averages channels to mono; playback copies mono to each output channel. Capture/render queues hold 192 frames of 256 mono samples. Nonfinite microphone samples fail the stream. Processing uses sinc resampling to 48 kHz, Sonora echo cancellation, noise suppression and adaptive digital gain, with 480-sample processing blocks and 960-sample Opus packets. The echo reference is actual converted speaker output with playback timestamps, not the incoming encoded stream. See `H/native/src/audio.rs:130-134`, `H/native/src/audio/capture.rs:15,36-41,75-85,103-168`, `H/native/src/audio/playback.rs:112-116,162-207`, and `H/native/src/codex_audio/processing.rs:35-44,114-137,153-234`.

Muting does not close the capture device. It changes generation, clears old capture/encoded backlog, resets processing and waits for worker acknowledgement; while muted the worker sends encoded silence every 20 ms after connection. An offer always starts muted, and a release during negotiation must not later reopen the microphone. The engine unmutes only for a held/latched gesture or a call. See `H/native/src/encoder.rs:40-60,95-167` and `V/engine/index.ts:367-368,434-443`.

Barge-in suppresses the local speaker, clears queued/reference audio, destroys the output stream and increments an epoch so old receive work cannot play later. Resume recreates the stream. The receive path drains/reset its packet/decode/playout state; exhausting the 256-packet drain budget fails instead of playing stale audio. This is local suppression, not remote response cancellation. The engine infers speech end after 1,500 ms for transcript-only streams, but explicit turn-start evidence disables that inference until turn completion. See `H/native/src/audio.rs:28-68`, `H/native/src/audio/playback.rs:72-101`, `H/native/src/media.rs:32-57,203-228`, and `V/engine/speech.ts:3-84`.

Playback buffers at most 500 ms, starts at 60 ms queued or after 100 ms waiting, and uses an amplitude threshold of `0.0001` plus 100 ms hangover for activity. Processing resets on capture gaps above 20 ms and rejects audio older than 500 ms. Microphone sends have a 100 ms timeout. These timing rules need audio-vector and scheduling tests, not wall-clock sub-second assertions on loaded runners. See `H/native/src/audio/playback.rs:17-22,60-64,138-159,195-218`, `H/native/src/codex_audio/processing.rs:18-19,57-63,170-196`, and `H/native/src/encoder.rs:169-247`.

### Native helper and key protocols

The existing audio helper takes newline-delimited UTF-8 JSON on stdin and emits it on stdout. It starts with `{type: 'ready', version: 1}`. Commands are `list_devices`, `start` with optional `microphone`, `speaker`, `input_muted`, `apply_answer` with `sdp`, `set_input_muted` with `muted`, `set_speaker_suppressed` with `suppressed`, `send_data` with a JSON string `message`, `stop`, and `shutdown`. Events are `ready`, `devices`, `offer`, `state`, `data`, `playback`, `error`, `stopped`. States are `connecting`, `connected`, `disconnected`, `failed`, `closed`. Device fields on the wire are `id`, `name`, `is_default`. There are no request IDs. See `H/src/protocol.ts:1-47`, `H/native/src/protocol.rs:10-126`.

Reject unknown fields and explicit null option fields. Limits are 512 KiB per helper line/backpressured input, 64 KiB for SDP and data-message strings, and 512 bytes per device ID. Data must be UTF-8 JSON; provider schema validation belongs above this boundary. Only one call exists at a time. `stop` closes it and emits `stopped`; EOF/shutdown close it without that reply. A failed state alone does not clear the stored call. See `H/src/protocol.ts:49-105`, `H/native/src/protocol.rs:4-8,44-72,134-167`, and `H/native/src/main.rs:45-75,83-159`.

The TypeScript wrapper requires ready first, version 1 and no duplicate readiness. It allows only one pending request per reply slot. Ready/devices/stop timeouts are five seconds; offer and connection each allow 15 seconds. Graceful close sends shutdown and waits two seconds, then termination and forced kill each get one second. Helper stderr is drained or logged in bounded 8 KiB lines. See `H/src/helper-process.ts:7-10,49-95,99-109` and `H/src/index.ts:11-13,151-234`.

The second helper is launched with argument `keys`. It accepts `arm` with boolean `armed` and `shutdown`, and emits ready/listening/unavailable/key. Unavailable reasons are `permission`, `unsupported`, `failed`; key actions are `down`, `up`, `cancel`. Other platforms report unsupported. macOS attempts an active HID tap then session tap, asks for Accessibility once if needed, retries every two seconds and re-enables disabled taps. Right Option keycode 61 is swallowed only when armed and unmodified as specified by its modifier masks; another key-down cancels the gesture but passes through. Native code does not know terminal focus, only `arm`. See `H/src/key-monitor.ts:32-56,75-106`, `H/native/src/keys.rs:11-100`, `H/native/src/keys/macos.rs:23-42,103-111,131-245`, and `H/native/src/key_press.rs:32-67`.

### Local control, configuration and files

Voice control is another NDJSON protocol, version 1, separate from both session protocol and the helper protocol. Client/server exchange hello and initial status before attachment completes. Hello has optional build identity; identity includes package version, protocol-module mtime and `-window`. Commands are `key`, `focus`, `window`, `settings`, `call.start`, `call.end`, `shutdown`. A command has no independent request/result correlation; settings success/failure appears through status. Invalid UTF-8, JSON, extra fields or oversized frames disconnect. See `V/control/protocol.ts:8-16,18-50,53-115,118-160` and `V/control/client.ts:45-109`.

The server allows 64 connections and gives hello ten seconds. JSON payloads must be strictly smaller than 262,144 bytes, excluding LF. A frame of exactly 262,144 bytes including LF can therefore pass. Queued bytes plus the complete outgoing frame may be at most 524,288 bytes. It tracks held keys per connection, aggregates window focus and releases held input on disconnect. An unexpectedly lost engine publishes off/idle/muted with `The voice engine stopped.` An idle mismatched build may receive shutdown; an active one stays attached. Older builds without the `-window` capability convention do not receive window or cancel commands. See `V/control/server.ts:8,58-107,136-142`, `V/control/protocol.ts:118-160`, and `V/control/client.ts:20-31,64-109`.

Control envelopes are `{type:'hello',protocol:1,build?}`, `{type:'command',command}` and `{type:'status',status}`. The client sends hello without build; the server includes it. Build is capped at 256 JavaScript code units. Status requires phase, mode, micMuted, sessions and captions; settings/choices/focus/notice/error are optional. Settings require provider/model/key strings, with optional voice/language/updates. Sessions have session/title/state/detail?, captions have id/speaker/text/final, and choices have models/languages with their declared display fields. Control validators have no separate collection or text-length caps besides the frame bound and hello build cap. IPC settings accepts only a nonempty subset of model, nullable voice, nullable language and updates; it cannot change the shortcut key. The TUI saves the key through global config instead. See `V/control/protocol.ts:18-50,53-115` and `apps/felan/src/tui/voice.ts:142-150`.

| Setting | Default and validation |
| --- | --- |
| `voice.model` | Optional `<provider>/<id>`, with no empty, whitespace or control-containing slash component. Saved reference wins; otherwise choose the first available catalog model. Selection explicitly rejects unknown or newly selected unavailable models. `packages/session-protocol/src/voice.ts:5-8,55-60`, `V/contracts.ts:210-219`, `V/settings.ts:8-14,33-40`. |
| `voice.voice` | Optional ID. Unset means provider default, catalogued as `cove`; fallback model resolution does not explicitly inject that string into the call. Explicit unknown voices fail. Model changes discard an incompatible saved voice. Catalog voices are `juniper`, `maple`, `spruce`, `ember`, `vale`, `breeze`, `arbor`, `sol`, `cove`, `marin`, `aube`, `bubbie`, `haetsal`, `hanul`, `himari`, `leher`, `miko`, `neer`, `porto`, `rindo`, `rio`, `rivage`, `selva`, `sonna`, `tinta`, `viola`. `apps/felan/src/providers/host-voice.ts:13-16,30-35`, `V/settings.ts:8-14,41-45`. |
| `voice.key` | Optional string of at most 32 bytes. Default `right-option` on macOS, `f8` elsewhere. A saved `right-option` on another OS falls back. UI validation also rejects typing keys, Enter/Escape aliases and repeated modifiers; offered function keys are F8/F9/F10/F12. Config schema length validation alone is not the full UI validator. `packages/session-protocol/src/voice.ts:57`, `V/contracts.ts:188-219`, `apps/felan/src/tui/voice.ts:11,18-24,120-140`, `apps/felan/src/tui/keybindings.ts:13-20`. |
| `voice.updates` | `immediate` by default, or `after-you-speak`. Both still require an idle speech/delegation state. `packages/session-protocol/src/voice.ts:58`, `V/contracts.ts:218-219`, `V/engine/index.ts:598-646`. |
| `voice.language` | Unset means follow the user's language. Allowed IDs are `ar`, `bg`, `zh`, `nl`, `en`, `fr`, `de`, `hi`, `it`, `ja`, `ko`, `pl`, `pt`, `ru`, `es`, `tr`, `uk`. These mean Arabic, Bulgarian, Mandarin Chinese, Dutch, English, French, German, Hindi, Italian, Japanese, Korean, Polish, Portuguese, Russian, Spanish, Turkish, Ukrainian. The English label becomes speech/router instructions, not a separate transcription API parameter. `packages/session-protocol/src/voice.ts:44-60`, `V/settings.ts:25-26,47-48`, `V/engine/instructions.ts:59-60,78,94`. |

Settings are global-only, schema-validated and replaced as an object rather than recursively field-merged. An empty object deletes the saved value. The TUI asks `Save voice settings?` with `Changes apply to the next call.` only when model, voice or language changes and the connected engine's mode is `call`, not merely push-to-talk. Key-only or update-timing-only changes do not trigger this confirmation. Engine settings operations serialize. Model, voice or language do not reconnect an active peer. See `apps/felan/src/providers/configuration.ts:79-85,110-116,140,146-148`, `apps/felan/src/providers/global-settings.ts:93,118-121`, `apps/felan/src/tui/voice.ts:95-150`, and `V/engine/index.ts:189-213`.

| File, variable or OS interface | Access and evidence |
| --- | --- |
| `<agentDir>/voice/control.sock` | Unix endpoint; `<agentDir>/voice/control.lock` is the PID-token claim directory, with `.launch-*` staging directories. Only owned sockets are eligible for stale removal, after liveness and unchanged device/inode checks. Directories reject symlinks, wrong owner and non-private modes; ancestors must be user/root-owned, with sticky protection if writable. `V/control/endpoint.ts:8-23,38-62`, `V/control/ownership.ts:12-61`, `V/control/server.ts:23-43`. |
| Long Unix endpoint | When the path exceeds 103 bytes on macOS or 107 elsewhere, fall back to `<tmpdir>/fv-<16-character SHA-256 prefix>/c.sock`, still in a private checked directory. Equality is accepted. Hash input is the resolved absolute agent directory, not its realpath; NUL is rejected first. `V/control/endpoint.ts:8-23`. |
| Windows endpoint | `\\.\pipe\felan-voice-<hash>`. The inspected server uses named-pipe exclusivity, but this code does not establish an explicit ACL policy. Do not claim Unix permission checks prove Windows isolation. `V/control/endpoint.ts:8-23`, `V/control/server.ts:120-133`. |
| `<agentDir>/logs/voice.log` | Append background stdout/stderr. Reject wrong-owner, symlink, nonregular or multiply linked files; Unix opens use `O_NOFOLLOW|O_NONBLOCK`. `V/control/ensure.ts:17-35,49-51`. |
| Global settings | Voice reads/writes `voice` through `config.get/set` global scope, backed by the global settings provider's `settings.json`; the voice engine itself does not open that file. There is no separate `voice/settings.json` in this version. `V/main.ts:68-76`, `apps/felan/src/providers/global-settings.ts:97-98,118-121,145-151`. |
| Credentials and session transcripts | Voice delegates credential storage to daemon ModelRuntime. Session writes travel through daemon commands, so the daemon writes session history, including `<voice_call>`. The voice process writes no durable call transcript or raw-audio recording in the inspected path. `apps/felan/src/providers/host-voice.ts:42-51`, `V/sessions/tools.ts:239-252,271-292`, `V/engine/conversation.ts:10-23`. |
| Native executable | `H/src/helper-process.ts:16-24,46-49` reads `FELAN_VOICE_HELPER`, otherwise `bin/<platform>-<arch>/felan-voice-helper` or `.exe` relative to the installed package. The package publishes six platform/architecture paths, not a system audio program. `H/package.json:26-35`. |
| `FELAN_CLI` | Background launcher override for the JavaScript CLI entry; default `../../cli.js` relative to control/ensure. Spawn uses `process.execPath`, not shell interpolation. `V/control/ensure.ts:39-46,60-61`. |
| `FELAN_AGENT_DIR` | Inherited environment overridden for the spawned voice owner. Actual isolated configuration root derives from daemon target/client configuration helpers. `V/control/ensure.ts:41`, `V/main.ts:33-35`. |
| `RUST_TARGET`, `CARGO_BUILD_TARGET` | Build-time only, trimmed in that priority order, otherwise discover `host:` with `cargo -vV`. The build script runs `cargo build --release --locked --target <target> --message-format=json-render-diagnostics` in `H/native/`. Native runtime source has no direct environment reads. `H/scripts/build-native.mjs:14-29`, `H/native/src/main.rs:21-28`. |
| `TMPDIR` and OS temp directory | Indirect input to temporary Unix socket fallback, not an override for the daemon namespace. The endpoint error names `TMPDIR`. `V/control/endpoint.ts:8-23`; isolation warning in `R/migration/AGENTS.md:17-21`. |
| Terminal, theme, cwd and signals | Inherited terminal I/O and Pi theme handling, working directory used as the session-create fallback, SIGINT/SIGTERM for the owner. Terminal tests exercise theme files and `COLORFGBG`, which is not a speech-service setting. `V/terminal/index.ts:12-32,61-99`, `V/sessions/index.ts:19-20`, `V/main.ts:46-55`, `T/terminal.test.ts:225-275`. |

Control directories request `0700`. Claim token files are empty, exclusively created at requested `0600`, named `<pid>-.launch-<suffix>` before the prepared directory becomes `control.lock`. Recovery requires one valid token and a dead PID, not lease expiry. Log directories request `0700` but reject group/other write bits rather than all read bits. New logs request `0600`; existing read permissions are not tightened. Engine startup defaults to a 10,000 ms readiness deadline and polls at delays of at most 50 ms after trying attachment first. See `V/control/endpoint.ts:38-44`, `V/control/ownership.ts:28-61`, and `V/control/ensure.ts:17-34,49-68`.

Build-time file output is `H/bin/<platform>-<arch>/felan-voice-helper` or `.exe` and adjacent `THIRD-PARTY-LICENSES.txt`. The script reads Cargo-reported dependency manifests and licence/notice files, writes the collected notices, copies the binary and chmods it `0755` on non-Windows targets. Native runtime code itself has no explicit recording, settings, log or temporary-file path. Dependency-internal environment/filesystem access was not audited. See `H/scripts/build-native.mjs:30-49`, `H/scripts/native-notices.mjs:7-34`, `H/native/src/main.rs:23-60`, and `H/native/src/peer.rs:64-103,176-201`.

## Session protocol and present Rust support

Voice does not need a daemon-resident microphone, voice root session, special voice client kind, raw audio transport, or a new approval bypass. Its headless hello advertises `select`, `confirm`, `input`, `form`. It needs normal attach/detach/reconnect projections and a host credential broker. See `V/main.ts:59-76`, `V/sessions/index.ts:7-8`, `V/sessions/client.ts:5-13`, and `V/broker.ts:6-18`.

| Need | Reference requirement | Rust worktree evidence and gap |
| --- | --- | --- |
| Hello and eligibility | Headless hello, four kinds, returned operation list. Standalone checks `host.voice.connect`; TUI checks `host.voice.models`. `V/main.ts:59-68`, `apps/felan/src/tui/voice.ts:64-85`. | Existing hello negotiates kinds/capabilities and operations, with no voice kind. `R/crates/felan-daemon/src/server.rs:350-403`, `R/crates/felan-client/src/client.rs:91-126`. Voice-specific operations are absent from the advertised list. `R/crates/felan-daemon/src/commands.rs:28-84`. |
| Session listing/creation | `sessions.list {limit:50,cursor?}`, root filtering and row run/revision/parent/activity; `sessions.create {cwd}` returns `sessionId`. `V/sessions/client.ts:46-60`, `V/sessions/tools.ts:218-253`. | Existing operations and contract definitions. `R/crates/felan-daemon/src/commands.rs:33-34`, `R/contract/protocol-v1/schema/operations.json:1032-1058,1336`, `R/crates/felan-protocol/src/types/operations.rs:475`. No new Voice command needed. |
| Live state and history | Attach/detach snapshots with title, cwd, run ID/state, revision, branch, catalog models, messages/details, interactions and run-error presentation. `session.history {revision,branch,limit:20,cursor?}`, including `resync_required` fallback. `V/sessions/client.ts:63-90`, `V/sessions/tools.ts:153-190`, `V/sessions/watcher.ts:18-32,60-146`. | Existing client attach/read/detach, operation enum and daemon history dispatch. `R/crates/felan-client/src/client.rs:284-285,383-399`, `R/crates/felan-protocol/src/types/operations.rs:475`, `R/crates/felan-daemon/src/server.rs:263-265`, `R/contract/protocol-v1/schema/operations.json:10345-10387`. The concrete Voice projection adapter is new work, not an absent daemon feature. |
| Work commands | `prompt/steer/follow_up {text}`, `cancel {runId}`, `set_model {provider,id}`, `session.rename {name}` with session scope. Accepted prompt may return `runId`. `V/sessions/tools.ts:244-252,271-303`. | Present in protocol, admission and handlers. `R/crates/felan-protocol/src/types/operations.rs:25-27,73,475`, `R/crates/felan-daemon/src/commands.rs:36-45,558`, `R/crates/felan-daemon/src/session_actions.rs:234-251,263-269,301-311`, `R/contract/protocol-v1/schema/operations.json:9340-9394,9904`. Voice must not duplicate run lifetime. |
| Answers | `interaction.answer {interactionId,answer}` with existing select/confirm/input/form encoding. `V/sessions/tools.ts:94-137,280-293`. | Existing validator and broker arbitration. `R/contract/protocol-v1/schema/operations.json:9685-9699`, `R/crates/felan-protocol/src/typed.rs:55-59`, `R/crates/felan-daemon/src/broker.rs:448-475`. Preserve client-side `local-console` rejection; do not broaden negotiated kinds. |
| Global Voice configuration | `config.get {scope:'global'}` returns `values.voice`; `config.set {scope:'global',values:{voice}}`. `V/main.ts:68-76`, `packages/session-protocol/src/voice.ts:55-60`. | Generic config commands exist, but `ConfigValuesSchema` has no `voice` and rejects unknown keys. Read/merge code also lacks it. `R/contract/protocol-v1/schema/ConfigValuesSchema.json:3-128`, `R/crates/felan-daemon/src/provider/configuration.rs:484-501,594-634`, `R/crates/felan-daemon/src/configuration.rs:5-22`. Add only if the pinned global-settings contract remains the chosen target. |
| `host.voice.models {}` | Returns at most 32 model records, each provider/id/label/login/billing/available/reason?/voices/defaultVoice?. Voices cap at 32. `packages/session-protocol/src/voice.ts:12-17`. | Missing operation, typed schema, capability filtering and host service. The present `HostServices` has configuration/setup/subscriptions/prepare_root, no voice. `R/crates/felan-protocol/src/types/operations.rs:475`, `R/crates/felan-daemon/src/commands.rs:28-84`, `R/crates/felan-daemon/src/provider.rs:123-145`. |
| `host.voice.connect` | Provider/model IDs, nonempty offer up to 65,536 bytes, instructions up to 16,384 bytes, optional voice, optional at most 48 role/text initial items of 2,048 bytes each; result nonempty SDP `answer`. No token in the response. `packages/session-protocol/src/voice.ts:5-9,22-29`, `packages/session-protocol/src/limits.ts:28`. | Entire host operation and contract are missing in the same enum/operation/HostServices locations above. Add a daemon-owned host service contract and local implementation, never a dependency on CLI voice implementation. |
| `host.voice.route` | Provider, at most 32,768-byte instructions, at most 32 function tools, 1 through 64 input items. Tool name is `[A-Za-z0-9_-]{1,64}`, description max 4,096 bytes, structured parameters max 65,536 encoded bytes. Router call IDs are nonempty, no whitespace/control, max 256 bytes; message/argument/output strings max 16,384 bytes. Result max 16 items. `packages/session-protocol/src/voice.ts:8-10,18-21,30-43`. | Missing operation and service. Existing runtime has model availability/auth resolution and completion building blocks, but not an equivalent subscription-status method on its base trait. `R/crates/felan-extension/src/providers.rs:14-25,282-314`. Define that host integration deliberately rather than infer subscription from any configured API key. |

The Rust protocol has an explicit `Operation` enum, so sending a new operation string through the existing Rust client is not sufficient. Add operation/result/schema support and recorded contract cases before wiring real calls. See `R/crates/felan-protocol/src/types/operations.rs:475`, `R/crates/felan-client/src/client.rs:356-380`, and `R/contract/protocol-v1/README.md:24-48`. The port-side absence claims above came from the enum, operation list, HostServices and complete schema search, not from running a failed client.

## Offline comparison and manual checks

### Existing original test seams

| Boundary | How the original tests replace it |
| --- | --- |
| Microphone, speaker, network events | `T/engine.test.ts:18-50,61-107` supplies a fake AudioPeer with offer/answer, mute/suppression spies, provider event listeners, connection-state listeners and playback events. This tests orchestration without producing PCM or doing WebRTC. |
| Speech negotiation and text router | The same engine harness injects `broker`, `sessions`, `keys`, `now` and timers. `apps/felan/test/providers/host-voice.test.ts:7-49,70-117,129-207` separately injects ModelRuntime and fetch with synthetic credentials and scripted HTTP bodies. |
| Helper executable | `H/test/voice-helper.test.ts:11-44` substitutes Node plus `H/test/fixtures/helper.mjs`. The fixture emits devices, SDP, playback/data/key/permission events and malformed/oversized/duplicate-ready output. `H/test/fixtures/helper.mjs:15-104`. Actual subprocess pipes run, but no microphone, speaker or speech service is involved. |
| Clock and cancellation | Gesture tests provide timestamps directly. Engine tests use fake timers. Session tools inject `now` for 30-minute framing; watcher tests fake Date.now and advance 2,500 ms polls. These are distinct clocks. `T/engine-gesture.test.ts:13-39`, `T/engine.test.ts:61-107`, `T/sessions-tools.test.ts:393-423`, `T/sessions-watcher.test.ts:1-23`, `T/fixtures/sessions-client.ts:10-18`. |
| Session daemon | `T/fixtures/sessions-client.ts:59-146` scripts mutable rows, history, attachments and operations, and calls the real shared interaction validator. `T/sessions-daemon.test.ts:8-50` additionally uses a daemon fixture and gated model stream to test ordinary confirmation versus approval authority. Shared-codec fixtures are not independent oracle implementations. |
| Local control | Real isolated sockets and some generated Node subprocesses with injected engines/launchers. Tests cover permissions, stale claims, races, wrong hello, malformed status and byte framing. `T/control.test.ts:29-79,134-388,391-477`. |
| Standalone terminal | Fake Terminal I/O, explicit engine/status events and input sequences. Theme tests use temporary files, `COLORFGBG`, actual renderer code and synthetic terminal replies. They use `vi.waitFor`, not a uniformly fake clock. `T/terminal.test.ts:180-335`. |
| Process/TUI wiring | Main mocks daemon/control/engine/terminal factories, signals and engine loss; idle tests advance fake time. TUI tests inject dialogs, request transport and remote-engine functions. A fuller path uses real SessionClient/controller with FakeTransport. `T/main.test.ts:15-25,40-91,149-279`, `apps/felan/test/tui-voice.test.ts:32-72,275-330`. |

Useful original cases already cover initially muted negotiation, release during setup, close serialization, warm reuse, interrupt/resume, transcript folding, reconnect history, router queue/steps/timeouts, update suppression and deferred delivery. See `T/engine.test.ts:212-259,374-435,482-795,1038-1059,1111-1191`. These test bodies are evidence of intended checks, not results from this review.

### Recording format and execution plan

Propose one migration recorder under `migration/tools/voice-compare/`. It imports the pinned original's public factories or a migration-only loader adapter and records outcomes from actually executing them later. This review does not supply hand-authored expected output. When the original checkout layout changes, the recorder must still pin `4706dedd`, not silently record newer behavior. Keep the executable original outside product crate dependencies. See `R/crates/AGENTS.md:7-10,21-22` and `R/migration/AGENTS.md:24-38`.

A case should contain:

- Reference commit, recorder version, original package identities, platform, cwd/isolated-target metadata, terminal dimensions/theme and configured settings.
- A timestamped script of key/window/call/settings commands, provider data events, playback/state events, session snapshots and daemon replies. Include explicit completion barriers for pending promises and cancellations, not artificial sleeps copied from JavaScript scheduling.
- Scripted speech signaling status/headers/body chunks and router output. Use synthetic tokens and account IDs only. Never record a real token, local session content or raw personal audio.
- An ordered effect log of mute/suppress/close operations, broker params, session requests, helper frames, status/captions/conversation and rendered terminal bytes, plus exit/error results.
- For media cases, separate deterministic PCM vectors with sample rate/channel/format metadata, Opus/RTP packet scripts, render-reference timestamps, packet loss/reorder/suppression epochs and measured queue state. Do not byte-compare random SDP/ICE/SSRC or nondeterministic codec output without an explicit deterministic seam or an approved named comparison rule.

The fake AudioPeer is the first comparison seam. Script provider events and playback, then compare exact engine effects/status and JSON. Next compare the session layer against a scripted protocol transport; then compare the real Rust host adapter with a fake credential runtime and HTTP sender. The helper fixture covers NDJSON/lifecycle independently of hardware. Real socket and PTY cases check control security, focus and ANSI output after module recordings pass. The original host implementation already injects fetch, so tests need not call a live provider just to verify auth headers and SDP validation. See `T/engine.test.ts:18-107`, `T/main-adapters.test.ts:1-116`, `apps/felan/test/providers/host-voice.test.ts:19-49`, and `H/test/voice-helper.test.ts:11-44`.

Committed recordings for product tests belong beside the owning Rust crate; a plain Rust test must not start Node or read migration/TypeScript files. The recorder and comparisons carry the `migration` feature/ignore rule. Parse/write compared JSON through `felan_json` and the protocol writer. Preserve UTF-16 slicing where the original uses `.slice`, UTF-8 byte caps where it uses `Buffer.byteLength`, and code-point offsets where protocol requires them. Use paused Tokio time only for code that actually reads that clock. See `R/crates/AGENTS.md:7-10,21-22` and `R/migration/RULES.md:5-13`.

Later verification must run crate formatting, clippy and nextest, migration comparisons and the affected/full gates at the appropriate integration stage. It must use isolated directories, deny dependency installation and replace external model CLIs. None ran here because this assignment prohibits them. See `R/crates/AGENTS.md:24-40` and `R/migration/AGENTS.md:17-21,30-38,42-57`.

Human/device checks remain necessary for microphone permission attribution to the terminal versus child executable, first-use denial/recovery, actual recording and speaker output, device changes, acoustic echo/noise handling, feedback with speakers versus headphones, intelligible interruption with no stale tail, Bluetooth latency, live Codex access, subscription availability, negotiated UDP reachability, and real terminal/Accessibility behavior. The original tests do not establish these. The release docs explicitly leave Developer ID signing, notarization and microphone entitlement verification unfinished. See `docs/releasing.md:19-27` and the fake-device seams above.

## Proposed Rust design

### Decisions and alternatives

The primary design question is ownership of devices and long-lived speech state. Keep them outside the session daemon, with the credential broker inside it. The selected lenses are module boundaries and simplicity. This preserves current tests and privacy boundaries without designing a general speech-provider framework. No ADR is written in this task; a new unsafe exception or a changed daemon lifecycle would require a separately approved decision.

| Option | Consequence |
| --- | --- |
| Keep running the JavaScript engine/helper package | Smallest temporary operational bridge, but not a Rust client port and not independent of the TypeScript installation. Reject as the finished product. |
| Put microphone, conversation and playback in the session daemon | Fewer processes, but couples local devices/permissions to canonical session lifetime and cloud hosts. Reject; neither the pinned source nor draft requires it. |
| Separate voice libraries, composed by the one `felan` executable | Choose this. One executable can start separate processes in internal modes. It preserves device/process isolation without shipping a second helper executable, and lets the unfinished refactor replace the control/lifetime adapter later. |

This follows the existing CLI's early `--internal-daemon` dispatch before creating a runtime. Add internal voice-media and voice-key modes at the same early dispatch point; the media mode creates its own runtime and the key mode owns its native run-loop thread. Do not call the daemon entry from an already-created runtime. Existing evidence is `R/crates/felan-cli/src/main.rs:4-25`, `R/crates/felan-cli/src/lib.rs:14-27`, and ADR-033 in `R/docs/rust/DECISIONS.md:199-203`. The new modes and libraries below are proposals, not existing code.

### Libraries and public boundaries

| Proposed crate/module | Small public API and responsibility |
| --- | --- |
| `felan-voice-protocol::{types,ports,control,limits}` | `VoiceSettings`, `SettingsUpdate`, `VoiceCommand`, `VoiceStatus`, `AudioPeerEvent`, session summaries and transcript types; `decode_frame`, `encode_frame`, `validate_command`. `ports` owns `VoiceSessions`, `VoiceBroker`, `AudioPeer`, `MediaFactory`, `KeyMonitor` and `Clock` traits. These are the completed lower contracts for parallel implementations and scripted tests. Keep the private helper protocol distinct from control version 1. No daemon/client implementation dependency. Use existing JSON/protocol facilities. |
| `felan-voice-sessions::{client,tools,questions,text,watcher}` | `SessionIo` exposes request/attach/detach/snapshot; `VoiceSessions::new(io,cwd,clock)`, `execute(call,cancel,transcript)`, `focus_context`, `set_focus`, `poll`, `delivered`, `close`. Production adapter wraps `felan_client::SessionClient`; tests supply scripted IO. Keep a single ordered lane for tool and watcher operations. |
| `felan-voice-media::{peer,audio,capture,playback,processing,encoder,media,playout,resample,keys,helper}` | Concrete `NativePeer` and process-backed peer implement the VO1 AudioPeer trait for offer/answer, mute, suppress, send, event stream and close. A native factory implements the VO1 MediaFactory trait. `run_helper(reader,writer,devices)` and `run_keys(reader,writer,monitor)` provide the private stdio mode. Separate internal `AudioDeviceIo` and `MediaPeerIo` allow PCM/RTP tests. Native KeyMonitor implements the VO1 trait and has no application-focus knowledge. Port the original Rust media code with its notices, not a second hand-rewrite of DSP. |
| `felan-voice-engine::{engine,gesture,captions,conversation,delegation,instructions,speech}` | `Engine::spawn(settings, sessions, broker, media_factory, keys, clock)` returns `EngineHandle`; handle has `status`, `subscribe`, `dispatch`, `close`. Inject a monotonic Clock for deadlines and a wall-clock provider only where needed. `VoiceBroker::connect/route` contains no token access. Keep one event-processing task, bounded queues and per-attempt cancellation/generation checks. |
| `felan-daemon::{provider::VoiceHost,provider::local::voice,voice}` | Core-owned host service methods `models`, `connect`, `route`, each taking cancellation. The local adapter owns credential lookup, subscription status, HTTP signaling and text routing. Add three protocol operations and capability filtering. Keep daemon interaction `broker` separate in name and purpose. |
| `felan-voice-runtime::{control,ownership,endpoint,settings,broker,run}` | `connect_control(target)`, `serve_control(engine,target)`, `ensure_engine(target,launcher)`, `run_voice(options, frontend)`. The optional injected frontend callback takes a control handle and cancellation signal; the CLI supplies the terminal callback and background mode supplies none. Runtime never imports CLI/TUI. `SettingsStore` initially wraps global config RPC; `Launcher` launches the same executable. This crate composes engine/media/sessions/client without a dependency from daemon back to the voice application. |
| `felan-cli::voice` and `felan-tui::{voice,voice_view}` | CLI argument route/internal-mode wiring and standalone terminal; session-TUI controller/setup/status integration. Use existing `felan-tui-input` and line-rendering crates, not ratatui/crossterm. Render lines and terminal writes through existing components. |

The comparable client already has injectable transport/launcher, attachment state, request IDs, connect/request/attach/detach and change subscriptions. Reuse those rather than another session transport or reconnect loop. See `R/crates/felan-client/src/lib.rs:1-32`, `R/crates/felan-client/src/client.rs:91-126,247-269,284-285,344-399`. The TUI already separates application, input, components and screen crates, matching ADR-032. See `R/crates/felan-tui/src/lib.rs:1-20`, `R/crates/felan-tui/Cargo.toml:14-39`, `R/crates/felan-tui-core/src/component.rs:37`, and `R/crates/felan-tui-input/src/keys.rs:253-265`.

The engine boundary deliberately permits scripted speech/audio implementations because that is an existing correctness seam. It does not expose a plugin registry, dynamic provider loader, shared mutable global engine or cross-process audio bus. Session data remains quoted data. Keep caps and deadlines rather than unbounded channels. Use `Arc` for shared snapshots and audio blocks where ownership permits; do not clone a session transcript on every audio frame. The performance requirement is in `R/migration/AGENTS.md:24-28`.

Host wire request/result types belong to `felan-protocol`. Engine-port types belong to `felan-voice-protocol`; the runtime broker adapter performs the bounded conversion and contract tests check equivalence. The daemon must not depend on voice-engine/runtime/TUI implementations. If subscription availability requires an exported ModelRuntime change rather than a local adapter query, report it before VO6 and explicitly extend that core unit's ownership to `crates/felan-extension/`. Do not let a leaf edit the lower trait while other leaves depend on it. The present trait only exposes availability/auth, not subscription status, at `R/crates/felan-extension/src/providers.rs:14-25`.

### Dependencies and binary linking

Reuse workspace `tokio 1`, `tokio-util 0.7`, `async-trait 0.1`, `futures 0.3`, `serde 1`, `serde_json 1`, `indexmap 2`, `thiserror 2`, `rand 0.10`, `sha2 0.11`, `nix 0.32`, `base64 0.23`, `reqwest 0.13` without TLS features, and internal JSON/TLS/client/TUI crates. The workspace already has `tokio-tungstenite 0.30`; Voice's current media path needs no new WebSocket client. See `R/Cargo.toml:68-98`.

All host HTTP clients must come from `felan_tls::http_client_builder()` and live in `felan_tls::PerRuntime` if reused. If a later pinned refactor needs WebSockets, use `felan_tls::connect_websocket()`, never a private TLS stack. These helpers exist at `R/crates/felan-tls/src/lib.rs:8-11,18-57` and `R/crates/felan-tls/src/websocket.rs:9-20`. WebRTC DTLS/SRTP internals need their own dependency/link review; routing HTTPS through felan-tls does not establish that review.

The following are candidate additions, not approved dependencies. Versions match the pinned original helper where possible. Network access is forbidden in this assignment, so the mandatory crates.io download/repository-maintenance check in `R/crates/AGENTS.md:15` could not run. No current download counts or repository activity are claimed. A release must not treat this table as permission to add an obscure or unmaintained crate.

| Candidate version | Reason to investigate | Linking and acceptance condition |
| --- | --- | --- |
| `cpal = 0.18.2` | Established cross-platform Rust device API; matches the original's capture/playback path. Its current maintenance/download evidence still needs checking. | macOS CoreAudio/system frameworks are acceptable. Linux adds ALSA/pkg-config build needs and potentially a system libasound runtime dependency; decide that distribution change explicitly. Windows backend must pass a real runner. |
| `crossbeam-queue = 0.3.14` | Crossbeam's bounded nonblocking queues match callback constraints. Verify this exact release's metadata. | Rust code, no intended external dynamic library. Prove with the final binary. |
| `opus = 0.4.0` | Reuse the original encoder/decoder rather than change the wire codec. Exact wrapper and underlying codec maintenance need verification. | Original lock selects `opusic-sys 0.7.7` and CMake. Inspect its build configuration and prove a bundled static codec; reject a Homebrew `libopus` dependency. |
| `rubato = 5.1.0`, default features off | Preserve the original sinc input resampler. Verify release/MSRV/maintenance before approval. | No intended non-system dynamic link; check transitive build requirements and final output. |
| `sonora = 0.2.0`, default features off | Exact original echo/noise/gain behavior depends on it. The source alone does not establish that this comparatively new package meets the widely-used rule. | Not approved. Investigate usage, maintenance and transitive native code. If it fails policy, stop the DSP implementation and ask for an approved alternative or explicit exception; do not silently change echo behavior. |
| `webrtc = 0.21.1`, `rtc = 0.21.1`, default features off for rtc | Matches the helper's peer and media types. This API pairing, current support and usage require review rather than inference from the names. | Check DTLS/SRTP/crypto dependencies, system-only dynamic links and MSRV. Do not introduce OpenSSL or aws-lc as an incidental second crypto implementation. |
| `bytes = 1.12.2` | Direct buffer API used by original playout/media. Prefer the already-resolved compatible workspace version when integrating rather than duplicate it. | Rust buffers; no intended external dynamic link. Confirm whether a direct dependency is already available in the integration snapshot. |
| `objc2-core-foundation = 0.3.2`, `objc2-core-graphics = 0.3.2` | Standard objc2 framework bindings used by the original macOS monitor. Verify exact releases and whether a safe event-tap API covers the required callback lifetime. | System CoreFoundation/CoreGraphics/ApplicationServices only. The original still uses unsafe FFI and raw callback/context pointers, so these crates do not remove the unsafe-policy blocker. |

Versions and native-build risks come from `H/native/Cargo.toml:8-26`, `H/native/Cargo.lock:27-46,391-432,1350-1365,1551-1562`, and `H/native/src/keys/macos.rs:32-36,114-123,145-177,228`. There is no reason to add the helper's separate anyhow or duplicate Tokio/Serde pins when existing workspace error/runtime facilities suffice. The workspace targets Rust 1.97 at `R/Cargo.toml:8-16`; original native release instructions require Rust 1.100.1, CMake and a C compiler at `docs/releasing.md:19-20`. Dependency/MSRV compatibility is not established by copying the existing native Rust files.

The media unit must stop its macOS event-tap implementation if no maintained safe wrapper covers it. It must describe the minimal unsafe need and obtain a scoped exception, not hide it in another crate or disable workspace linting. See `R/crates/AGENTS.md:14-16`. Independently, static Opus and any other bundled code need licence review and notices. Preserve the pi-live-voice MIT and modified Codex Apache 2.0 notices, including Codex origin `7498521d288b9b3b96ffba4eedf089d8d6e06a84`. See `H/NOTICE:4-15` and `H/licenses/openai-codex-LICENSE:89-128`.

Acceptance includes later `otool -L` on the single release `felan` executable, including its media mode, and equivalent Linux/Windows dependency inspection. It must show only permitted system libraries/frameworks, no Homebrew install names and no separately shipped helper. Generate and audit notices for statically included third-party code. Original packaging's six binaries and generated notices are reference packaging, not the Rust port's distribution design. See `H/scripts/build-native.mjs:6-49`, `H/scripts/native-notices.mjs:4-34`, `H/package.json:26-35`, and `R/crates/AGENTS.md:16`.

## Effect of the unfinished refactor draft

The one permitted draft was read at `<main checkout>/docs/research/felan-voice-daemon.html`. It is unfinished material, not accepted behavior or authorization. This section uses it only to assess durability of the proposed boundaries.

The draft proposes a separate voice app/process, independently versioned voice protocol, readiness pipe, run-until-stopped lifetime, CLI lifecycle subcommands, owner-only `voice/settings.json`, and an opaque bounded `session` object on `host.voice.connect`. It explicitly leaves native audio, session tools, announcements, Codex credentials and host routing in the same roles. See draft `:230-240,446-459,466-505,518-524,533-543,568-590`.

| Boundary | Survives or changes |
| --- | --- |
| AudioPeer and native media/key worker | Survives. Audio still stays off local control/session sockets. Keeping helper work behind a typed API also allows the single Rust executable to retain its internal media/key modes. Draft `:239-240,451-455`. |
| Engine gestures/captions/conversation/delegation | Survives in purpose. Ownership moves to a persistent voice process, so lifetime tests and process-exit memory assumptions change. Draft `:250-252,451,477-485`. |
| Session tools and watcher | Survive. They still use the Felan daemon's ordinary session protocol. Injected SessionIo prevents a process move from rewriting tool semantics. Draft `:451,453,458-459`. |
| Credential and router host service | Survives. Tokens stay in the Felan daemon, models/route stay, but connect body validation/building moves partly into the voice provider adapter. Keep request-body construction separable from authenticated transport. Draft `:523-524,568-580`. |
| Local control protocol | Does not survive byte-for-byte. The proposed protocol 2 hello negotiates features, mismatch replies and independent voice build identity instead of the current mtime/`-window` convention. Keep wire codec separate from engine state. Draft `:533-543`. |
| Settings persistence and setup | Does not survive as current global config RPC. The draft moves settings to `voice/settings.json`, migrates existing global voice once, then removes the session-protocol key. SettingsStore and the TUI setup adapter must be replaceable. Draft `:582-590`. |
| Launch, idle expiry, build replacement and CLI flags | Most likely rewrite. The draft replaces socket polling with readiness, removes five-minute idle exit and `--background`, and adds explicit lifecycle commands. A separate process does not require a separate shipped Rust binary; ADR-033 still governs Rust distribution. Draft `:466-505`; `R/docs/rust/DECISIONS.md:199-203`. |

Do not implement protocol 2, the opaque session body, new lifecycle verbs or moved settings from the draft now. Freeze a new original commit and record its actual behavior before those units begin. The stable libraries can be implemented and compared against `4706dedd` first.

## Units and parallel work

Sizes below count dedicated TypeScript runtime lines at the pinned commit, including blanks. They exclude test lines and shared-file totals. Native source is 2,903 Rust lines, not TypeScript. Dedicated runtime accounting is 4,808 TypeScript lines. Shared integrations are separately identified in the inventory so that full CLI/TUI files are not misleadingly charged to Voice. Original tests and fixtures total 5,122 lines across 17 files.

The coordinator registers new crates and their manifest dependencies between waves. A leaf owns one new crate or one migration tool directory, including its own tests/recordings; it does not edit another crate or the root manifest. No core task may change lower crates while dependent leaf work is running. Existing client integration is a coordinating step, not two agents writing the CLI/TUI at once. These constraints follow `R/migration/AGENTS.md:11-14` and `R/docs/rust/DECISIONS.md:149-153,186-191`.

| Unit | Exclusive ownership | Depends on | Size and checks |
| --- | --- | --- | --- |
| VO1, local contracts | New `crates/felan-voice-protocol/` | Existing frozen JSON/protocol crates | 433 TS lines, `V/contracts.ts` plus `V/control/protocol.ts`. Own all engine-facing session/media/broker/key/clock traits before parallel leaves start. Record parsers/limits/status and exact writer cases; no network or audio. Draft may change the control codec later, not the engine's typed boundary. |
| VO2, session behavior | New `crates/felan-voice-sessions/` | VO1 and existing frozen client/protocol | 799 TS lines in `V/sessions/`. Replay fake-session tool/watcher/question cases; check run transitions, stale questions, framing and attachment cleanup. Can run beside VO3/VO4. |
| VO3, media and keys | New `crates/felan-voice-media/` | VO1, dependency/link/unsafe decisions before native implementation | 666 TS lines, `H/src/` plus `V/audio.ts` and `V/keys.ts`, and 2,903 native Rust source lines. Replay helper framing, PCM/RTP/queue/suppression and key state cases; later link inspection and human microphone tests. Stop unresolved unsafe/new-crate work rather than waive it. |
| VO4, call state machine | New `crates/felan-voice-engine/` | VO1, scripted session/media/broker traits, not their production implementations | 1,385 TS lines in `V/engine/`. Replay gestures, captions, history, router queues, cancellation and announcements with controlled clocks. Can run beside VO2/VO3. |
| VO5, original recorder/comparison | New `migration/tools/voice-compare/` | Defined VO1 seams, pinned built original later available | No runtime TS ownership; consumes the 5,122-line original test/fixture corpus as case input. Records by executing original factories, then compares per-crate/PTY/socket output. Can prepare original recordings while leaf implementations proceed. Product tests consume copied recordings under their own crates. |
| VO6, host and session-protocol integration | `crates/felan-protocol/`, `crates/felan-daemon/`, `contract/protocol-v1/` as one core unit | Finish/freeze dependent leaf work first; confirm refactor target | 304 TS lines, `apps/felan/src/providers/host-voice.ts` plus `packages/session-protocol/src/voice.ts`, and voice portions of provider config/global settings. Add recorded schemas/host operations, fake-auth HTTP/router tests and broker arbitration cases. This unit's connect body and settings work is likely to change with the refactor, so run it late. |
| VO7, owner and control | New `crates/felan-voice-runtime/` | VO1 through VO4, frozen VO6 | 734 TS lines, six non-codec control files, main/settings/broker. Replay singleton/security/race/startup/settings/idle cases using scripted launcher and protocol transport. Lifetime, build negotiation and persistence are likely refactor rewrites, so keep this unit late. |
| VO8, executable and terminal integration | `crates/felan-cli/`, `crates/felan-tui/`, coordinator-owned root manifest/lock registration only | VO7 and no concurrent writers to these directories | 487 dedicated TS lines, terminal/view/focus and `tui/voice.ts`, plus shared CLI/TUI voice intervals. Compare rendered lines, ANSI writes, setup dialogs, keys/focus, `/voice` and process dispatch; then isolated end-to-end gates and binary linkage. Launch/setup paths are likely refactor rewrites, so do this last. |

VO2, VO3 and VO4 can proceed in parallel after VO1 without sharing writes. VO5 can prepare recordings independently. VO6 must wait for dependent client/protocol readers to finish before changing their lower crates. VO7 follows the frozen host contract. VO8 is the final composition step. No session task records were created for this plan.

## Risks, assumptions and questions for the user

### Concrete blockers and risks

- The Rust daemon currently cannot satisfy `host.voice.*` or global `voice` configuration. Having generic session tools already ported is not equivalent to Voice support. See the protocol table.
- The referenced sync3 research note is missing. Reconcile this note with it if another session adds it; do not overwrite that work.
- New native dependencies have not passed the mandatory popularity/maintenance, MSRV or link checks. Sonora and the RTC pair need particular scrutiny. No network exception was assumed.
- The original macOS monitor contains unsafe FFI outside the current port exceptions. The unit needs a safe API or a new scoped decision before implementation. Microphone permission and Accessibility are separate OS concerns. See `H/native/src/keys/macos.rs:32-36,114-123,145-177,228` and `R/crates/AGENTS.md:14-16`.
- Actual Codex availability, token refresh, account claims, UDP reachability and GPT-Live event compatibility require an authorized real account test. This review cannot establish them from mock fetch tests.
- Global-config replacement, delayed update gates, stale microphone generations and stale speaker epochs are correctness/security behavior, not UI polish. Preserve them in recordings before reorganizing code.
- The instructions against destructive voice confirmation are stronger than the code gate. Fixing that behavior would need an explicit original-bug/incompatibility decision, not an unnoticed Rust-only check.
- Windows pipe ACLs, physical key handling and native playback remain platform gates. CPAL's Linux ALSA dependency may change installation requirements. Do not turn package target names into claims of tested platform support. See `H/scripts/build-native.mjs:6-49`, `V/control/server.ts:120-133`, and `R/docs/rust/DECISIONS.md:186-191`.
- Live speech is probabilistic. Exact comparisons should target commands, bounded text/context construction and recorded service scripts. A human must still assess speech quality and permission/device behavior.

### Assumptions used

1. `4706dedd` remains the behavioral target until the refactor produces an explicitly selected new commit. The HTML draft is not that selection.
2. The first device-validation target is local macOS. This orders checks; it does not remove Linux/Windows compatibility requirements or claim authorization for live tests.
3. One shipped executable may relaunch itself in private media/key/voice-owner modes. This satisfies ADR-033 while preserving the original process boundaries.
4. Private process boundaries can become Rust library traits internally, but their observable commands, statuses, error text and current lifecycle remain comparison targets unless ADR-021 approves a difference.
5. New dependencies, unsafe exceptions and live credential/microphone tests are not authorized by this source-review assignment. Candidate crates remain blocked on evidence and policy checks.

### Questions to resolve before implementation reaches those gates

1. Which committed post-refactor original should replace `4706dedd` for control, lifetime, settings and connect-body recordings? Until one is selected, keep those units last.
2. Is an audited, narrowly scoped macOS event-tap unsafe exception acceptable if maintained safe APIs cannot express it? If not, the native right Option monitor remains blocked rather than silently replaced by a global hook crate.
3. May the dependency review use crates.io/repository network access, and is a Linux system ALSA runtime dependency acceptable? If Sonora fails the widespread/maintained rule, which exception or reviewed alternative should the media unit pursue?
4. Who will authorize and perform the real Codex/microphone/Accessibility/signing checks on macOS, and later physical Windows/Linux checks? Do not copy real credentials or start the production daemon as part of them.

### Incompatibilities

None were implemented. Two proposed Rust composition differences need explicit recording before shipping. The default helper becomes internal modes of the one executable instead of a separately packaged helper binary, and JavaScript `FELAN_CLI`/protocol-file-mtime build identity cannot be copied literally without retaining a JavaScript installation. Preserve `FELAN_VOICE_HELPER` as an explicit executable override for compatibility/testing. Resolve launcher override and build-stamp behavior in VO7/VO8 under ADR-021, with named recording rules if output differs. Do not silently relax the comparison. The unfinished draft's other behavior changes are not accepted incompatibilities in this note.

## File inventory

The tables below enumerate the pinned source, tests, fixtures and package material. Counts are full-file line counts, including blanks. A range of `1-N` is an inclusive source citation, not a proposed rewrite size. Shared files identify only the inspected Voice intervals. Proposed test paths sit inside their owning unit's crate; the migration recorder does not own those product tests.

### Application runtime

| Source at `4706dedd` | Lines | Role and direct dependencies | Proposed Rust module |
| --- | ---: | --- | --- |
| `V/audio.ts:1-25` | 25 | AudioPeer adapter; voice helper API and shared contracts | `felan-voice-media::helper::client` |
| `V/broker.ts:1-33` | 33 | Validated connect/route RPC and abort race; session protocol, client IDs, accepted-response helper | `felan-voice-runtime::broker` |
| `V/contracts.ts:1-273` | 273 | Engine/audio/session/control data and default settings/key helpers; VoiceLanguage | `felan-voice-protocol::types` |
| `V/control/client.ts:1-113` | 113 | Local socket remote-engine client, build replacement/loss; node net, endpoint/codec | `felan-voice-runtime::control::client` |
| `V/control/endpoint.ts:1-62` | 62 | Hashed endpoint paths and ownership/mode checks; fs/path/os/crypto | `felan-voice-runtime::endpoint` |
| `V/control/ensure.ts:1-74` | 74 | Attach-or-detached-launch, safe log open, readiness polling; fs/child_process/URL/timers/client | `felan-voice-runtime::control::ensure` |
| `V/control/index.ts:1-4` | 4 | Control exports | `felan-voice-runtime::control` |
| `V/control/ownership.ts:1-61` | 61 | PID claim directory and stale reclamation; filesystem and process liveness | `felan-voice-runtime::ownership` |
| `V/control/protocol.ts:1-160` | 160 | Version/build, command/status parsing, framing/backpressure; net/fs/protocol types | `felan-voice-protocol::control` |
| `V/control/server.ts:1-144` | 144 | Exclusive listener, hello/clients/focus/key cleanup/status broadcast; net/ownership/codec | `felan-voice-runtime::control::server` |
| `V/engine/captions.ts:1-83` | 83 | Caption merging/final folding/bounds; VoiceCaption | `felan-voice-engine::captions` |
| `V/engine/conversation.ts:1-24` | 24 | Ordered bounded spoken/action/update history; VoiceAnnouncement | `felan-voice-engine::conversation` |
| `V/engine/delegation.ts:1-201` | 201 | Router queue/replay, tool execution, deadlines and action captions; broker/sessions/protocol/timers | `felan-voice-engine::delegation` |
| `V/engine/gesture.ts:1-51` | 51 | Pure hold/tap/double/cancel reducer; VoiceKeyAction | `felan-voice-engine::gesture` |
| `V/engine/index.ts:1-709` | 709 | Engine attempts, settings/key monitor, connect/mute/speech/updates and shutdown; all engine modules and injected ports | `felan-voice-engine::engine` |
| `V/engine/instructions.ts:1-128` | 128 | Call/router prompts, language/history/update quoting and byte budgets; contracts/conversation/UTF-8 helper | `felan-voice-engine::instructions` |
| `V/engine/protocol.ts:1-90` | 90 | Provider-event parser, identifiers, display sanitation, UTF-8 prefix | `felan-voice-engine::provider_events` |
| `V/engine/speech.ts:1-90` | 90 | Speech/playback activity, inferred turn completion and suppression; timers | `felan-voice-engine::speech` |
| `V/engine/timers.ts:1-9` | 9 | Injectable timeout interface and system implementation | `felan-voice-engine::clock` |
| `V/keys.ts:1-14` | 14 | Native key-monitor factory and unavailable error translation; voice package | `felan-voice-media::keys::client` |
| `V/main.ts:1-190` | 190 | Daemon/settings/control/engine/terminal composition and background lifetime; client application, factories and signals | `felan-voice-runtime::run` |
| `V/sessions/client.ts:1-93` | 93 | Narrow client interface, accepted replies, summaries, pages and attachment ownership; session protocol/text | `felan-voice-sessions::client` |
| `V/sessions/index.ts:1-129` | 129 | Serialized tools/watcher, focus, callbacks, poll/close; client/tools/watcher/contracts | `felan-voice-sessions::sessions` |
| `V/sessions/questions.ts:1-37` | 37 | Interaction-to-numbered-question projection; ask-user data codec/protocol/text | `felan-voice-sessions::questions` |
| `V/sessions/text.ts:1-66` | 66 | Speech-safe excerpts/title/question text; node util, ask-user codec, messages | `felan-voice-sessions::text` |
| `V/sessions/tools.ts:1-307` | 307 | Nine session tools, strict arguments, history, framing, answer codec/model matching; protocol/ask-user/client/text | `felan-voice-sessions::tools` |
| `V/sessions/voice-request.ts:1-19` | 19 | Visible voice-call framing and stripping; transcript/text helpers | `felan-voice-sessions::voice_request` |
| `V/sessions/watcher.ts:1-148` | 148 | Run/question/progress transitions and attachment retention; display decoder/client/text | `felan-voice-sessions::watcher` |
| `V/settings.ts:1-53` | 53 | Resolve catalog/config, choices and validated updates; language schema/contracts | `felan-voice-runtime::settings` |
| `V/terminal-focus.ts:1-25` | 25 | Focus escape sequences and early Terminal interception; Pi terminal | `felan-tui::voice::focus` |
| `V/terminal/index.ts:1-102` | 102 | Standalone TUI lifecycle/key/focus routing; Pi TUI, themes, key helpers, view | `felan-cli::voice::terminal` |
| `V/terminal/view.ts:1-143` | 143 | Line renderer for phase/session/caption/footer state; Pi text/layout/theme | `felan-tui::voice_view` |
| `apps/felan/src/tui/voice.ts:1-217` | 217 | TUI control connection, `/voice`, setup dialogs and shortcuts; daemon controller, control client, settings/languages | `felan-tui::voice` |
| `apps/felan/src/providers/host-voice.ts:1-233` | 233 | Codex availability/signaling/router and safe credentials/errors; ModelRuntime/fetch/crypto/protocol | `felan-daemon::provider::local::voice` |
| `packages/session-protocol/src/voice.ts:1-71` | 71 | Host voice schemas, settings/languages and inferred types; TypeBox/shared schemas/limits | `felan-protocol::voice` and contract data |

### Shared source integration and documentation

| Source at `4706dedd` | Full lines | Voice intervals, role and dependencies | Proposed Rust location |
| --- | ---: | --- | --- |
| `apps/felan/src/cli-main.ts` | 454 | `:4,18,41,106-125`, imports/help and 20-line voice flag route; CLI dispatch and runVoice | `felan-cli::{cli,voice}` |
| `apps/felan/src/providers/configuration.ts` | 150 | `:70-76,79-85,110-116,140,146-148`, global voice get/set/replace checks; protocol/global settings | `felan-daemon::provider::configuration` |
| `apps/felan/src/providers/global-settings.ts` | 166 | `:7,41,93,97-98,118-121,145-151`, schema and saved voice accessor/update; filesystem/VoiceConfigSchema | `felan-daemon::provider::configuration` |
| `apps/felan/src/tui/commands.ts` | 335 | `:11,48,83,100-103`, registration and four-line dispatch; TerminalVoice | `felan-tui::commands` |
| `apps/felan/src/tui/keybindings.ts` | 116 | `:1,13-20`, reused key-name validation; Pi key grammar | `felan-tui::voice::shortcut` |
| `apps/felan/src/tui/run.ts` | 246 | `:23-24,41,90-92,240`, construct/store/close TerminalVoice; controller/UI lifecycle | `felan-tui::run` |
| `docs/user-guide/commands-and-shortcuts.md` | 226 | `:50-102`, setup, keys, lifecycle, history, questions and privacy | Future Rust user documentation, no runtime module |
| `docs/user-guide/local-cli.md` | 647 | `:468-493`, CLI/focus/permissions/updates and literal voice prompt escape | Future Rust CLI documentation |
| `docs/releasing.md` | 27 | `:7-27`, native packaging, toolchain, six platforms and unsigned macOS caveat | Rust packaging/link/notices checks |
| `packages/session-protocol/src/limits.ts` | 64 | `:7,9-10,28`, ID/path/structured/instruction byte constants used by the inspected schemas, not charged to Voice runtime size | Reuse existing protocol limits, verify new contract cases |

The other checkout's draft is not original source at the pinned commit and is not included in source-size totals. Its only design use is the refactor-boundary section above.

### Helper TypeScript API

| Source at `4706dedd` | Lines | Role and dependencies | Proposed Rust module |
| --- | ---: | --- | --- |
| `H/src/helper-process.ts:1-111` | 111 | Resolve/spawn bounded stdio child and reap it; child_process/fs/path/line reader | `felan-voice-media::helper::process` |
| `H/src/index.ts:1-236` | 236 | Public helper handle, reply slots/deadlines, events/mute/suppression; helper process and validators | `felan-voice-media::helper::client` |
| `H/src/key-monitor.ts:1-110` | 110 | Keys-mode child readiness, arm/events/status and cleanup; helper process/protocol | `felan-voice-media::keys::client` |
| `H/src/lines.ts:1-36` | 36 | Bounded LF parser and oversized-line draining; Node Readable/Buffer | `felan-voice-media::helper::framing` |
| `H/src/protocol.ts:1-134` | 134 | Helper/key events, commands and strict field/byte validation | `felan-voice-media::helper::protocol` |

### Existing native implementation to adapt

| Source at `4706dedd` | Lines | Role and dependencies | Proposed Rust module |
| --- | ---: | --- | --- |
| `H/native/src/main.rs:1-161` | 161 | Audio/keys dispatch, flushing JSON writer and one-call commands; Tokio/audio/peer/protocol | `felan-voice-media::helper::run` |
| `H/native/src/protocol.rs:1-232` | 232 | Strict commands/events, bounded reader and inline tests; Serde/Tokio | `felan-voice-media::helper::protocol` |
| `H/native/src/audio.rs:1-168` | 168 | Device enumeration, audio state/queues and tests; CPAL/crossbeam | `felan-voice-media::audio` |
| `H/native/src/audio/capture.rs:1-172` | 172 | Device stream, sample conversion/timestamps and generation bounds; CPAL/buffers | `felan-voice-media::capture` |
| `H/native/src/audio/playback.rs:1-232` | 232 | Output buffering/activity/suppression and echo reference; CPAL/Tokio/crossbeam | `felan-voice-media::playback` |
| `H/native/src/codex_audio/mod.rs:1-4` | 4 | Buffer/DSP module exports | `felan-voice-media::processing` |
| `H/native/src/codex_audio/buffers.rs:1-103` | 103 | Fixed-frame queues and old capture rejection; crossbeam | `felan-voice-media::processing::buffers` |
| `H/native/src/codex_audio/processing.rs:1-236` | 236 | Sinc resampling, echo/noise/gain and Opus; rubato/sonora/opus | `felan-voice-media::processing` |
| `H/native/src/encoder.rs:1-248` | 248 | Mute acknowledgements, capture worker, silence and timed sends; processing/media/Tokio | `felan-voice-media::encoder` |
| `H/native/src/media.rs:1-311` | 311 | Codec/RTP send/receive, FEC/PLC and suppression drains; webrtc/rtc/opus/playout/resample | `felan-voice-media::media` |
| `H/native/src/peer.rs:1-204` | 204 | SDP/ICE/datachannel and device/worker teardown; WebRTC/audio/media | `felan-voice-media::peer` |
| `H/native/src/peer_events.rs:1-113` | 113 | ICE/state/track/data callbacks; WebRTC/media/JSON | `felan-voice-media::peer_events` |
| `H/native/src/playout.rs:1-184` | 184 | RTP reorder clock/buffer and tests; bytes/Tokio | `felan-voice-media::playout` |
| `H/native/src/resample.rs:1-51` | 51 | Stateful linear output resampler | `felan-voice-media::resample` |
| `H/native/src/key_press.rs:1-138` | 138 | Armed physical press/release/cancel reducer and tests | `felan-voice-media::keys::press` |
| `H/native/src/keys.rs:1-100` | 100 | Keys JSON mode and platform dispatch; Serde/Tokio/macOS monitor | `felan-voice-media::keys::run` |
| `H/native/src/keys/macos.rs:1-246` | 246 | Active event tap, permission/run loop/thread and raw FFI; objc2/system frameworks | `felan-voice-media::keys::macos`, blocked on unsafe decision |

### Tests and fixtures

| Source at `4706dedd` | Lines | Role and dependencies | Proposed owner/test module |
| --- | ---: | --- | --- |
| `T/control.test.ts:1-479` | 479 | Protocol/security/socket/startup races; Vitest, net/fs/subprocess and fake engine | VO7 control tests; VO1 codec recordings |
| `T/conversation.test.ts:1-28` | 28 | Ordered retention/truncation cases; Vitest/Conversation | VO4 `tests/conversation.rs` |
| `T/engine-gesture.test.ts:1-40` | 40 | Explicit-time gesture boundaries; Vitest/gesture reducer | VO4 `tests/gesture.rs` |
| `T/engine.test.ts:1-1427` | 1427 | Engine lifecycle/speech/router/announcements; fake ports and timers | VO4 `tests/engine.rs` |
| `T/fixtures/sessions-client.ts:1-150` | 150 | Fake protocol state, call helper and ask-user fixtures; shared codecs | VO2 `tests/support/` |
| `T/instructions.test.ts:1-226` | 226 | Prompt/history/quoting/byte caps; instructions/conversation/contracts | VO4 `tests/instructions.rs` |
| `T/main-adapters.test.ts:1-116` | 116 | Audio and daemon RPC adapters; injected helper/client | VO3 helper and VO7 broker adapter tests |
| `T/main.test.ts:1-302` | 302 | Owner/remote/startup/idle/shutdown composition; mocked factories/signals/timers | VO7 `tests/run.rs` |
| `T/sessions-daemon.test.ts:1-56` | 56 | Ordinary answers versus approvals with daemon fixture | VO2 tests plus VO6 integrated arbitration recording |
| `T/sessions-tools.test.ts:1-569` | 569 | Tool validation/answers/framing/history/focus; FakeSessionClient/codecs/time | VO2 `tests/tools.rs` |
| `T/sessions-watcher.test.ts:1-288` | 288 | Polls/results/questions/progress/attachment bounds; fake client/timers | VO2 `tests/watcher.rs` |
| `T/settings.test.ts:1-37` | 37 | Catalog defaults/update validation/choices; settings/contracts | VO7 `tests/settings.rs` |
| `T/terminal.test.ts:1-336` | 336 | Renderer/theme/keys/focus; fake Terminal/engine, real theme files | VO8 terminal recordings/tests |
| `apps/felan/test/tui-voice.test.ts:1-331` | 331 | Setup/start/stop plus controller transport path; dialogs/FakeTransport/control mocks | VO8 TUI recordings/tests |
| `apps/felan/test/providers/host-voice.test.ts:1-355` | 355 | Headers/SDP/router/deadlines/safe errors; fake ModelRuntime/fetch | VO6 host tests |
| `H/test/voice-helper.test.ts:1-278` | 278 | Stdio protocol, caps, process deadlines/termination and keys; Node fixture/Vitest | VO3 helper recordings/tests |
| `H/test/fixtures/helper.mjs:1-104` | 104 | Scripted no-device helper modes; Node stdin/stdout/signals | VO3 Rust scripted helper; VO5 original recorder fixture |

### Manifests, scripts, locks and notices

| Source at `4706dedd` | Lines | Role and dependencies | Rust destination |
| --- | ---: | --- | --- |
| `H/native/Cargo.toml:1-30` | 30 | Exact native dependencies, platform features/profile | VO3 crate manifest after dependency approval |
| `H/native/Cargo.lock:1-2914` | 2914 | Original resolved native graph, not an implementation unit | Integration lock review, do not copy wholesale |
| `H/scripts/build-native.mjs:1-50` | 50 | Target map, locked Cargo build, binary copy/notices; Node/Cargo | VO8 single-binary packaging checks, not a shipped Node script |
| `H/scripts/native-notices.mjs:1-34` | 34 | Traverse Cargo manifests/licence files; Node fs/path | VO8 licence generation/audit tooling |
| `H/package.json:1-37` | 37 | ESM package exports/scripts and six helper executable paths | No npm voice package in the one-binary Rust design |
| `H/tsconfig.json:1-5` | 5 | Source/test TypeScript checking | No runtime module |
| `H/tsconfig.build.json:1-5` | 5 | Source-only TS declaration/build configuration | No runtime module |
| `H/vitest.config.ts:1-5` | 5 | Test exclusions and timeout | Rust per-crate tests and runner configuration |
| `H/.gitignore:1-2` | 2 | Ignore native build/platform artifacts | Rust build-output policy |
| `H/bin/.gitkeep` | 0 | Empty tracked placeholder, no native binaries | No separate shipped helper directory |
| `H/LICENSE:1-24` | 24 | Felan MIT licence | Retain applicable licence distribution |
| `H/NOTICE:1-15` | 15 | pi-live-voice/Codex origins and binary-notice policy | VO3 attribution and VO8 distribution notices |
| `H/licenses/openai-codex-LICENSE:1-201` | 201 | Apache 2.0 terms for modified Codex code | Preserve in distribution |
| `H/licenses/openai-codex-NOTICE:1-6` | 6 | OpenAI/Ratatui attribution | Preserve applicable notice |
| `H/licenses/pi-live-voice-LICENSE:1-21` | 21 | Upstream MIT terms | Preserve in distribution |
