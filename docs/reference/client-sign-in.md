# Client sign-in file

Felan Code stores its client sign-in in `<agentDir>/sign-in.json`. The macOS
Swift client can use the same file when it uses the same agent directory. The
default is `~/.felan`. Use `FELAN_AGENT_DIR` to override it. The TUI uses
`<dir>/client/sign-in.json` when it runs with `--daemon-runtime <dir>`.

The file contains user credentials. It is separate from the daemon's machine
credential and model-provider credentials. Do not log, commit, or share it.
On POSIX, the TypeScript client creates a missing agent directory with mode
`0700` and writes the file with mode `0600`. It does not change the mode of an
existing agent directory.

## Version 1

The [TypeScript store](../../apps/felan/src/client/account/store.ts) reads one
UTF-8 JSON object. It ignores non-regular files and files larger than 32,768
bytes. Version 1 does not allow extra fields at any level.

| Field | Value |
| --- | --- |
| `version` | The number `1` |
| `device.id` | UUID for this agent directory. It stays the same on normal sign-out |
| `signIn` | Omit this object when signed out |
| `signIn.apiUrl` | Canonical Felan API origin, such as `https://app.felan.ai`, without a trailing slash, credentials, path, query, or fragment |
| `signIn.user` | Object with a UUID `id`, plus optional `email` and `name` strings |
| `signIn.accessToken` | Short-lived bearer token |
| `signIn.expiresAt` | Access token expiry in Unix epoch milliseconds |
| `signIn.refreshToken` | Rotating refresh token |

The store does not save browser device codes or the machine credential. If the
file is missing, invalid, or has an unknown version, treat it as signed out. Do
not use its tokens or rewrite it while reading. Upgrade the client to use a newer
format. If you explicitly start a new sign-in, the TypeScript client replaces
an unreadable or unsupported file with a version 1 file and a new device ID
before it requests a browser code.

## Refresh and write rules

The [account client](../../apps/felan/src/client/account/index.ts) refreshes when
the access token has less than 60 seconds left. On HTTP 401 it gets a fresh
token and retries the request once. The server rotates the refresh token, so
every client that writes must use the same lock, including for sign-in and
sign-out:

1. Use the `sign-in.json.lock` directory next to the file in the resolved agent
   directory. Use the same protocol as [`acquireLocalFileLock`](../../apps/daemon/src/lock.ts):
   an atomic directory lock with a 5-second mtime heartbeat interval and a
   10-second stale threshold. A process-local mutex does not coordinate clients.
2. Read the file again under the lock. Reuse a still-valid token if another
   client already refreshed it. Never refresh with a token from a pre-lock read.
3. Keep the lock through the refresh request and the write. Replace the access
   token, expiry, and refresh token together. Write a new `0600` temporary file
   in the same directory and atomically rename it over `sign-in.json` while
   the lock is still valid. Then release the lock.

If the refresh endpoint returns `invalid_grant`, the TypeScript client removes
`signIn` and keeps `device`. Sign-out also removes `signIn`, even if the request
to revoke the sign-in on Felan fails. It does not unpair the daemon.

When `/remote logout` stops sharing, the client uses the device endpoint to
revoke the daemon's host entry, if known, before revoking its own device entry.
It then clears `signIn` under the same lock without calling the sign-out
endpoint. It also clears the local sign-in and unpairs the daemon if those
platform requests fail.

## Platform endpoints

The client talks directly to the Felan API origin and sends request bodies as
JSON. The daemon does not handle these requests. See the
[`@felan-ai/session-protocol` client API](../../packages/session-protocol/src/client-api.ts)
for `CLIENT_API_PATHS`, request and response schemas, and validation rules.

| Method and path | Purpose and credentials |
| --- | --- |
| `POST /api/v1/clients/sign-ins` | Start browser sign-in. Include the daemon's registration as `machine` to also share the machine. No access token |
| `POST /api/v1/clients/sign-ins/poll` | Poll for approval. Send the device code in the body. The reply carries the tokens and, when sharing was approved, the machine credential |
| `POST /api/v1/clients/tokens` | Refresh. Send the refresh token in the body |
| `POST /api/v1/clients/sign-out` | Revoke the sign-in. Send the refresh token in the body |
| `POST /api/v1/clients/database-tokens` | Obtain a short-lived database token for shared sessions. Bearer access token |
| `GET /api/v1/me/sessions` | List sessions with `limit` and `cursor` pagination. Bearer access token |
| `POST /api/v1/me/commands` | Send a command to a shared session. Bearer access token |
| `GET /api/v1/me/devices` | List devices. Bearer access token |
| `DELETE /api/v1/me/devices/{id}` | Revoke a device by device ID or daemon host ID. Bearer access token |

A client hands a machine credential from the poll reply to its daemon with
`remote.configure { action: 'login', apiUrl, credential }` over the local socket
and never stores it.

The TUI opens shared sessions with the same account it uses for the session
list. It waits until you open a shared session to request a database token.
It uses the database connection to read the current state and follow updates.
Remote commands go through the Felan API and require support from the session's
host. Signing out or changing accounts closes the shared session connection.
See [Resume a session](../user-guide/local-cli.md#resume-a-session) for the
available commands and reasons a session can be read-only.
For live Files, Changes, Terminal, and Browser, see the
[workspace protocol](workspace-protocol.md) and the daemon's
[workspace access setting](../user-guide/local-cli.md#workspace-access-from-other-devices).

If the sign-in start endpoint returns HTTP 404, 405, or 501, the client reports
that the server does not support client sign-in yet.
