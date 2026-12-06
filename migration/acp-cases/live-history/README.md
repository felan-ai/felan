# ACP session load during an append

Run `node migration/acp-cases/live-history/run.mjs record` on macOS with Node 22 and the built TypeScript workspace. It records text updates through the `session/load` response twice. Move `exchange.json` aside before recording again.

Use `compare ts ts` to check the recording. Replace either `ts` with the absolute path to the release `felan-acp` or `felan-daemon` binary for that side. The case uses the fixed m1 comparison directory. Check for other session, CLI, ACP, or tmux comparison runs first.

The fixture gives the attach snapshot 260 entries. A macOS test library holds the first cursor request on the isolated daemon's socket. A second connection appends to the session and waits for its branch frame before releasing the cursor request. The editor must receive the oldest entry and a successful load response.

This case is outside the standard ACP catalog. Its editor steps can gate the provider, but they cannot hold a daemon IPC request or issue the concurrent prompt on a second daemon connection.
