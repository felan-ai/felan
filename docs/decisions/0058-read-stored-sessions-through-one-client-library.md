# ADR 0058: Read stored sessions through one client library

> Status: Accepted
> Date: 2026-12-23
> Deciders: Felan maintainers
> Related: [ADR 0054](0054-run-felan-voice-as-its-own-background-client.md), [ADR 0056](0056-share-every-session-when-a-machine-pairs.md), [ADR 0057](0057-sign-clients-in-per-device-and-pair-through-the-sign-in.md), [step 3 plan](../research/felan-system-map.html#client-detail) (D12, C1 to C9)

## Context

A signed-in client can list your sessions on other machines and on cloud agents.
It cannot open one. Only the web app reads the stored copy of a session, with
code of its own.

The TUI and voice keep one `SessionSnapshot` for each open session and apply each
change to it (`apps/felan/src/client/reducer.ts`). The web app keeps a list of
stored rows and builds its view from the whole list after each change.

Stored rows cannot go through the TUI's code as it is. That code orders changes
by `rev` and drops a change whose `rev` it has already seen. Rows uploaded when a
session is first shared all have the same `rev`. Stored rows are ordered by `seq`.

Opening a long session in the web app can take seconds to reach the present.
When it has an older copy it starts there and reads every row since. Without a
copy it loads the newest 50 rows, and a value that last changed earlier is
missing. This comes from reading the code. Nobody has measured it.

## Decision

**One package holds the shared part.** `@felan-ai/session-client` runs in Node and
in browsers. It holds the session state, which is a snapshot and the code that
applies a change to it, and the stored reader. It also holds an adapter for
Felan's database that is handed a database client. The local connection stays in
`apps/felan`. The Mac app implements the same contract in Swift.

**App code keeps its calls.** Attach, read the attachment, send a request and
subscribe become an interface. A layer in `apps/felan` picks the local connection
or the stored reader for each session. The operations a client may use become a
list for each session.

**A session opens at its current state.** The reader joins the session's channel and
sends one open request at the same time. It does not wait for the channel, which
can be slow or blocked. After each join it reads once from its position, which
covers what was published before the join. The open reply holds
the session's row with its subagents, the host's status, a snapshot and the newest
page of rows. The page ends at the session's newest row, so the database has to read
all parts of the reply at one point in time. A reader that is more than one page
behind opens again. A copy that a client kept serves older pages only.

**Felan builds the snapshot from the stored rows.** The snapshot is the latest row
for each part of the state that is still in use. The database keeps it up to date
in the transaction that stores an upload. The rules are data in
`@felan-ai/session-protocol`:

| Change | Part it sets | The part ends |
|---|---|---|
| `run.updated` | the run. A run that is not `running`, `waiting` or `cancelling` also ends every tool | never |
| `queue.updated` | the queue | never |
| `model.updated` | the model and the thinking level | never |
| `metadata.updated` | the title, and open or closed | never |
| `interaction.requested`, `interaction.resolved` | one question, by its ID | when it is resolved |
| `tool.updated` | one tool, by its ID | when its state is not `running` |

`message.completed`, `stream.completion_only` and `child.updated` set no part.
Messages come from the page. A snapshot records the `seq` it is valid at and the
version of these rules. It can be deleted and built again from the rows. A client
ignores a snapshot that has other rules, or that ends before the page starts. It
then builds the state from the page and the session's row and marks it as partial.

Two of these rules exist because the log can miss an event. A daemon that crashes
while a tool runs never writes that the tool ended, so the end of the run ends it.
The daemon writes `child.updated` only when a session is first shared, so stored
rows cannot tell what a subagent is doing now. Every subagent has a session row of
its own that Felan keeps up to date, and the replies list the subagents from those.
The daemon also has to publish the questions that it settles when it starts, which
it did not do before this decision.

**The rules exist twice, and recorded streams check both copies.** The client's
state code and the platform's database each know which part a change replaces.
The session protocol package ships recorded streams with the snapshot each one
must produce. Both repositories run them. The agent instructions of each
repository say that a change to these rules has to be checked against the other.

**Clients read Felan's database directly.** A client exchanges its sign-in for a
short-lived database token. The token can read this user's sessions, join their
channels and announce that the client is watching. It can do nothing else. Reads
go through database functions, because a released client must keep working when a
table changes. Commands go through the web app's API with the checks and the
audit log that the browser's commands get. The client makes the command's ID, so
sending it again after a lost reply is safe.

**A notification may carry rows.** The `events` notification gets an optional list
of rows. A client that finds no rows, or a gap before them, reads. The size limit
is set after one real session has been measured.

**Live text follows the viewer.** A client announces that it is watching. The host
sends live text only while someone is, and sends the current text again from its
start when a viewer joins.

**A row is never rewritten.** Each row has a schema version. The package converts
rows of older versions when it reads them. It skips a row of a newer version and
reports that the session has content that needs a newer Felan.

## Alternatives considered

- The web app's list of rows as the shared state. Every TUI screen and voice tool
  would change, and each update costs more as a session grows.
- The reader in `@felan-ai/session-protocol`. That package holds data and
  validation only.
- The host writes the snapshot and Felan stores it without interpreting it. One
  copy of the rules would do, but no session has a snapshot until its host runs a
  new daemon, and a cloud agent's daemon is pinned.
- Build the snapshot when a client opens the session. The first open of a long
  session then reads every row.
- Requests to the web app's API for reads. Every read passes through one more
  service.
- Reads from tables. No column could change while an older client is in use.

## Consequences

- The TUI, voice and later the web app share one reader and one set of tests. The
  Mac app runs the recorded streams against its own reader.
- A database token exists on every signed-in device. The platform's security
  review has to cover how the database limits it, and the platform records that
  decision in its own repository.
- The database functions and the row versions are a contract with every released
  client. A change needs a new function or an optional field.
- A mistake in the snapshot rules shows a tool as running after it ended. Raising
  the version of the rules builds every snapshot again.
- A stored session has no catalog, policy, branch or absolute folder. A client
  shows those parts as unavailable. Operations outside the ten remote commands
  are rejected with `unsupported_operation`.
- The web app keeps its own reader until it adopts the package. That is optional.

## Amendment, 2026-12-23

The web reader opts into an ordered timeline because its transcript needs stored
events and timestamps that are not in the snapshot. The snapshot still controls
current state. A partial snapshot can preserve state changes after an old session
continues, without implying that changes from before the archive are available.
Older pages and saved rows extend the timeline only. They never set the open
position, and rows from Felan take precedence over a local copy. The reader can
also follow commands the web app already submitted through its team API.

## Amendment, 2026-12-23: clients read the stored copy themselves

A client on a workstation does not reach other devices through its daemon. Inside
`apps/felan`, `storedSource` and `RoutedSessions` build one interface for the TUI
and for voice. It uses the daemon for a session on this device and the stored
copy for any other.

Not chosen: the daemon reads the stored copy and passes other devices' sessions
to its clients over the socket.

- A session has one writer, its own host. The daemon would have nothing to sync
  and would only pass requests on.
- The daemon signs in as a machine. It would have to hold the user's sign-in,
  which only clients hold today.
- The socket protocol would need a second kind of session, one that is partly
  known and refuses some actions, in every client and daemon version.
- A browser and a phone have no daemon and need the library anyway, so both paths
  would remain.

The reader talks to Felan through `StoredWire`, a port of seven calls. A daemon
can serve that port over the socket later, for a copy on disk, while the reader
stays in the client.

Voice runs in the background and does its session work in one queue, so it
differs from the TUI:

- It does not announce that it is watching, so a host sends it no live text. The
  reader still reads again every 30 seconds.
- An open ends after 10 seconds and a request after 15. A request that ends this
  way is reported as not confirmed, and Felan still delivers its command.
- It reads Felan's list of sessions every 15 seconds and opens the running ones,
  both beside its queue. It reads the daemon's list every 2.5 seconds as before.
  While Felan cannot be reached, it keeps the last list.
- Felan confirms a command before its stored copy shows the run. Voice waits up
  to a minute for a run it started on another device to appear, and until then
  does not read the session's idle state as the end of that run.
- Felan's list says that a run ended, not how. For a session that voice holds
  and cannot read yet, it waits up to a minute for the snapshot before the list
  alone ends the run.
- It reads the newest page of a session elsewhere and one page before it.
- A session on this device gets one of the eight attachments before a session
  elsewhere, and takes one from it when all are in use.
- Without a sign-in it asks only the daemon. When the account changes, it closes
  the sessions that the earlier account opened.

A voice session is identified by its ID alone. This replaces the host and session
ID in [ADR 0054](0054-run-felan-voice-as-its-own-background-client.md). Voice
starts new sessions on its own device, and it does not change the model of a
session on another device, because the stored copy has no list of models. A voice
front end does not show which device runs a session, because the voice protocol
has no field for it.
