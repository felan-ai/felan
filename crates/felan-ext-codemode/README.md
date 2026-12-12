# Local codemode

Felan loads this extension when global `settings.json` has `codemode.mode` set to `on` or `only`. The default is `off`. In `on` mode the model can still call direct tools. In `only` mode it calls the direct tools listed in the `codemode` prompt section through scripts. A direct tool added after the hook wrote that section remains visible to the model until it is listed.

Use `await api(...)` in a script to list a namespace, look up tool names, or search ready tools by query. `searchTools`, `describeTool`, `describeNamespace`, and `ALL_TOOLS` still work. A call to a tool under a pending namespace or a lookup naming that namespace waits up to one minute. Searches across namespaces do not wait. Scripts cannot invoke codemode itself or use a `models` global. Local variables can shadow `tools` and `console`. Use `globalThis.tools` and `globalThis.console` to reach the original globals from those scopes.

Each script has its own native QuickJS-NG runtime with a 256 MiB heap and a 512 KiB stack limit. The daemon processes nested calls through the same admission checks as model calls. The script's deadline includes the wait for a worker. Without `timeout_ms`, the local tool limits the wait for a worker to 60 seconds but sets no execution deadline. Successful writes go into the current transcript branch under `codemode-store`.

## Record

Run this from the repository root on macOS with Node 22.23.4 and the existing TypeScript build. The recorder imports Pi 1.10.0, regenerates the tool definition and bundled JavaScript helpers, and runs the original sandbox. The timeout fixture takes one minute. The copies are covered by `LICENSE.pi`.

```sh
sh crates/felan-ext-codemode/record.sh
sh crates/felan-ext-codemode/record.sh --check
```

The wrapper isolates the recorder in a fresh temporary directory, denies network access and child processes, and prevents access to real model CLIs and installers. It replaces measured wall time, nested call durations and random temp file paths. It records the actual bytes of each temp file. It leaves all error messages and stack frames intact. The original does not require a daemon or a model for these cases.

The tool description points to the pinned Pi package's documentation URL instead of an absolute installation path. The native crate does not fetch the document or depend on an installed copy of Pi.

## Check

Replay the recordings without Node:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/x21
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
cargo test --locked -p felan-ext-codemode -- --nocapture
cargo test --locked -p felan-ext-codemode --features migration -- --nocapture
```

The tests print both sides of two known differences and fail on an unexpected difference. In `memory-limit`, native QuickJS-NG stops on the allocation error. The WASM build lets the script catch it. In `options-bad-json`, Rust's JSON parser and Node's `JSON.parse` report different syntax diagnostics.

See `migration/session-cases/k15/README.md` for the daemon scenarios. They hold worker slots until the daemon publishes the parent call, then compare the nested tool frames, transcript and model requests.
