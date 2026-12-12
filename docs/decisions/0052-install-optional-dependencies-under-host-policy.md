# ADR 0052: Install optional dependencies under host policy

> Status: Accepted
> Date: 2026-12-12
> Deciders: Felan maintainers
> Related: [Runtime dependencies](../reference/runtime-dependencies.md), [runtime and security](../concepts/runtime-and-security.md#dependency-installation)

## Context

The first-run checklist asked a new user to make decisions about optional
extensions before they understood what those extensions did. It stood between
the user and their first session. Meanwhile, `host.json` accepted
`policy.dependencyInstalls`, but no code read it to decide whether to install.

## Decision

Remove the checklist and make the daemon's setup manager responsible for
managed installs. The packaged configuration sets `policy.dependencyInstalls`
to `allow`; hosts that omit it use `ask`. `allow` permits automatic installation
of pinned, verified dependencies. `ask` requires approval through an eligible
local console, including an explicit install request in `/dependencies`.
`deny` blocks installation even on explicit request. An extension can request
installation on first use, but neither an extension nor a client gains install
authority by asking. `FELAN_DEPENDENCY_INSTALLS` in the daemon's launch
environment can tighten the configured policy and never loosen it; the test
runner sets it to `deny` so that tests never start a real installer.

Start RTK in the background at daemon start under `allow`. Request MarkItDown
and `agent-browser` when they are first needed. Detect Claude Code and
background process utilities without installing them. Use `/dependencies` to
inspect status, install or retry, and change extension enablement.
Serve add-on status through the separately advertised `host.setup.status`
operation so clients built against the earlier catalog keep working.

## Alternatives Considered

- Keep the startup checklist. It makes consent conspicuous, but asks users to
  decide before they know whether they need any of the features.
- Require manual installation for every dependency. It avoids downloads by
  default, but interrupts the first use even on hosts that permit managed
  installs.

## Consequences

- This replaces the startup checklist in the getting-started and runtime
  dependency guides, and the rules in `apps/felan/AGENTS.md` and the runtime
  and security guide that prohibited installation during startup or a model
  tool call.
- An install can use host resources after startup or delay the first tool call
  that needs it. Requests share a single install per dependency. A failure or
  refusal is remembered until retry or daemon restart; lack of a local console
  is not treated as refusal.
- Dependencies installed by Felan are host-only. Sessions running elsewhere
  must use dependencies already provided by their runtime or degrade safely.
