# Contributing

This branch is the Rust port of Felan. It holds no TypeScript workspace. The TypeScript original is developed on `main`, and its contribution guide is `CONTRIBUTING.md` there.

## Setup

Use the Rust toolchain named in `.github/workflows/rust.yml` and Node.js 22.23.4. `cargo build` and `cargo test` need only Rust.

The comparisons with the original need a built checkout of it at the commit in `migration/ORIGINAL`:

```sh
node migration/tools/original/setup.mjs
```

The command makes the directory `original/`, which git ignores, installs the original's packages with pnpm 9.15.5 and builds it.

## Rules

- `AGENTS.md` says what the branch holds. `crates/AGENTS.md` has the rules for Rust code and the cargo commands. `migration/AGENTS.md` has the rules for comparing with the original.
- Check a change with `node migration/tools/verify/run.mjs fast`, and before a commit with `node migration/tools/verify/run.mjs affected`. `migration/tools/verify/README.md` describes the tiers.
- A difference from the original is fixed or recorded in `migration/INCOMPATIBILITIES.md`. A defect found on the way goes into `migration/BUGS.md`.
