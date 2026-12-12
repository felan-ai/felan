# ADR 0051: Retire Codebase Memory

> Status: Accepted
> Date: 2026-12-12
> Deciders: Felan maintainers
> Related: [ADR 0003](0003-cooperatively-recover-codebase-memory.md)

## Context

The Felan team no longer uses Codebase Memory. Keeping it as a built-in still
means maintaining a pinned native binary installer, background indexing, and
recovery across root sessions and subagents. Felan's standard file discovery and
search tools do not depend on the extension.

## Decision

Retire `@felan-ai/ext-codebase-memory`, its four model tools, its grep
augmentation, and `/codebase-memory`. Remove the managed install path without
changing Agent Core's public stdio runtime contract.

## Alternatives Considered

- Keep it as an opt-in built-in: this would retain the installer, package, and
  runtime maintenance for an unused integration.
- Leave a compatibility extension: old settings only need to remain readable;
  they do not need a package or tool to stand in for the retired feature.

## Consequences

- Existing `codebaseMemory` enablement and extension configuration are ignored.
  No migration is needed to load these settings.
- Managed binaries and caches already in agent storage are left in place.
- The active eval suite no longer runs Codebase Memory cases. Published results
  remain unchanged as historical evidence.
