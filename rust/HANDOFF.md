# Handoff at the M1 checkpoint

Written on 2026-12-02 for a session that continues the port. It points to files and repeats nothing from them. Load the `rust-anything` skill and the `ultracode` skill before continuing.

## Where the port stands

- All 22 tasks up to M1 are done. `MAP.md` has the table and the open questions.
- The thin slice works end to end: `felan-daemon` runs the nine cases in `rust/session-cases/` and matches the TypeScript daemon with three declared differences (ADR-017, proposed).
- The user ended the checkpoint on 2026-12-02 and told the coordinating session to continue and decide for itself (ADR-021). `MAP.md` has the units after M1. `INCOMPATIBILITIES.md` records every accepted difference.

## Check the state

Run from `rust/`, one command at a time. `AGENTS.md` explains the cargo command forms.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/parent
cargo-fmt fmt --all --check
cargo-clippy clippy --workspace --all-targets -- -D warnings
/opt/homebrew/bin/cargo test --workspace
/opt/homebrew/bin/cargo build -p felan-daemon-bin
```

Then from the worktree root:

```sh
node rust/tools/session-compare/run.mjs compare --daemon ts
node rust/tools/session-compare/run.mjs compare --daemon-cmd /tmp/felan-rust-target/parent/debug/felan-daemon
node rust/tools/protocol-contract/check-ts.mjs
```

The comparison runner uses one fixed `/tmp` directory. Never run two comparisons at once.

## What is not done

- `DECISIONS.md` ADR-014 lists what the slice leaves out.
- `crates/felan-engine/README.md` has the not-ported list for the engine.
- `crates/felan-extension/README.md` lists the registrations left out.
- `crates/felan-daemon/src/commands.rs` lists the 11 operations implemented. The TypeScript daemon advertises 53.
- `crates/felan-ext-background-bash` and the daemon projection modules have no map from each TypeScript test to a Rust test.
- Linux and Windows have not been run. Everything was verified on macOS arm64.

## Known traps

- `RULES.md` holds the port rules. Read `AGENTS.md` before starting a daemon or a client.
- The M1 binary resolves its installation from the checkout it was compiled in (`crates/felan-daemon-bin/src/main.rs`). It is a comparison stand-in, not a distributable daemon.
- Subagents ran out of turns in six of 22 tasks before M1 and in about a third of the tasks after it. Tell each task to stop adding features by turn 80, to run the full checks before anything optional, and to reserve its last turns for closing the task record. Resume a subagent that stopped early with an ordered list.
- Implementation subagents ran on `openai-codex/gpt-6.2-astra` until 2026-12-02. The user then switched them to `openai-codex/gpt-6.2-sol` for every task launched after that.
