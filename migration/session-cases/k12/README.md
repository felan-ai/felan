# Radius, classifier and image cases

The `k12` host adds `@felan-ai/ext-model-tools` to the M1 host. The fixture uses loopback HTTP and synthetic keys. A `models.json` provider URL overrides the built-in non-chat models as well as chat models. The fixture supports `/v1/messages`, `/v1/systemone`, `/v1/decisions` and `/v1/chat/completions` for image responses.

These cases have TypeScript recordings in `reference-k12/`:

- `k12-classifier-unavailable` checks that `classify` and `generate_images` are absent without credentials.
- `k12-classifier-offered` authenticates TypeSafe and checks that `classify` is offered.
- `k12-classifier-error` calls `classify` and checks the redacted tool error after a System One reply without answers.
- `k12-image-offered` authenticates OpenRouter and checks that `generate_images` is offered.
- `k12-image-list` calls `generate_images` with `action=list` and returns the built-in image catalog.

Two TypeScript captures of `k12-radius-text-tool` and `k12-radius-error` differed in the timestamp in the first `pi-messages` request body. The error case also differed in the ephemeral port in the stored diagnostic URL. Provider request bytes are not normalized. These two scenarios have no session recordings.

A successful `classify` tool result contains elapsed time. A successful image generation also returns a generated artifact path. The next provider request includes those values, so the session comparison cannot compare those calls byte for byte. The daemon tests in `provider/local/models/typed_tests.rs` feed the adapter recordings through the local dispatch. They cover Radius text deltas, tool calls and errors, successful System One, Decisions and Workers AI classification, and an OpenRouter response with text and images. The fixture endpoint test checks fixture responses, not daemon dispatch.

Use Node.js 22.23.4 and the existing TypeScript build. From the worktree root, run the recorder. It checks for another comparison before starting, runs each case twice, and never overwrites an existing recording. Pass a case name to check just that case.

```sh
node migration/session-cases/k12/record.mjs
```

Run only one comparison at a time. Check `ps` before each comparison. Use the filtered list because the two Radius scenarios have no session recordings.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k12 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
(/opt/homebrew/bin/cargo build --release -p felan-daemon-bin)
export FELAN_COMPARE_HOST=k12
export FELAN_COMPARE_ONLY=k12-classifier-error,k12-classifier-offered,k12-classifier-unavailable,k12-image-list,k12-image-offered
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/(k10|k12)/record\.mjs'
node migration/tools/session-compare/run.mjs compare --daemon ts
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/(k10|k12)/record\.mjs'
node migration/tools/session-compare/run.mjs compare --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
node --test migration/tools/session-compare/k12-provider.test.mjs
```
