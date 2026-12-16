# Tool titles, DNS errors and a missing detached process

Run these commands from the repository root with Node 22.23.4. The original is the built checkout at `original/`, pinned to `4706dedd` by `migration/ORIGINAL`. Every daemon uses the comparison tool's isolated runtime, home, agent directory and offline executable stand-ins. No command reads the real store.

```sh
export FELAN_COMPARE_SLOT=8
node migration/session-cases/k57/titles.mjs compare
node --expose-internals migration/session-cases/k57/dns/record.mjs --check
node migration/session-cases/k57/titles-daemon.mjs compare ts
node migration/session-cases/k57/process/record.mjs compare ts
node migration/session-cases/k57/titles-daemon.mjs compare /tmp/felan-rust-target/k57/release/felan-daemon
node migration/session-cases/k57/process/record.mjs compare /tmp/felan-rust-target/k57/release/felan-daemon
```

## Recording

`titles.mjs record` extracts `formatToolCall` from the original's built `apps/daemon/dist/daemon/tree.js` and runs it twice in a VM with a fixed home directory. It writes 208 rows to `crates/felan-daemon/tests/fixtures/tool-titles.json`. The table crosses absent, null, zero, positive, negative, fractional, digit-string and empty-string offsets and limits with both path argument names. It also exercises every named tool and the fallback formatter.

`titles-daemon.mjs record ts` seeds a transcript with those calls and their results, reads `session.tree` through IPC, and records the 208 titles after two identical captures. It writes `titles-daemon.json`. The home paths in the input become the isolated home before each capture.

`node --expose-internals migration/session-cases/k57/dns/record.mjs` records 12 Responses cases and 4 JSON request cases through the original Pi APIs. It writes `crates/felan-models-responses/tests/dns-errors.json` and `crates/felan-models/tests/dns-errors.json`. Remove those recordings before deliberately recording again. The script refuses to overwrite them.

The DNS recorder replaces Node's lookup function with callbacks that return Node's own `DNSException` for `UV_EAI_NONAME` and `UV_EAI_AGAIN` at two `.invalid` names. Every request must enter that replacement. This simulates a nonexistent name and an unavailable resolver without sending a DNS query or an HTTP request. It does not change the machine's resolver. `--expose-internals` permits construction of the same error Node's lookup function constructs. The Rust replay uses reqwest's resolver injection and the exact resolver messages used on macOS, glibc and musl. The source-chain test checks that reqwest retains the DNS marker and the nested I/O cause. Unknown or ambiguous DNS causes retain the HTTP library's words. Other JSON request failures keep their existing message. These DNS cases run at the model API boundary, not through a daemon's system resolver.

The DNS mapping assumes a direct connection. Reqwest retains the request URL, but its DNS error does not retain the hostname passed to the resolver. A failure to resolve a proxy hostname cannot be attributed safely with this error alone. A host-aware resolver in the shared HTTP client construction would be needed to remove that ambiguity. This recorder does not exercise system proxies or native Windows errors.

`process/record.mjs record ts` writes `process/missing-detached.json` after two identical captures. It first creates a session on the isolated original daemon, stops it, and seeds its SQLite resource and background job records as running. The job has a fixed old start time and PID `2147483647`. The recorder asserts that PID does not exist before and after the capture. It restarts the selected daemon and compares the process list, process output, persistent resource state and job status. It never signals that PID. The old start time avoids the startup grace interval without a sleep.

The daemon recorders refuse to overwrite existing files. Remove their recordings before an intentional re-record. No expected output comes from Rust.

## Rust checks

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k57
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo
cargo-fmt fmt --check -p felan-daemon -p felan-models -p felan-models-responses
cargo-clippy clippy --locked -p felan-daemon -p felan-models -p felan-models-responses --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-daemon --features migration --no-fail-fast
/opt/homebrew/bin/cargo nextest run --locked -p felan-models -p felan-models-responses --no-fail-fast
/opt/homebrew/bin/cargo build --locked --release -p felan-daemon-bin
```

`recorded_tool_titles` replays the formatter table. `json_dns_errors_match_node` and `responses_dns_errors_match_node` replay the recorded network errors. `reqwest_dns_chain_keeps_the_lookup_cause` checks the cause types. `ambiguous_dns_causes_keep_the_library_words` checks the fallback and URL redaction. `refused_json_request_keeps_its_existing_message` prevents the DNS fix from changing unrelated failures. The daemon fixtures check pagination of titles and persistence of a missing process through the public protocol.
