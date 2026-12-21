# ADR 0057: Sign clients in per device and pair through the sign-in

> Status: Accepted
> Date: 2026-12-21
> Deciders: Felan maintainers
> Related: [ADR 0054](0054-run-felan-voice-as-its-own-background-client.md), [ADR 0056](0056-share-every-session-when-a-machine-pairs.md), felan-platform ADR 0040 and ADR 0047, [step 2 plan](../research/felan-system-map.html#decisions) (D11)

## Context

The TUI, voice and the Mac app need to list your sessions on other machines and
on your teams' cloud agents. Only a browser can sign in as a user today. The
REST API accepts team keys and leaves out sessions on personal machines.

The daemon holds a machine credential from browser pairing. felan-platform
ADR 0040 limited it to one machine and rejected a user session held by the
daemon.

A separate client sign-in next to pairing would mean two commands and two
browser approvals. Someone who shares a machine nearly always wants to see
their other sessions too.

## Decision

The client library signs you in. The daemon takes no part in the sign-in or in
reading your sessions. Seeing sessions from other machines and cloud agents
needs only the sign-in. Pairing only shares this machine's sessions.

`/remote login` signs you in and asks one question: also share this machine's
sessions with your other devices? Yes is the default. The browser opens once.
With yes, the approval page also asks for the team, as pairing does today. The
client then asks the daemon to pair, as today, and approves the daemon's pairing
code with a one-time grant from that approval, using the chosen team. Pairing
itself does not change, and the daemon never holds the sign-in.

On a machine that is already paired, `/remote login` only signs you in.
`/remote logout` signs you out and asks whether to stop sharing this machine
too, which removes the machine credential as logout does today.

A machine nobody works at pairs without signing in, through a flag on
`/remote login` or through `host.json`.

The sign-in is a short-lived access token with a rotating refresh token. It can
read your sessions, receive their notifications and send them commands. The
library stores it in one owner-only file in the agent directory, separate from
the daemon's machine credential. The TUI and voice share it, and the Mac app
reads the same file. The file has a version field, because the Swift client
reads it too.

If the platform has no client sign-in, the client says so and pairing works as
today.

## Alternatives considered

- Two commands, each with its own browser approval.
- One approval that issues both credentials at once. It changes both the
  sign-in and the pairing protocols.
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
- The sign-in file format is a contract between the TypeScript and Swift clients.
- The felan release goes first and checks for the platform's sign-in before
  using it.
