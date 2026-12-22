# ADR 0057: Sign clients in per device and pair through the sign-in

> Status: Accepted
> Date: 2026-12-21, revised 2026-12-22
> Deciders: Felan maintainers
> Related: [ADR 0054](0054-run-felan-voice-as-its-own-background-client.md), [ADR 0056](0056-share-every-session-when-a-machine-pairs.md), felan-platform ADR 0040 and ADR 0047, [step 2 plan](../research/felan-system-map.html#decisions) (D11)

## Context

The TUI, voice and the Mac app need to list your sessions on other machines and
on your teams' cloud agents. Only a browser can sign in as a user today. The
REST API accepts team keys and leaves out sessions on personal machines.

The daemon holds a machine credential. felan-platform ADR 0040 limited it to
one machine and rejected a user session held by the daemon. Until this decision
the daemon got that credential from a browser approval it ran itself.

A separate client sign-in next to pairing would mean two commands and two
browser approvals. Someone who shares a machine nearly always wants to see
their other sessions too.

The first version of this decision, released in 0.45.1, kept the daemon's
pairing flow and let the client approve the daemon's code with a one-time grant
from the sign-in. That kept two device flows and the code that connects them.
Three people had ever paired a machine and one still used it, so the pairing
contract did not need to stay compatible. This revision replaces it.

## Decision

The client library signs you in. The daemon takes no part in the sign-in or in
reading your sessions. Seeing sessions from other machines and cloud agents
needs only the sign-in. Pairing only shares this machine's sessions.

There is one device flow, and the client runs it. `/remote login` signs you in
and asks one question: also share this machine's sessions with your other
devices? Yes is the default. The browser opens once. With yes, the client sends
the daemon's registration with the sign-in, and the approval page also asks for
the team. Felan's reply to the client then carries the machine credential next
to the sign-in. The client hands it to the daemon with `remote.configure` and
does not keep it. The daemon stores it and connects.

The daemon no longer runs a pairing flow and never holds the sign-in. It
reports its registration in `remote.status` so the client can send it.

On a device that is already paired, `/remote login` only signs you in.
`/remote logout` asks whether to stop sharing before it signs you out. Keeping
sharing only signs you out. Stopping sharing removes the pairing and the client
sign-in on the platform before the client clears the local sign-in and unpairs
the daemon. If platform removal fails or there is no sign-in, the client still
unpairs the daemon and tells the user to remove the device in Felan settings.

There is no way to pair without signing in. To share a machine nobody works
at, sign in with sharing, then run `/remote logout` and keep the machine
shared.

The sign-in is a short-lived access token with a rotating refresh token. It can
read your sessions, receive their notifications and send them commands. The
library stores it in one owner-only file in the agent directory, separate from
the daemon's machine credential. The TUI and voice share it, and the Mac app
reads the same file. The file has a version field, because the Swift client
reads it too.

If the platform has no client sign-in, the client says so. There is no other
way to pair.

## Alternatives considered

- Two commands, each with its own browser approval.
- Keep the daemon's pairing flow and approve its code with a one-time grant
  from the sign-in. This was the first version. It protected a pairing contract
  with one active user at the cost of a second flow, a grant and a fallback path
  in the client.
- A flag that pairs without signing in. It doubles the request and reply shapes
  for a case that signing out afterwards already covers.
- Let the daemon ask Felan for short-lived tokens for local clients. Clients then
  cannot reach other hosts while the daemon is stopped or unpaired, and the
  machine credential has to act as the user.
- Store the sign-in in the daemon's secret storage. The daemon would hold a user
  credential, which felan-platform ADR 0040 rejected.

## Consequences

- One command and one browser approval cover both cases on a workstation.
- Clients list your sessions while the daemon is stopped, unpaired or absent.
- A device now holds a user credential that is broader than the machine
  credential. Anyone who can read that file can read and command your sessions
  on every machine until the device is revoked. The platform lists one entry per
  device, and revoking it removes both the sign-in and the pairing
  (felan-platform ADR 0047).
- The machine credential passes through the client on its way to the daemon,
  over the local socket, as personal access tokens did before browser pairing.
  The client never stores it.
- Sharing does not complete if the client exits before you approve. Run
  `/remote login` again.
- The session protocol changes incompatibly (0.7.0): `remote.configure` takes
  the credential, `cancel_pairing` and the pairing status are gone, and the
  platform's pairing routes are removed. Clients and daemons from before this
  release cannot share a new machine. Machines that are already paired keep
  working.
- The sign-in file format is a contract between the TypeScript and Swift clients.
- The felan release goes first and checks for the platform's sign-in before
  using it.
