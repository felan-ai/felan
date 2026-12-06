# Recorded ACP cases

Run from the worktree root on macOS with Node.js 22.23.4 and the existing TypeScript build. Wait for any session, CLI, ACP or TUI comparison to finish before starting. The runner launches the TypeScript clients in a sandbox with a private runtime.

```sh
node migration/tools/acp-compare/run.mjs record --refresh
node migration/tools/acp-compare/run.mjs compare --client ts
node --test migration/tools/acp-compare/compare.test.mjs
```

Use `--case NAME` to select one or more exchanges. `record` checks existing references without replacing them. `record --refresh` replaces a reference only when two TypeScript captures agree under the same rules as `compare`. The inputs stay in `scenarios/catalog.mjs`.

[Changes in the merged TypeScript build](merged-reference-changes.md) lists the changed exchanges and their first differences.
