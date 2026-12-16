# History in tmux

Run `node migration/tools/tui-compare/scenarios/history/run.mjs record` on macOS with Node 22, tmux, and the built TypeScript workspace. It keeps two transcript lines and the request count after two agreeing runs. Move `root-screens.json` aside before recording again. Use `compare ts ts` to check the original. Replace either `ts` with the absolute path to the release `felan` or `felan-daemon` binary for that side. Without `FELAN_COMPARE_SLOT`, the case uses the fixed m1 comparison directory. Check for other session, CLI, ACP, or tmux comparison runs first. With an exclusively owned slot from 1 to 9, it uses that slot's session fixture root and can run beside comparisons on other slots.

The fixture holds the root's `/history` cursor request at the client socket. A second connection waits for a new branch frame before releasing the request. The terminal must show both the latest reply and the oldest entry, and the client must issue only one older-page request.

The standard catalog covers the same two views. From the repository root, set `FELAN_TUI_RUST_CLIENT` and `FELAN_TUI_RUST_DAEMON` to the release `felan` and `felan-daemon` binaries. Then run:

```sh
node migration/tools/tui-compare/run.mjs --host-config migration/session-cases/host.m1.json --scenario history-live-root --clients ts,rust --pair ts,ts
node migration/tools/tui-compare/run.mjs --host-config migration/session-cases/host.k4.json --scenario history-live-child --clients ts,rust --pair ts,ts
```

Repeat with `--pair ts,rust` to use the Rust daemon on the Rust side. The standard runner releases the reply after a screen or key action. The separate root case checks the ordering of the cursor request and the append at the daemon socket.
