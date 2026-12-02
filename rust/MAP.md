# Port map

The plan and the claims. `rust-anything map --write` generates `PORT_MAP.md` with the measured state of unit crates.

## Goal

A standalone Rust Felan that behaves like the TypeScript original, reached in stages. The current stage ends at milestone M1: the Rust daemon runs the reference scenarios in an isolated namespace, the TypeScript client attaches to it, and frames, transcripts, store rows and model requests match the TypeScript daemon. Work stops there for a decision.

## Decisions

See `DECISIONS.md`: ADR-001 engine, ADR-002 protocol contract, ADR-003 cloud providers, ADR-004 JavaScript-only features, ADR-005 equivalence bar, ADR-006 formats, ADR-007 swap boundary, ADR-008 isolation, ADR-009 layout, ADR-010 dependencies, ADR-011 adapters, ADR-012 toolchain, ADR-013 changes on main, ADR-014 slice scope, ADR-015 crates and parallel work.

## Units up to M1

State is `open`, `claimed`, or `done` with results. The session task list holds the live state during a run. This table is updated at each checkpoint.

| Key | Unit | Scope | Needs | State |
| --- | --- | --- | --- | --- |
| A1 | Protocol schema export and conformance cases | `rust/contract/protocol-v1/`, `rust/tools/protocol-contract/` | | open |
| A2 | Cargo workspace, decisions, glossary, rules | `rust/Cargo.toml`, `rust/*.md`, crate stubs | | done |
| A3 | Session comparison runner and reference transcripts | `rust/tools/session-compare/`, `rust/session-cases/` | | open |
| A4 | Command-line cases | `rust/app-cases/`, `rust/tools/cli-cases/` | | open |
| A5a | Research notes for the engine | `rust/research/engine/` | | open |
| A5b | Research notes for the daemon host | `rust/research/daemon/` | | open |
| B1 | `felan-protocol` | `rust/crates/felan-protocol/` | A1 | open |
| B3 | `felan-runtime` | `rust/crates/felan-runtime/` | | open |
| B4 | `felan-store` | `rust/crates/felan-store/` | | open |
| B5 | `felan-session` | `rust/crates/felan-session/` | | open |
| B6 | `felan-models` with the completions adapter | `rust/crates/felan-models/` | | open |
| B7 | First pure units through rust-anything | `rust/units/` | | open |
| C1a | `felan-agent` | `rust/crates/felan-agent/` | B6, A5a | open |
| C2 | `felan-tools` | `rust/crates/felan-tools/` | C1a, B3, A5a | open |
| C1b | `felan-extension` | `rust/crates/felan-extension/` | C1a, B1, B3, B5, A5a | open |
| C1c | `felan-engine` | `rust/crates/felan-engine/` | C1b, C2 | open |
| C6a | `felan-ext-background-bash` | `rust/crates/felan-ext-background-bash/` | C1b | open |
| C6b | `felan-ext-ask-user` | `rust/crates/felan-ext-ask-user/` | C1b | open |
| C6c | `felan-ext-tasks` | `rust/crates/felan-ext-tasks/` | C1b | open |
| C3 | `felan-daemon` target, ownership, IPC, admission | `rust/crates/felan-daemon/` | B1, B4, A5b | open |
| C5 | `felan-daemon` lifecycle, host config, provider traits | `rust/crates/felan-daemon/` | C3 | open |
| C4a | `felan-daemon` projection, history, UI vocabulary | `rust/crates/felan-daemon/` | C5, C1c | open |
| C4b | `felan-daemon` registry, broker, operations, and the binary | `rust/crates/felan-daemon/`, `rust/crates/felan-daemon-bin/` | C4a, C6a, C6b, C6c | open |
| M1 | Integration, comparison run, review, report | whole workspace | C4b, A3 | open |

## Out of scope before the checkpoint

Responses, Codex and Anthropic adapters. Compaction. Remote connector. Windows IPC. Subagents and executions. Process panel operations. The other 23 extensions. Rust clients and TUI. Cloud host. Distribution.

## Open questions

- Which identity and version values the Rust daemon must report so the TypeScript client attaches instead of replacing it. A3 documents the checks.
