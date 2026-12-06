# Restart in the terminal

Use Node 22.23.4, tmux and the merged TypeScript build. Run from the Rust worktree. Check `ps` for the session, CLI, ACP and TUI comparison runners before each run. Wait for them to exit. These scenarios use the CLI comparison's three-extension host and sandbox.

```sh
node migration/tools/tui-compare/scenarios/restart/run.mjs record \
  --scenario relaunch --scenario refused --scenario no-hold
```

The recorder refuses to replace an existing file. To check a recording, replace `record` with `compare`. Add `--client-cmd /absolute/path/to/felan` for the Rust client and `--daemon-cmd /absolute/path/to/felan-daemon` for the Rust daemon. Without those flags the runner uses TypeScript for each side. Set `FELAN_C7_TMUX` to an absolute tmux path if it is not installed at `/opt/homebrew/bin/tmux`.

The active scenarios type `/daemon restart` and `/restart` with a provider response gated. They record the waiting notice and the reply under the replacement's identity and check the run ID. The refusal scenario leaves a question open in another session, then checks the retry notice in the current terminal. The no-hold scenario dismisses the interruption confirmation and checks that the daemon did not receive a restart request.

Use `record --scenario in-place` to check the original with `/daemon restart`. It has no reference yet. In the current fixture the original sends `hold` and `drain`, displays `Daemon restarted`, then reports that it is reconnecting. The fixture sees no hello from a replacement and no second provider request.
