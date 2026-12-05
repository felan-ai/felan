# Migration from TypeScript to Rust

Everything in this directory exists only because Felan is being ported from TypeScript to Rust. Each part runs or reads the TypeScript original in `apps/` and `packages/`. The directory is deleted when the TypeScript build is retired.

The Rust product is outside it: the Cargo workspace at the repository root (`Cargo.toml`, `crates/`), the protocol contract in `contract/`, and the architecture decisions in `docs/rust/`. `cargo build` and `cargo test` at the repository root need only Rust.

## What is here

| Path | What it is |
| --- | --- |
| `MAP.md` | The units of the port and their state. |
| `HANDOFF.md` | Where the work stands and how to continue it. |
| `RULES.md`, `AGENTS.md` | Working rules for the port and for the comparison scenarios. |
| `INCOMPATIBILITIES.md` | Every accepted difference between the Rust build and the TypeScript build. |
| `PORT_MAP.md` | Which TypeScript module became which crate. |
| `research/`, `docs/`, `prompts/` | Notes, the plan and reports, and the task descriptions given to subagents. |
| `units/` | Stand-alone crates from the first stage of the port. They are not workspace members. |
| `session-cases/` | Scenarios and recordings of the daemon protocol, recorded from the TypeScript daemon. |
| `cli-cases/`, `acp-cases/`, `app-cases/` | Recordings of the command line, the ACP agent and the application entry points. |
| `tools/session-compare` | Records the TypeScript daemon and compares a daemon with the recordings. |
| `tools/cli-compare`, `tools/acp-compare` | The same for the command line and for ACP. |
| `tools/tui-compare` | Runs the TypeScript and the Rust terminal client side by side in tmux and compares the screens. |
| `tools/protocol-contract` | Derives `contract/protocol-v1` from the TypeScript session protocol. |
| `tools/perf-compare`, `tools/client-perf`, `tools/perf-audit` | Performance of the Rust build against the TypeScript build. |
| `tools/verify` | Runs every check of the port on one commit. |
| `tools/linux-check`, `tools/windows-check` | Build, tests and comparisons in a Linux container, and a type check for Windows. |
| `tools/cli-cases` | Inputs and the isolation check for the first-stage unit recordings. |

Migration material also sits inside the crates, beside the data it produces:

- Node scripts named `record*.mjs`, `generate*.mjs`, `reference.mjs` and similar under a crate's `cases/` or `tests/` directory record test data from the TypeScript original.
- Tests marked `#[cfg_attr(not(feature = "migration"), ignore = ...)]` run the TypeScript original or read files outside `crates/` and `contract/`. `crates/AGENTS.md` has the rule.

## Running the migration checks

All of them need Node.js 22.23.4, `pnpm install` and a built TypeScript workspace at the commit the recordings were made from.

```sh
cargo test --workspace --features migration   # Rust tests, including those that run the TypeScript original
migration/tools/verify/run.sh                  # every comparison, one after the other
```

Each tool's `README.md` has its own commands. Run one comparison at a time.

## At the switch

When the TypeScript build is retired, delete this directory, the recorder scripts in the crates and the tests marked with the `migration` feature. Before that, decide which recordings become permanent tests of the Rust build. A marked test that only replays a recording can keep running if its data moves into the crate.
