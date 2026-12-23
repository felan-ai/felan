# @felan-ai/session-client

Felan's shared session state, and the client for sessions stored by Felan, for
Node and browsers. This ESM-only package depends only on
`@felan-ai/session-protocol`. The design is in
[ADR 0058](https://github.com/felan-ai/felan/blob/main/docs/decisions/0058-read-stored-sessions-through-one-client-library.md).

## Read a stored session

```ts
import { DatabaseWire, StoredSessionReader } from '@felan-ai/session-client';

const wire = new DatabaseWire({
  database, // a supabase-js client with an accessToken callback
  api: { origin: 'https://app.example.com', fetch },
  tokens: { databaseToken, accessToken },
});
const reader = new StoredSessionReader(wire, sessionId);
reader.subscribe(state => render(state));
reader.setWatching(true);
await reader.start();
```

- `StoredSessionReader` reads one session. It opens at the current state and
  follows changes. It recovers from lost notifications by itself.
- `state` holds the `SessionSnapshot`, the host, the operations the client may
  use, and the commands without an outcome. `unavailable` names the snapshot
  parts that a stored session does not have. `partial` means that the snapshot
  can miss values that changed before the loaded page. `unreadable` means that
  the session has content this version cannot show.
- `history({ cursor })` returns one older page. Start with
  `state.snapshot.history.cursor`.
- `send(command)` resolves with the command's outcome.
- `setWatching(true)` tells the host that someone is watching. The host may
  leave out live text while nobody is.
- `close()` ends the reader and stops all of its timers.

`DatabaseWire` does not get or store tokens. It asks `tokens` for them, and asks
again with `force` after an unauthorized reply.

## Other exports

- `StoredWire` is the port between the reader and Felan. `StoredWireError` has a
  fixed message for each code. Only a refusal that Felan's API words for the user,
  such as a plan limit, replaces it.
  Its `unsupported` code means this Felan install does not have the feature.
- `applySessionChange` and `applySessionText` apply one change or one piece of
  live text to a snapshot. The caller orders them and handles gaps.
- `completionOnly` discards a stream's live text and marks the stream to wait
  for its completed message.
