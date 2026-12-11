# Files left by an attach sweep

Run these commands from the worktree root with Node 22.23.4, the built TypeScript workspace and a release build of `felan-daemon`. Run one comparison at a time. Check for other comparison runners before starting. The recorder waits up to 20 minutes for other comparison runners before opening its first isolated store. It configures a loopback model endpoint, checks that the daemon made no requests to it, and sends no prompts.

```sh
node migration/session-cases/k46/record.mjs record ts
node migration/session-cases/k46/record.mjs compare ts
node migration/session-cases/k46/record.mjs compare /path/to/release/felan-daemon
```

Recording runs each case twice against TypeScript and refuses to replace an existing recording. Comparison reads the saved recording and exits with an error if files or their contents differ. Set `FELAN_COMPARE_ONLY` to a comma-separated list of recording names without `.json` to check a subset.

- `explore-receipt` attaches to a registered parent with a completed `explore` child and no existing receipt. It checks that the daemon sees the child's usage, then records the parent's savings directory after detach and stop.
- `explore-receipt-no-rtk` disables RTK savings and seeds an explore receipt with the parent model saved at spawn. It records both the updated receipt and the savings snapshot repriced against the model catalog.
- `explore-receipt-child-first` attaches directly to a completed child without attaching to its root. It records the root residency and receipt to check whether the daemon restores the root and runs its tracker.
- `child-first-listing` records the listing and the persisted root row's residency and revision before attaching to a child, after attach and after detach. The listing reports live revisions. The database row can hold a higher number reserved for crash recovery.
- `writer-compaction` attaches to a session with Powerline enabled so the initial savings query triggers compaction. It records the archive and all remaining writers, including an independently empty writer directory and an expired writer with a sidecar. Snapshot ages are far from the seven-day cutoff.
- `legacy-cache` seeds an unregistered transcript and a cache from another namespace. It checks for a rewrite before the first attach, then checks that the attach registered the session and records the final cache.

The `legacy-cache-*` cases check the title and preview returned by `sessions.list` and whether the daemon replaced the cache. They cover invalid cache files and entries, stale path, version and session hints, duplicate keys, and capacity eviction. The eight recordings group related variants. Each variant starts with a fresh store. A valid orphan hint stays in the file. The late attach case creates a new transcript after the startup write and checks that attaching to it does not write the cache again.

The recorder replaces fixture IDs, archive and writer IDs, cache path hashes, stat versions and generated timestamps with markers. It checks other values, including fixed bucket dates, counts and amounts, without changing them.
