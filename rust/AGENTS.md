# Rust port

This directory holds the Rust port of Felan. The TypeScript code in `apps/` and `packages/` is the reference and stays unchanged unless a task says otherwise. Read `DECISIONS.md`, `GLOSSARY.md` and `RULES.md` before writing code. They are binding.

## Where to work

- The only checkout to write to is `/Users/milkoslavov/workspace/felan-ai/felan-rust`. A session may start in another directory, so pass absolute paths under this worktree to every tool and `cd` there in every shell command.
- Never write to `/Users/milkoslavov/workspace/felan-ai/felan`, `~/.felan`, or any path outside this worktree, except scratch files under `/tmp` and your own `CARGO_TARGET_DIR`.
- A task owns the files named in its scope. Do not edit `rust/Cargo.toml`, `rust/DECISIONS.md`, `rust/GLOSSARY.md`, `rust/MAP.md`, or another task's crate. You may edit your own crate's `Cargo.toml`. If you need a new third-party crate, add it there and name it in your result. If you need a change in another crate, do not make it. Describe the need in your result.
- Depend only on workspace crates whose owning tasks are complete. A crate that another task is still editing may not compile.
- Do not commit. The coordinating session commits after it has checked a task.

## The daemon on this machine

- A production Felan daemon runs on this machine and must not be touched. Its socket path comes from the real account, so `HOME` or `TMPDIR` overrides do not protect it.
- Never run `felan`, a daemon, or a client without an explicit isolated runtime directory under a fresh `/tmp` directory, with `HOME` and `FELAN_AGENT_DIR` pointed into that directory. For the TypeScript client this is `--daemon-runtime <dir>`. For a daemon this is a serialized `isolated` target.
- Never run `felan daemon stop`, `restart` or `start`, `felan update`, or any command that can reach the production namespace.
- Stop every process you start and remove your `/tmp` directories when done.

## Porting rules

- A port keeps behavior, including known bugs. Do not fix, improve or simplify while porting. Report suspected bugs in your result.
- Expected results come from running the original. Do not write an expected value by hand, and do not edit a recorded case to make a port pass.
- Pi sources are readable JavaScript with type declarations under `node_modules/.pnpm/@earendil-works+pi-*@1.7.0*/node_modules/@earendil-works/*/dist`.
- The TypeScript workspace is already built. Do not run `pnpm build` or `pnpm install`. Several tasks share this checkout and a rebuild deletes `dist` under them.
- Write output that is compared with the original through the JSON writer in `felan-protocol`. See `RULES.md`.
- `unsafe` is denied workspace-wide. Use a safe wrapper from `nix` or `rustix` for system calls. If no safe wrapper exists, do not add an obscure crate to hide the `unsafe`. Stop and describe the need in your result. ADR-018 and ADR-019 list the two approved exceptions.
- A new third-party crate must be widely used and actively maintained. Check its download count and repository on crates.io before adding it, and name it in your result.
- Return errors where the original returns or throws. `unwrap`, `expect` and `panic!` are only for states the original also treats as impossible.
- Default to no comments. Add one only when the reason is not obvious from the code. Never mention a task or ticket in a comment. Write prose in plain sentences without em dashes.

## Commands

Run these from `rust/`. Use your own target directory so parallel builds do not block each other.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/<your-task-key>
cargo-fmt fmt -p <crate>
cargo-clippy clippy -p <crate> --all-targets -- -D warnings
cargo test -p <crate>
```

Use `cargo-fmt fmt` and `cargo-clippy clippy`, not `cargo fmt` and `cargo clippy`. The cargo subcommand form resolves to an older rustup toolchain on this machine.

If cargo output looks summarized or cut off, call `/opt/homebrew/bin/cargo` by its absolute path. A command rewriter shortens the output of plain `cargo` commands.

Parse compared JSON with `felan_json::parse` and write it with `felan_json::to_string`. `felan-json` is complete and any crate may depend on it.

Tests that need Node helpers may call `node` on scripts inside your own scope. They must skip with a clear message when `node` or the built TypeScript `dist` is missing.
