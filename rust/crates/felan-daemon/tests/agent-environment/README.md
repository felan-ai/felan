# Agent environment and network checks

Use Node 22 and run these commands from the worktree root. The parser recorder passes its inputs to `node:util.parseEnv`. It does not read an environment file.

```sh
node rust/crates/felan-daemon/tests/agent-environment/record.mjs
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k17 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
(cd rust && cargo test --offline -p felan-daemon -p felan-daemon-bin)
(cd rust && cargo build --offline --release -p felan-daemon-bin)
```

The copied-binary test starts in a temporary directory. Its `.env` overrides the inherited `FELAN_AGENT_DIR`. The session comparison also uses descriptor 3 while checking that the scripted provider receives the `.env` key rather than the inherited key.

Run `rust/tools/session-compare/run.mjs` as described in `rust/session-cases/README.md`. Before each invocation check `ps` for another session comparison, which would share the same temporary directory. Record only the selected cases and omit `--refresh`. For each row set `FELAN_COMPARE_HOST` and `FELAN_COMPARE_ONLY`, then run `record --daemon ts`, `compare --daemon ts`, and `compare --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"` as separate commands.

| Host | `FELAN_COMPARE_ONLY` |
| --- | --- |
| m1 and k4, separately | `agent-environment,http-proxy,http-idle-between-chunks` |
| k7 | `codex-websocket-connect-timeout` |
| k7b | `catalog-refresh-agent-offline` |

The proxy listens on loopback and accepts only the scripted provider as its target. The WebSocket peer holds the upgrade open so the daemon must time out before falling back to HTTP. The idle-timeout scenario streams for longer than the configured idle limit without a gap that long. The daemon's `idle_timeout_applies_after_the_first_stream_chunk` test holds a response open after its first chunk and checks for a body read timeout.
