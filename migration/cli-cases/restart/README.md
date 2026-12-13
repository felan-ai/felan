# Daemon restart cases

Run this from the Rust worktree with Node 22.23.4 and the merged TypeScript build. Check `ps` for the session, CLI, ACP and TUI comparison runners before each command. Wait for them to exit. The cases share the CLI comparison's isolated runtime and macOS sandbox.

Record the new cases from TypeScript:

```sh
node migration/cli-cases/restart/run.mjs record \
  --only control-only --only active --only lost --only refused --only force --only no-hold
```

The recorder refuses to replace an existing reference. To record again, move a copy of the old reference aside before recording and compare the two files. Change `record` to `compare` to check a recording. Add `--client-cmd /absolute/path/to/felan` to use the Rust client. Add `--daemon-cmd /absolute/path/to/felan-daemon` to use the Rust daemon. Use `--self` with a Rust client and no daemon command to check the launch path without an override. Without those flags the runner uses TypeScript for each side.

The provider waits for a release signal while the restart reaches the daemon. The control-only case keeps the provider gated past the hello deadline and checks that the daemon sends the hold reply before closing the connection. The IPC gate can drop the hold reply or mask hold support without replacing the daemon's socket. The cases record the restart modes, selected control reply fields, command output without instance IDs, the replacement identity check and the original run's state. The provider evidence records whether the continuation request received the saved tool result and the daemon's continuation notice.

When a Rust client launches a TypeScript replacement, the redirect launcher passes the fixture's `NODE_OPTIONS` preload to the daemon wrapper. The preload replaces the account paths with fixture paths before the daemon validates its target. The TypeScript client's socket redirect is separate and does not go through the Rust client.

The existing idle, absent and force cases stay in the CLI comparison catalog. Compare them by selecting `--only daemon-restart-running`, `--only daemon-restart-absent` or `--only daemon-restart-force` with `migration/tools/cli-compare/run.mjs`. These cases need the CLI recordings from the merged TypeScript build.
