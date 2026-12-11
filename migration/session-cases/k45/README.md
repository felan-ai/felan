# Pending completions after restart

Use Node 22.23.4, the existing TypeScript build and a release build of `felan-daemon`. Run one comparison at a time from the worktree root. The recorder uses an isolated runtime and a loopback provider.

```sh
node migration/session-cases/k45/record.mjs record ts
node migration/session-cases/k45/record.mjs compare ts
node migration/session-cases/k45/record.mjs compare /path/to/release/felan-daemon
```

Set `FELAN_COMPARE_ONLY` to one or more comma-separated reference names without `.json`. `record` checks that TypeScript produces the same result twice. It refuses to overwrite a reference. Both comparison modes use TypeScript to make the pre-restart state and kill only the fixture daemon they started.

The finished-child case starts a real execution and waits for the parent to persist its notice. After the crash the recorder sets the parent's residency to evicted and restores the child's pending flag in SQLite. This models a transcript write that survived without the receipt update. The restart must acknowledge it without appending another entry.

The interrupted-tree cases crash a running root, two children and two grandchildren. The recorder adds a fixture system instruction before restart so the system entry does not depend on which tool help was ready before the crash. The root and middle child get a preliminary attach and detach so their notices are committed before the captured sweep. The sibling's detached job waits until after its attachment to exit. The reachable case waits for the projection of its notice before releasing the scripted answer. The unreachable case closes the loopback provider before restart.

The finish-notice cases finish a detached job while the root is busy. The pre-restart store has its exit code and pending notice, and no held run. The reachable case attaches while the provider holds the next reply. The unreachable case attaches after the failed turn settles, so it checks the persisted notice rather than a race with attachment.

The recordings keep run states, completion flags and outcomes, snapshot history roles, execution list and read results, ordered notification types, appended transcript entries and final process flags. Session IDs, timestamps, revision numbers and transport error diagnostics are omitted. The recorder does not run the store-copy sweep.
