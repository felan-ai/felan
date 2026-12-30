# ADR 0059: Carry prompt context beside the prompt

> Status: Accepted
> Date: 2026-12-30
> Deciders: Felan maintainers
> Related: [ADR 0046](0046-attach-clients-to-compatible-daemon-builds.md), [ADR 0054](0054-run-felan-voice-as-its-own-background-client.md), [session daemon contracts](../maintainers/session-daemon-contracts.md)

## Context

Felan Voice sends what the user said to a session and adds a note for the
agent: that the request was spoken, that the answer is read aloud, and the last
lines of the call. It appended that note to the prompt text in a `<voice_call>`
block and connected as a `headless` client. Every transcript showed the block as
the user's own words, and nothing in the message said it came from a call.

Two properties of the system limit the fix:

- Pi keeps a user message as text and images. A prompt has no other place for
  data that the model must read.
- The daemon holds the origin of a message in memory only. A session that is
  reloaded reads its history without origins, so the client kind alone cannot
  label a message for long.

Strict readers also made a new client kind costly: a `hello` or a message origin
with an unknown kind failed validation, and a client that read such a message
lost its connection.

## Decision

1. **Prompts take an optional `context` `{from, text}`.** `from` names the
   client that wrote it, in a label of lower-case letters, digits, `-` and `_`.
   The field is on `prompt`, `steer`, `follow_up` and queue edits, and passes
   through remote commands unchanged.
2. **The daemon saves the context after the prompt text** in a
   `<client_context from="…">` block, so the model reads it and it stays in the
   session file. Every projection of a user message and of queued input takes
   the block out again and returns it as `context`. A tag inside the context
   text is rewritten so that it cannot end the block. `queue.clear` returns text
   without context, because that text goes back to an editor.
3. **A transcript labels a message by `context.from`,** not by its origin, so
   the label survives a reload and a request sent through Felan's API, where the
   origin is `web`.
4. **`voice` is a client kind.** Felan Voice says `hello` with it, and its
   messages have that origin while the daemon remembers origins.
5. **A client kind is an open enum.** A reader takes a kind it does not know as
   `headless`. This holds for `hello` and for the origin of a message, a queue
   item and a run. The other origins (`automation`, `web`, `channel`) stay
   closed.
6. **The `hello` result does not say whether a daemon keeps context.** A daemon
   before 0.13 drops the field without an error. Felan Voice tells from its
   client kind: the `voice` kind and prompt context came with the same daemon,
   so a daemon that takes it as `voice` keeps its context.

Felan Voice sends its note as context to a daemon that took it as `voice`. For a
daemon that took it as `headless`, and for a session on another device, whose
daemon it cannot ask, it keeps the `<voice_call>` text block.

## Consequences

- Clients read `content` as the user's words and `context` as the client's
  addition. They no longer parse the prompt text of new messages.
- Messages sent before this change, and requests to older daemons and other
  devices, still carry the `<voice_call>` block as text. A client that labels
  voice messages must keep recognising that block.
- Releases of session-protocol before 0.8.0 reject the `voice` kind. A client
  on such a release that reads a message with that origin loses its connection
  to the daemon. A new client kind after this one has no such cost.
- A session client that says `hello` with a kind other than `tui`, `acp` or
  `headless` and is rejected with `invalid_request` says it again as `headless`.
  This covers daemons before 0.13.
- A user who types a complete `<client_context from="…">` block sees it shown as
  context. The model reads the same text either way.
- A client of another kind cannot tell whether a daemon keeps context. Before
  such a client sends context, the daemon needs a way to say so.
- A daemon lists optional features when it registers with Felan
  (`REMOTE_FEATURES`), but Felan does not pass them to a client. Until it does,
  requests to other devices stay on the text block.

## Alternatives considered

- **Keep parsing the text block in each client.** No protocol change, and it
  works for old messages. Each client repeats the parser, and the format of one
  client's note becomes a contract with all of them.
- **Label by the `voice` origin alone.** The daemon does not keep origins across
  a reload, and a request through Felan's API has the origin `web`.
- **List `prompt.context` in a new `features` array of the `hello` result.**
  Any client could check it. Only Felan Voice sends context today and it can
  tell without the list, so the list waits for a second client.
- **Send the context as a separate hidden message.** The model would read it as
  its own turn, and the queue, its edits and held input would each have to keep
  two entries together.
