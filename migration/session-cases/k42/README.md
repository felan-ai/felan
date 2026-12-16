# Automatic memory runs after restart

Use Node 22.23.4, the built TypeScript workspace and a release build of `felan-daemon`. Run one comparison at a time from the worktree root. Before the batch starts, `record.mjs` waits up to 20 minutes for the other comparison runners. Each capture has its own 60-second limit, isolated runtime, and loopback provider.

```sh
node migration/session-cases/k42/record.mjs record ts
node migration/session-cases/k42/record.mjs compare ts
node migration/session-cases/k42/record.mjs compare /path/to/release/felan-daemon
```

`record ts` captures each case twice and refuses to replace an existing recording unless `--refresh` is present. Both comparison commands use TypeScript to create the state before restart. Set `FELAN_COMPARE_ONLY` to a comma-separated list of case names without `.json` to check a subset. Replace `compare` with `inspect` to print the capture without comparing it.

To refresh only the reachable-provider case, run `FELAN_COMPARE_SLOT=9 FELAN_COMPARE_ONLY=provider-reachable node migration/session-cases/k42/record.mjs record ts --refresh`. Check it with the same environment and `compare ts` or `compare /path/to/release/felan-daemon`. Run `node --test migration/session-cases/k42/provider-status.test.mjs` for its notification rule.

The named rule `memory-reachable-processing-repeat` accepts exactly one or two consecutive root `Memory: processing · 5 pending` notifications followed by removal. The original's recovery and attempt-start status refreshes overlap before the provider gate. Its refresh generation discards an earlier result if a later refresh starts first. Holding the provider answer cannot separate these internal refreshes. An added 100 ms after that gate still lost the duplicate in a loaded original run. The rule leaves every other notification sequence unchanged, including no processing notification or three copies. No other case uses it.

The first daemon records one scripted turn in each of six roots with memory disabled. The recorder ages five roots by changing the stored update time and transcript modification time while the daemon is stopped. It restores the default memory setting before restart. No client sends a prompt after restart.

`provider-reachable` and `provider-unreachable` attach to the sixth root. The memory extension discovers the five older roots. In the first case, the provider waits for the recorder to observe the processing notification before replying. In the second case, the fixture closes its listener before restart. Both runs leave the same closed, evicted child on TypeScript. `host-startup` seeds the project metadata before restart and does not attach until the run ends. TypeScript runs it through host maintenance and leaves a journal but no session row.

The recordings keep the session row fields relevant to the run, the root-scoped session list, the parent's child list and the execution list. They also keep journal entry types and phases, the provider request's transport, model, reasoning, input and tool names, and the notifications received while the run was in progress. The recorder replaces generated identities, the workspace path and the loopback port with fixture labels. It does not filter out missing children or extra notifications.

`journal-identity` holds the worker's second provider reply. It reads the live session tree and the journal after the first tool result, then releases the reply and reads the finished journal. The case uses the same labels for an identifier wherever it appears. It checks which entries and parents the live tree and journal share, and where the final run markers attach.

`journal-identity-websocket` runs that sequence against loopback Codex with the worker's default transport. The recording checks that both requests use the same WebSocket. The second request names the first response and sends only the tool result.

## Closing, deleting and restarting during a run

Run the lifecycle cases separately. Check `ps` for other comparison runners before starting. The cases use the same isolated runtime directory as the automatic memory comparisons and must run one at a time.

```sh
node migration/session-cases/k42/lifecycle.mjs record ts
node migration/session-cases/k42/lifecycle.mjs compare ts
node migration/session-cases/k42/lifecycle.mjs compare /path/to/release/felan-daemon
```

The provider holds the memory worker's reply until the fixture has seen an open, warm, running child. `parent-close` checks that closing the parent closes and evicts the child without deleting its transcript. `parent-delete` checks both tombstones and the removal of both transcripts. `shutdown-restart` starts draining while the worker is running, then releases the provider reply. The worker exits and closes before shutdown finishes. `crash-restart` kills only the fixture daemon. The worker row remains open after recovery, but recovery evicts it and marks its run interrupted. Both restart cases check that `sessions.list` still includes the child.

As with `record.mjs`, `FELAN_COMPARE_ONLY` selects cases, `inspect` prints results, and `record ts` checks two TypeScript runs before it writes a new reference.
