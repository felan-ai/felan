# Files left by an attach sweep

Run these commands from the worktree root with Node 22.23.4, the built TypeScript workspace and a release build of `felan-daemon`. Run one comparison at a time. The recorder waits for other comparison runners and gives each run a fresh isolated store. It configures a loopback model endpoint, checks that the daemon made no requests to it, and sends no prompts.

```sh
node migration/session-cases/k46/record.mjs record ts
node migration/session-cases/k46/record.mjs compare ts
node migration/session-cases/k46/record.mjs compare /path/to/release/felan-daemon
```

Recording runs each case twice against TypeScript and refuses to replace an existing recording. Comparison reads the saved recording and exits with an error if files or their contents differ. Set `FELAN_COMPARE_ONLY` to a comma-separated list of recording names without `.json` to check a subset.

- `explore-receipt` attaches to a registered parent with a completed `explore` child and no existing receipt. It checks that the daemon sees the child's usage, then records the parent's savings directory after detach and stop.
- `writer-compaction` attaches to a session with Powerline enabled so the initial savings query triggers compaction. It records the archive and all remaining writers, including an independently empty writer directory and an expired writer with a sidecar. Snapshot ages are far from the seven-day cutoff.
- `legacy-cache` seeds an unregistered transcript and a cache from another namespace. It checks for a rewrite before the first attach, then checks that the attach registered the session and records the final cache.

The recorder replaces fixture IDs, archive IDs, cache path hashes, stat versions, and the archive creation timestamp with markers. It checks other values, including bucket dates, counts and amounts, without changing them.
