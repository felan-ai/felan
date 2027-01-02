# Workspace protocol

The session daemon owns Files, Changes, Terminal, and Browser. The protocol is
part of session protocol v1. The workspace stream does not use transcript
revisions. File contents, terminal data, and browser frames on the workspace
stream do not become stored session events. Workspace access is separate from
[session sharing](../user-guide/local-cli.md#sign-in-and-share-sessions).

## Channels

- On the owning device, the daemon advertises `workspace.open`,
  `workspace.send`, and `workspace.close` in the socket handshake. The daemon
  creates a channel for `workspace.open`. Only its socket can send or close
  that channel. The daemon delivers frames on that socket and closes its
  channels on disconnect. The authenticated local socket has control access
  regardless of the remote access setting.
- For a shared session, check the host's `workspace` capability for its
  advertised views and access level. Submit `workspace.open` as a signed-in
  requester. The accepted command ID names a private `workspace:<id>`
  Realtime topic for that requester and the host. The client joins as viewer
  and waits for host presence. Client and host send on `workspace.client`
  and `workspace.host` respectively. The daemon enforces the granted access
  on each call and closes idle or stalled channels. Use a new open command
  and channel after a lost connection.
- Both transports use the ordered messages, multipart frames, and credit
  acknowledgements in [`workspace-framing.ts`](../../packages/session-protocol/src/workspace-framing.ts).
  The [socket implementation](../../apps/daemon/src/daemon/workspace-socket.ts)
  and [Realtime host](../../apps/daemon/src/remote/workspace-realtime.ts)
  apply their respective queue and connection limits. A requester can have four
  Realtime streams on a host, including streams still joining. Each host can
  send at most 100 messages in a rolling second across its workspace streams.
  Each send has one delivery, for up to 200 events from host sends and their
  deliveries. The host reserves part of its budget for interactive replies and
  terminal echo. Under load it defers waiting browser frames first and combines
  queued terminal output without changing offsets. The browser has its own
  frame cap and keeps only the newest waiting image.

## Session lifetime and host integrations

An open local or remote channel keeps its session out of idle eviction, even
if the session is an empty draft. A channel can open without loading the
session. Viewer presence alone does not count as daemon work and does not
prevent a hold or stop. Normal idle rules apply after the last channel closes.

A host provider can declare `WORKSPACE_VIEWERS_SERVICE` from
`@felan-ai/daemon/provider` in its `requires` or `optional` list and read it
with `context.services.get(WORKSPACE_VIEWERS_SERVICE)`. `count(sessionId)`
returns the current number of open streams, including remote streams still
joining. `subscribe((sessionId, count) => ...)` reports changes, including
when the last stream closes. It does not replay current counts, and it
returns an unsubscribe function. The service exposes only session IDs and
counts. See the [provider contract](../../apps/daemon/src/daemon/workspace-viewers.ts).

## Methods

[`WorkspaceMethods` in `workspace.ts`](../../packages/session-protocol/src/workspace.ts)
is the authority for parameters, results, access requirements, and
`WORKSPACE_LIMITS`. Use the source for file and Git output bounds, terminal
limits, browser limits, and frame sizes. See the Realtime host above for
remote stream counts, rate limits, and idle and acknowledgement timeouts.

`view` grants access to Files, Git reads, file and Git watches, and the managed
browser's status and image stream. All terminal methods and events, including
`terminal.list`, `terminal.read`, and live output, require `control`. Git actions,
commit message generation, and browser input also require `control`.

| Workspace area | Methods |
| --- | --- |
| Files | `files.list`, `files.read`, `files.find`, `files.resolve` |
| Changes | `git.repositories`, `git.status`, `git.diff`, `git.log`, `git.branches`, `git.commitFiles`, `git.commitDiff`, `git.pullRequestUrl`, `git.commitMessage`, `git.action` |
| File and Git watches | `watch.start`, `watch.stop` |
| Terminal | `terminal.open`, `terminal.list`, `terminal.read`, `terminal.write`, `terminal.resize`, `terminal.close` |
| Browser | `browser.status`, `browser.attach`, `browser.detach`, `browser.send` |

Paths in Files are relative to the session folder. Git paths are relative to the
repository root. Before sending `git.repositories` or a `repository` parameter,
check for `workspace.repositories` in the shared host's `capabilities.features`
or the local `hello` reply's `features`. `WorkspaceClient.features` exposes the
advertised features and the client rejects these calls locally if the flag is
absent. The flag does not grant workspace access.

`git.repositories` checks up to 200 direct children with `.git` markers in
directory name order. It returns the worktrees it verifies before the scan times
out. It does not list the session folder itself or symbolic links. A worktree
needs its own `.git` directory or Git's linked worktree metadata that points
back to it.
Pass an entry's `path` as `repository` to scope any other Git method to that
worktree. Leave it out to use the Git repository of the session folder as before.

Files rejects paths into `.git`, including through symbolic links. `git.diff`
requires a path and a staged or unstaged side that
`git.status` currently reports. `git.commitDiff` requires a path that
`git.commitFiles` reports for that commit and uses the rename source from that
list.

Read-only file and Git calls can share a canonical folder resolution for up to
five seconds. The runtime object, runtime cwd, and requested folder must match.
Move, rebind, or close discards the resolution. A request still checks its paths
against the canonical root. The runtime listing helper inspects the requested
directory and its children together and pipes the entry names to Git in the
runtime, so it does not need stdin support on `AgentRuntime.exec`.

Each remote stream can run two file or Git reads alongside `watch.start`.
Requests that need ordering, such as a Git action or `watch.stop`, wait for those
calls and their replies. Without a native watch, each active watcher runs one
fingerprint command two seconds after the previous check finishes. An unchanged
fingerprint does not start a Git metadata read.

Session Git metadata reports the branch, worktree status and divergence from
upstream without refreshing the index. The daemon reads it when a root session
opens or moves, after a tool finishes, when a workspace watch starts or reports
a change, or when an attach, snapshot, list or publication needs a value last
checked at least five seconds ago. Requests use the cached value while the read
runs in the background. Listing an evicted session does not restore it to read
Git metadata. The daemon does not poll idle sessions for Git metadata. A plain
folder has no Git block. If a repository appears in a watched folder, the next
reported change can publish its first Git block. The daemon sends
`repository: false` to clear a block it already sent. If Git metadata is ready
when a move finishes, the local folder change carries it. Otherwise a small
Git event follows the folder change. If you switch branches in your own
terminal, the chip updates when the active workspace watch reports the change.
If nobody is watching, the chip updates on the next refresh, including when a
viewer starts watching again. The Changes tab always reads the current state
and change count with `git.status`. Workspace Git reads disable fsmonitor,
optional locks and lazy fetches, and disallow Git transports as a fallback for
older Git versions.
An explicit status read still uses the repository's configured clean filters.
File and Git reads, watch startup, and watch polling use `AgentRuntime.passive`
when the runtime supports it, regardless of the channel's access level.
The daemon keeps its own passive scope and forwards the call to the underlying
runtime so adapters can handle reads without credentials. Control methods do
not use it.

The daemon only attaches to the managed browser reported by that session's
runtime.

Session moves and worktree operations use the remote command queue instead of
the live channel. For `session.move`, `session.move.cancel`,
`host.worktrees.list`, `host.worktrees.create`, and `host.worktrees.remove`, see
[`publication.ts`](../../packages/session-protocol/src/publication.ts) and the
[daemon's remote command checks](../../apps/daemon/src/remote/commands.ts).
For the `off`, `view`, and `control` setting, see
[Workspace access from other devices](../user-guide/local-cli.md#workspace-access-from-other-devices).
