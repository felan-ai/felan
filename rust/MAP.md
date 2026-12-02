# Port map

The plan and the claims. `rust-anything map --write` generates `PORT_MAP.md` with the measured state of unit crates.

## Goal

A standalone Rust Felan that behaves like the TypeScript original, reached in stages. The current stage ends at milestone M1: the Rust daemon runs the reference scenarios in an isolated namespace, the TypeScript client attaches to it, and frames, transcripts, store rows and model requests match the TypeScript daemon. Work stops there for a decision.

## Decisions

See `DECISIONS.md`: ADR-001 engine, ADR-002 protocol contract, ADR-003 cloud providers, ADR-004 JavaScript-only features, ADR-005 equivalence bar, ADR-006 formats, ADR-007 swap boundary, ADR-008 isolation, ADR-009 layout, ADR-010 dependencies, ADR-011 adapters, ADR-012 toolchain, ADR-013 changes on main, ADR-014 slice scope, ADR-015 crates and parallel work, ADR-016 coordinator isolation, ADR-017 declared differences, ADR-018 crates and unsafe, ADR-019 readiness descriptor, ADR-020 event batching.

## Units up to M1

State is `open`, `claimed`, or `done` with results. The session task list holds the live state during a run. This table is updated at each checkpoint.

| Key | Unit | Scope | Needs | State |
| --- | --- | --- | --- | --- |
| A1 | Protocol schema export and conformance cases | `rust/contract/protocol-v1/`, `rust/tools/protocol-contract/` | | done |
| A2 | Cargo workspace, decisions, glossary, rules | `rust/Cargo.toml`, `rust/*.md`, crate stubs | | done |
| A3 | Session comparison runner and reference transcripts | `rust/tools/session-compare/`, `rust/session-cases/` | | done |
| A4 | Command-line cases | `rust/app-cases/`, `rust/tools/cli-cases/` | | done |
| A5a | Research notes for the engine | `rust/research/engine/` | | done |
| A5b | Research notes for the daemon host | `rust/research/daemon/` | | done |
| B1 | `felan-protocol` | `rust/crates/felan-protocol/` | A1 | done |
| B3 | `felan-runtime` | `rust/crates/felan-runtime/` | | done |
| B4 | `felan-store` | `rust/crates/felan-store/` | | done |
| B5 | `felan-session` | `rust/crates/felan-session/` | | done |
| B6 | `felan-models` with the completions adapter | `rust/crates/felan-models/` | | done |
| B7 | First pure units through rust-anything | `rust/units/` | | done |
| C1a | `felan-agent` | `rust/crates/felan-agent/` | B6, A5a | done |
| C2 | `felan-tools` | `rust/crates/felan-tools/` | C1a, B3, A5a | done |
| C1b | `felan-extension` | `rust/crates/felan-extension/` | C1a, B1, B3, B5, A5a | done |
| C1c | `felan-engine` | `rust/crates/felan-engine/` | C1b, C2 | done |
| C6a | `felan-ext-background-bash` | `rust/crates/felan-ext-background-bash/` | C1b | done |
| C6b | `felan-ext-ask-user` | `rust/crates/felan-ext-ask-user/` | C1b | done |
| C6c | `felan-ext-tasks` | `rust/crates/felan-ext-tasks/` | C1b | done |
| C3 | `felan-daemon` target, ownership, IPC, admission | `rust/crates/felan-daemon/` | B1, B4, A5b | done |
| C5 | `felan-daemon` lifecycle, host config, provider traits | `rust/crates/felan-daemon/` | C3 | done |
| C4a | `felan-daemon` projection, history, UI vocabulary | `rust/crates/felan-daemon/` | C5, C1c | done |
| C4b | `felan-daemon` registry, broker, operations, and the binary | `rust/crates/felan-daemon/`, `rust/crates/felan-daemon-bin/` | C4a, C6a, C6b, C6c | done |
| M1 | Integration, comparison run, review, report | whole workspace | C4b, A3 | done, waiting for the user |

## Out of scope before the checkpoint

Responses, Codex and Anthropic adapters. Compaction. Remote connector. Windows IPC. Subagents and executions. Process panel operations. The other 23 extensions. Rust clients and TUI. Cloud host. Distribution.

## State at the M1 checkpoint (2026-12-02)

- Workspace: 15 crates, about 52,600 lines of Rust in `src`, 151 tests, format and lint clean.
- Session comparison: all nine cases match against the `felan-daemon` binary, with the three declared differences of ADR-017 printed on every run.
- The real TypeScript client attaches in JSON mode (case s09) and as the interactive TUI, which shows a build warning because the provider digest differs.
- `HANDOFF.md` lists what a new session needs to continue.

## Open questions

- ADR-017 is proposed and needs the user's approval: advertised operations, provider digest, client build probe.
- ADR-020: whether intermediate streaming snapshots are part of the contract.
- What a Rust host reports as its composition. The M1 binary derives provider module URLs from the TypeScript build in the checkout it was compiled from, so it only runs beside that checkout.
- Whether to continue past the checkpoint, and in which order.
