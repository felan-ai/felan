# Held runs and pending notices after a crash

Run these commands from the worktree root with Node 22.23.4 and the existing TypeScript build. The recorder waits for other comparison runners and uses an isolated runtime and a loopback provider. Do not run these cases alongside another comparison.

```sh
node migration/session-cases/k37/record.mjs record --daemon ts
node migration/session-cases/k37/record.mjs compare --daemon ts
node migration/session-cases/k37/record.mjs compare --daemon-cmd /path/to/release/felan-daemon
```

Set `FELAN_COMPARE_ONLY` to `held-work-resumes` or `held-work-provider-unreachable` to run a single case. The recorder checks two TypeScript runs before it writes a reference. It does not replace a reference.

Both comparisons use TypeScript to create the pre-crash state. The recorder starts two child executions and two detached commands. It parks the root and the still-running child with `host.restart` in `hold` mode. It checks that the other child owes a completion. It waits for the control store to record one command as exited with its notice still pending and leaves the other command running. It kills only the isolated daemon it started. The second case closes the loopback provider before the replacement daemon starts.

After recovery the recorder attaches to the root and reads `session.history` at the attachment revision. It compares transcript entry order, history order, completion contents, observed child status and both session revisions. It compares error stop reasons and execution error codes, not transport error text or diagnostic stacks. It does not change the main session comparison's `transport-failure-diagnostic` rule. In a mismatch it also reports whether the notices or the child match separately. Those reports do not count as passing cases.
