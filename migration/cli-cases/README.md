# Recorded CLI cases

Run from the worktree root on macOS with Node.js 22.23.4 and the existing TypeScript build. Wait for any session, CLI, ACP or TUI comparison to finish before starting. The CLI runner uses a private fixture directory and a sandbox. Do not run these inputs against an installed CLI.

```sh
node migration/tools/cli-compare/run.mjs record --refresh
node migration/tools/cli-compare/run.mjs compare --client ts
node --test migration/tools/cli-compare/compare.test.mjs
```

Pass `--only NAME` to select one or more cases. `record` checks existing cases without replacing them. `record --refresh` replaces a reference only when two TypeScript captures agree under the same rules as `compare`. It leaves an existing `input.json` unchanged. The command also covers the [application cases](../app-cases/README.md).

[Changes in the merged TypeScript build](merged-reference-changes.md) lists the changed cases and their first differences.
