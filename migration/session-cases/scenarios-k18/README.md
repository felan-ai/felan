# Child question answer

`child-question-answer.json` keeps the parent busy while the child asks a question. The driver answers on the child's own connection. It waits for the child's execution update and tool result before cancelling the child. The scripted provider holds the next reply so the child cannot finish first.

Use Node 22.23.4 from the worktree root. Run one comparison at a time. The runner creates a fresh isolated daemon directory for each capture and uses a loopback model server.

```sh
export FELAN_COMPARE_HOST=k18 FELAN_COMPARE_ONLY=child-question-answer
node migration/tools/session-compare/run.mjs record --daemon ts
node migration/tools/session-compare/run.mjs compare --daemon ts
node migration/tools/session-compare/run.mjs compare --daemon-cmd /absolute/path/to/felan-daemon
```

The recorder writes the reference only after two TypeScript captures agree. To count the order without a reference, run the probe with `ts` or an absolute Rust daemon path. It looks for the accepted reply and the first `executions.changed` frame on the same connection after `interaction.resolved`.

```sh
out=$(mktemp -d /tmp/felan-child-answer.XXXXXX)
node migration/session-cases/scenarios-k18/child-question-answer-order.mjs ts 5 "$out"
```

Pass the PID of an unrelated release build as a fourth argument to check that the build is still running at the start and end of each capture. Use a fresh target directory for that build, then remove it and the probe output when done.
