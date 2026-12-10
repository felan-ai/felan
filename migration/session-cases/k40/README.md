# Active tools after reopening a child session

Run these commands from the worktree root with Node 22.23.4, the built TypeScript workspace and a release build of `felan-daemon`. Run one comparison at a time. The recorder waits for the other comparison runners and uses an isolated runtime and a loopback provider.

```sh
node migration/session-cases/k40/record.mjs record ts
node migration/session-cases/k40/record.mjs compare ts
node migration/session-cases/k40/record.mjs compare /path/to/release/felan-daemon
```

Set `FELAN_COMPARE_ONLY` to a comma-separated list of recording names without `.json` to check a subset. Recording runs each case twice against TypeScript and refuses to replace an existing file. Both comparison modes use TypeScript to create the state before restart.

The allow-list cases start a child through `Agent`, close it, and replace its execution metadata with the stored profile after stopping the first daemon. The list includes a name that this host does not register. One case uses an OpenAI GPT model and the other uses a model whose normal tool set has `edit` and `write`.

The completed children use one tool-free turn or two turns. In the two-turn cases the first request calls `read` and the turn limit removes the tools from the second request. The held reviewer calls `read` on its first step, then the fixture restarts the daemon while the run is held. The recorder checks the restored snapshot before that reviewer finishes. Each case records every catalog entry's name and active flag, and the tool names the provider receives before and after the restart. Names are sorted because the comparison checks membership, not order.

The completed reviewer can use tools that its execution excluded once it opens for a manual prompt. The held reviewer still excludes those tools on its continued request. `allowChildren` is checked when an execution tries to spawn a child, not when the tool catalog is built.
