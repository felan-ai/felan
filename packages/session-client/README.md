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
  can miss values that changed before the loaded page, even if Felan supplied
  a partial snapshot. `unreadable` means that the session has content this
  version cannot show.
- `history({ cursor })` returns one older page. Start with
  `state.snapshot.history.cursor`.
- `send(command)` resolves with the command's outcome.
- `follow(id, command)` waits for the outcome of an already accepted command
  without sending it again. It asks for the outcome at once, because the
  command may have finished before the call.
- `setWatching(true)` tells the host that someone is watching. The host may
  leave out live text while nobody is.
- `close()` ends the reader and stops all of its timers.

### Show a timeline

Pass `{ timeline: true }` as the reader's third argument. Once live,
`state.timeline.rows` holds the readable stored events in sequence order. A
snapshot can contribute rows outside the loaded page, but those rows do not
count as loaded history. `state.timeline.from` is the first sequence in the
loaded range, or the next paging position if the open page is empty. A new open
replaces the snapshot rows and keeps loaded pages only if the new page overlaps
or directly follows them.

When `state.timeline.earlier` is true, `loadEarlier()` reads one older page
without changing the snapshot or live cursor. Concurrent calls share the read.
Pass rows from a local copy to `offerRows(rows)`, even before `start()`. The
reader uses them only where they extend the loaded timeline without a gap.
Felan's rows take precedence, and the local copy never controls the open request.

`DatabaseWire` does not get or store tokens. It asks `tokens` for them, and asks
again with `force` after an unauthorized reply. A Realtime channel loss can
carry `{ denied: true }` as status detail. The wire still retries the join.

## Other exports

- `StoredWire` is the port between the reader and Felan. `StoredWireError` has a
  fixed message for each code. Only a refusal that Felan's API words for the user,
  such as a plan limit, replaces it.
  Its `unsupported` code means this Felan install does not have the feature.
- `applySessionChange` and `applySessionText` apply one change or one piece of
  live text to a snapshot. The caller orders them and handles gaps.
- `completionOnly` discards a stream's live text and marks the stream to wait
  for its completed message.
