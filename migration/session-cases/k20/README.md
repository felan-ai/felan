# Provider recordings

Run these commands from the worktree root with Node 22. Make sure no other session comparison is running. The recorder starts isolated daemons and sends model requests only to the loopback fixture.

```sh
node migration/session-cases/k20/record.mjs record --daemon ts
node migration/session-cases/k20/record.mjs compare --daemon ts
node migration/session-cases/k20/record.mjs compare --daemon-cmd /tmp/felan-rust-target/k20/release/felan-daemon
```

The DiscreteStack case checks the available models and selects the model added by `models.json`. It then switches back to the loopback model for the turn. It does not check DiscreteStack inference. The Cloudflare cases check the request paths and authentication headers for Workers AI and AI Gateway.

`queued-image-switch` holds the first model response while the client queues a PNG and switches to a model with a larger image byte limit. The second provider request must use `wide` and include the image. Without delivery-time normalization, the original one-byte limit drops the image before the switch.

## Close with a pending child question

The recorder excludes `close-child-question` but keeps its original recording. The TypeScript daemon matched nine of ten comparisons. On attempt eight, at `server-frames.jsonl:42:16`, it sent the root's `branch.updated` at revision 34 before the child's `run.updated` at revision 16, just as the Rust daemon did.

The registry cancels the root's interactions before it awaits execution shutdown and closes descendants in `apps/daemon/src/daemon/registry.ts:1222-1239`. Execution shutdown waits for child jobs in `apps/daemon/src/daemon/executions.ts:206-218,392-398`. The projection's independent timer can publish the root's pending branch change while the registry is still waiting for the child. See `apps/daemon/src/daemon/projection.ts:214-222,416-418`. The close order does not impose an order on those frames.
