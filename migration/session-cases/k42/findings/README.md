# Memory status update count

The first comparison against the merged TypeScript build captured one `Memory: processing · 5 pending` update. The two runs that produced `../provider-reachable.json` each captured two identical updates before the removal. The recorder compares the full notification list, so it still reports a difference if the duplicate is absent.

From the worktree root, wait for the comparison slot and run `FELAN_COMPARE_ONLY=provider-reachable node migration/session-cases/k42/record.mjs inspect ts` with Node 22.23.4. Compare the output with `provider-reachable-one-update.json` here and with `../provider-reachable.json` to see which sequence the original sent. The JSON file here is the first comparison's capture. It is not a second accepted reference.
