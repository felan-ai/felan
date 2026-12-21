# ADR 0056: Share every session when a machine pairs

> Status: Accepted
> Date: 2026-12-21
> Deciders: Felan maintainers
> Related: [ADR 0057](0057-sign-clients-in-per-device-and-pair-through-the-sign-in.md), felan-platform ADR 0040 and ADR 0046, [step 2 plan](../research/felan-system-map.html#decisions) (D8, D10), [first upload measurement](../research/remote-first-upload.md)

## Context

A paired daemon has a machine setting, `share: all | on-request`. Every install
has `on-request` saved (`apps/daemon/src/remote/state.ts`), so a session reaches
your other devices only after you run `/remote on` for it at the machine. You
find out that you forgot when you are away from the machine.

Step 2 of the plan gives every signed-in client the stored copy that the web
app reads. A session that was never shared is missing from all of them.

Switching a machine to `all` uploads the history of every session loaded in
the daemon (`apps/daemon/src/remote/connector.ts`, `applySharing` and
`backfill`). A session that is not loaded uploads the next time it is opened.
After a restart nearly every session is unloaded.

A measurement with 1,000 and 5,000 loaded sessions found that publication is
serial and had no failures, but preparing the uploads blocked the daemon's
event loop for 4.6 s and 25.8 s.

## Decision

When pairing completes on a machine that had no machine credential, the daemon
sets the machine to `share: all`. Sessions loaded in the daemon upload at once
through the existing path. Every other session uploads the next time it is
opened at the machine and stays current from then on. A `share` value in
`host.json` still takes precedence.

A machine that is already paired keeps its setting. `/remote share all`
switches it.

After pairing, the TUI says that every session on this machine is shared and
that `/remote share on-request` changes it. `/remote off` still stops sharing
one session.

The pairing request and reply do not change. The daemon decides the default,
and the platform's pairing page only describes it (felan-platform ADR 0046).

The daemon prepares uploads in bounded slices and yields to the event loop
between them, so a large store cannot stall it. It adds no request rate limit.

## Alternatives considered

- Keep sharing on request. Sessions stay invisible on other devices until
  someone shares them at the machine.
- Upload every stored session when pairing completes, by reading each history
  from the session store or by restoring each session in turn. Older sessions
  would reach other devices without being opened first. It needs a read-only
  history path in the daemon or a full session runtime per session.
- Send the user's choice back in the pairing reply, upload older sessions
  newest first at a limited rate, and prompt machines that are already paired.
  This adds a contract between the two repositories and an upload scheduler.

## Consequences

- Felan stores a copy of every session used on a paired machine by default:
  prompts, replies and up to 4,096 characters of each tool output. Credentials
  are removed. Paths and other sensitive text are not. A review of what the copy
  removes and a security review come before the release.
- A session last used before pairing is missing from other devices until it is
  opened at the machine once. Reopen the second alternative if people report it.
- A machine paired through a platform deploy that still shows the old pairing
  wording shares its sessions without that page saying so. The TUI notice
  after pairing tells the user.
- The `/remote` help and the connector document change in the same release.
