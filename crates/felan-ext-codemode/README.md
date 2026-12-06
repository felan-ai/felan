# Local codemode

Felan loads this extension when global `settings.json` has `codemode.mode` set to `on` or `only`. The default is `off`. In `on` mode the model can still call direct tools. In `only` mode it calls those tools through `codemode`. Scripts cannot invoke codemode itself or use a `models` global. Local variables can shadow `tools` and `console`. Use `globalThis.tools` and `globalThis.console` to reach the original globals from those scopes.

Each script has its own native QuickJS-NG runtime with a 256 MiB heap and a 512 KiB stack limit. The daemon processes nested calls through the same admission checks as model calls. The script's deadline includes the wait for a worker. Without `timeout_ms`, the local tool limits the wait for a worker to 60 seconds but sets no execution deadline. Successful writes go into the current transcript branch under `codemode-store`.

## Record

Run this from the repository root with Node 22.23.4 and the existing TypeScript build. The recorder imports Pi's original local codemode implementation. It also regenerates the tool definition and bundled JavaScript helpers from Pi 1.8.0. The copies are covered by `LICENSE.pi`.

```sh
root=$(mktemp -d /tmp/felan-codemode.XXXXXX)
(
  trap 'rm -rf "$root"' EXIT
  mkdir "$root/home" "$root/agent"
  TMPDIR="$root" HOME="$root/home" FELAN_AGENT_DIR="$root/agent" \
    node crates/felan-ext-codemode/record.mjs
)
```

The recorder replaces measured wall time, nested call durations and random temp file paths. It records the actual bytes of each temp file. It leaves all error messages and stack frames intact. The original does not require a daemon or a model for these cases.

## Check

Replay the recordings without Node:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k15c CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo test -p felan-ext-codemode -- --nocapture
```

The tests print both sides of two known differences and fail on an unexpected difference. In `memory-limit`, native QuickJS-NG stops on the allocation error. The WASM build lets the script catch it. In `options-bad-json`, Rust's JSON parser and Node's `JSON.parse` report different syntax diagnostics.

See `migration/session-cases/k15/README.md` for the daemon scenarios. They hold worker slots until the daemon publishes the parent call, then compare the nested tool frames, transcript and model requests.
