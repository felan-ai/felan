# Amazon Bedrock Converse

`Bedrock::default()` implements `felan_models::StreamFn` for `bedrock-converse-stream`. Call it in a Tokio runtime with a resolved model, transcript context and `StreamOptions`. `stream_full` also takes `BedrockOptions` for an explicit bearer token, profile, region, thinking display, interleaved thinking and request metadata. The trait method applies Pi's simple output cap and thinking budget. Full mode does not apply the simple cap.

Pass custom request headers through `StreamOptions::headers`. The adapter owns authorization, `Host`, the `x-amz-*` headers and HTTP message framing. The payload hook runs on the Converse command before serialization. Blob values in hook data use base64 strings. Response hooks see headers and statuses for every HTTP response, including retries. The provider chunk hook sees modeled events before the adapter consumes them. SDK image events go to the chunk hook but do not produce assistant image events, as in Pi.

Keep one adapter per host and clone it as needed. Clones share the bounded set of sessions whose preferred strict tools exceeded Bedrock's limits. Call `clear_session(Some(id))` when a session ends, or `clear_session(None)` to clear all entries. A strict-tool fallback only runs before streaming and keeps required strict tools enabled.

## Credentials and signing

- A full-mode `bearerToken` takes precedence over `apiKey`, which takes precedence over `AWS_BEARER_TOKEN_BEDROCK`. `AWS_BEDROCK_SKIP_AUTH=1` instead signs with the same dummy keys as Pi.
- Static credentials use `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and optional `AWS_SESSION_TOKEN`. An explicit profile or scoped `AWS_PROFILE` takes precedence over those variables. An ambient `AWS_PROFILE` alone does not displace configured static keys. See `BedrockOptions::credentials` and `ambient_env` for explicit inputs that do not modify process state.
- Profiles load static keys from `AWS_SHARED_CREDENTIALS_FILE` and `AWS_CONFIG_FILE`, or from `.aws/credentials` and `.aws/config` under the account home. `default` is the fallback profile. The credentials file wins when both files define a profile. Region comes from the model's ARN, explicit or configured region, a pinned standard endpoint, or the selected profile, with Pi's `us-east-1` fallback when no ambient profile is set.
- The original SDK can also use IAM Identity Center SSO, AWS login sessions, web identity token files and STS, `credential_process`, ECS or HTTP container credentials, and EC2 instance metadata. It follows assume-role source profiles and credential sources and can refresh temporary credentials. This adapter does not invoke credential processes, contact identity or metadata endpoints, assume roles or refresh credentials. Resolve one of those sources in the host and pass its static session credentials if needed.

SigV4 uses `ring` for SHA-256 and HMAC. `Bedrock::with_clock` supplies a clock for the signing date and message timestamps. The event decoder reads the AWS binary prelude, validates both CRC32 checksums, and handles streams split at arbitrary HTTP chunk boundaries. It does not depend on the AWS SDK.

## Record and check

From this crate, run `node tests/generate.mjs` with Node 22.23.4 and the installed Pi 1.10.0 package. The script runs Pi's original adapter with synthetic credentials and temporary AWS profile files. Its loopback listener uses port `39597`. The SDK resolves and signs the original endpoint. The script changes the socket address to loopback after signing, so it captures the resolved host, path, body and signature without contacting AWS. The script fixes the date and SDK invocation ID. Do not edit the recording by hand.

From the repository root, run:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/p6
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-models-bedrock -- --check
cargo-clippy clippy -p felan-models-bedrock --offline --all-targets -- -D warnings
cargo test -p felan-models-bedrock --offline -- --nocapture
```

Replay does not invoke Node. The 326 cases include 211 catalog models, 325 HTTP requests and 828 assistant events. `basic` checks the default identity. `identity version override` checks the detailed version in both user agent headers and in the SigV4 signature. Replay compares the method, resolved host, path, signed headers and exact body bytes. It checks payload hook input and key order, response headers, provider chunks, push-time assistant events and the final message. Only elapsed time, the OS token in the unsigned `User-Agent` and reqwest's default `Accept: */*` differ in the comparison. The test checks that `Accept` has exactly that transport default when the original has no `Accept` header. An explicit `Accept` header remains part of the exact signed comparison.

The cases cover transcript collapse and tool results, foreign history with synthetic missing results, user and tool-result images, Claude caching and thinking, GPT and gpt-oss effort, Kimi and GLM mappings, and both catalog compatibility flags. The response scripts cover parallel and unfinished tools, redacted reasoning, usage and pricing, stop reasons, malformed frames, disconnects, aborts, and pre-stream retries.

## Limits and differences

- Pi rejects a custom JavaScript `fetch` before sending a request. Rust still accepts an injected `reqwest::Client`.
- Rust uses reqwest and native TLS with HTTP/1.1. Pi uses the SDK's HTTP/2 handler by default and switches to HTTP/1.1 for proxies or `AWS_BEDROCK_FORCE_HTTP1=1`. HTTP/2-only endpoints and live TLS were not tested. No redirects are followed by the default client. OS, TCP, proxy and TLS error details can differ from Node's.
- Standard HTTP retry uses `AWS_MAX_ATTEMPTS` or profile `max_attempts`. Both adapters ignore `StreamOptions::max_retries` for this API. Rust does not implement the SDK's adaptive retry mode or every SDK error classification, endpoint rule, profile feature or date format for `Retry-After`. It limits HTTP error bodies to 1 MiB and event-stream messages to 16 MiB with at most 128 KiB of headers.
- Typed Rust history cannot carry an isolated UTF-16 surrogate or every malformed JavaScript record. Payload replacement supports the tested Converse command fields. It is not a full SDK model validator for arbitrary nested overrides. Very large incremental tool arguments use the shared Rust argument parser's work limit. Snapshot text uses the shared Rust buffer instead of depending on later mutations of a JavaScript message object.
- Preferred strict tool limits are shared by clones of this adapter, not by all Bedrock and Anthropic adapters in the process. Host registration, credential login and token storage are outside this crate.
