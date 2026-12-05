# Provider recordings

Run these commands from the worktree root with Node 22. Make sure no other session comparison is running. The recorder starts isolated daemons and sends model requests only to the loopback fixture.

```sh
node rust/session-cases/k20/record.mjs record --daemon ts
node rust/session-cases/k20/record.mjs compare --daemon ts
node rust/session-cases/k20/record.mjs compare --daemon-cmd /tmp/felan-rust-target/k20/release/felan-daemon
```

The DiscreteStack case checks the available models and selects the model added by `models.json`. It then switches back to the loopback model for the turn. It does not check DiscreteStack inference. The Cloudflare cases check the request paths and authentication headers for Workers AI and AI Gateway.

`close-child-question` leaves a parent and child question pending before closing the root. It uses Anthropic chat. The transcripts distinguish the root's `Request aborted` from the child's `This operation was aborted`.

## State

Both daemons match `cloudflare-workers-ai` and `cloudflare-ai-gateway`. The Rust daemon does not match the other two yet, and the TypeScript daemon matches all four:

- `discretestack-overlay`, `server-frames.jsonl:3:18142`: the Rust daemon lists the models of an extension provider after those of the host catalog, the original lists DiscreteStack first.
- `close-child-question`, `server-frames.jsonl:42:16`: the transcripts match, the order of the frames to the root's and the child's connection at the close differs.

`queued-image-switch.json` is a draft that was never run or recorded.
