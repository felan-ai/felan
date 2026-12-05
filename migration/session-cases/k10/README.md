# Local model adapter cases

The five cases are in `scenarios-k7/` and run on the M1 host. They use a loopback provider and synthetic credentials. The model cases send two requests for a turn with thinking, a `read` call and its result, streamed text and usage. Each then sends a request the provider rejects. The missing-credentials case tries to select all four models and makes no provider requests.

Gemini uses `GEMINI_API_KEY`. Vertex and Bedrock use stored synthetic keys. Bedrock uses a bearer token over HTTP/1.1 and the fixture encodes the AWS event stream. Mistral takes its configured key from `models.json`. The cases do not exchange Google ADC tokens or contact AWS signing or credential services.

Use Node.js 22.23.4 and the existing TypeScript build. From the worktree root, check `ps` before each comparison and run only one recorder or comparison at a time. Both use the same isolated runtime directory.

```sh
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/k10/record\.mjs'
node migration/session-cases/k10/record.mjs
```

The recorder runs each case twice against TypeScript. It writes a new reference only if both captures match. It checks an existing reference without rewriting it. Pass a case name to record or check only that case.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k10 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
(/opt/homebrew/bin/cargo build --release -p felan-daemon-bin)
export FELAN_COMPARE_HOST=k7
export FELAN_COMPARE_ONLY=adapter-credentials-missing,bedrock-converse-stream,google-generative-ai,google-vertex,mistral-conversations
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/k10/record\.mjs'
node migration/tools/session-compare/run.mjs compare --daemon ts
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/k10/record\.mjs'
node migration/tools/session-compare/run.mjs compare --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
```
