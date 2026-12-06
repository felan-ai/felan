# Antigravity provider

The extension registers the text models reported by `agy models`. It groups available effort tiers under a model family and selects the exact `agy` ID for each request. It requires a local macOS or Linux runtime and `agy` 1.5.0 or later. It does nothing when disabled, and skips discovery when `PI_OFFLINE` is nonempty. It uses the user's `agy` sign-in. `not-used` is a registry placeholder, not a credential.

## Host wiring

- Register `AntigravityExtension::default()` for `@felan-ai/ext-antigravity` and add it to the default host. Use its `Extension::config_definition()` for the settings catalog. The configuration ID and provider ID are both `antigravity`. The fields are `enabled`, optional `pathToAgyExecutable`, and optional `contextWindow`.
- Keep the extension instance or a clone through activation, readiness checks, and worker creation. After activation, load `extension.worker_for(&runtime)` in the worker. Use the same `Arc<dyn AgentRuntime>` the activation used. The worker installs the session hooks only, not a second model registry. Deliver `session_start`, `session_shutdown`, `session_compact`, `session_tree`, and `model_select` to the registered hooks. Await `session_shutdown` before retiring the runtime so the provider can stop `agy` and remove its files and socket.
- Call `extension.is_ready(runtime, config).await` when checking whether the local host has a model provider. Readiness checks settings, platform, `PI_OFFLINE`, the executable and its version. It does not list models. Do not create an install row or use a static model list for Antigravity. Activation discovers the model list and registers its stream.
- Supply host file and stdio process support, a writable agent directory in the extension binding, and Node.js on the local `PATH`. `agy` runs in a private directory under `<agentDir>/antigravity`, not in the project directory. The generated Node scripts connect `agy` to a private Unix socket and enforce the tool allowlist. The Rust bridge returns tool calls to the regular Felan execution and approval path. It does not execute tools itself. Both approvals and denials come back as ordinary tool results.

## Record the original

From the repository root, use Node.js 22.23.4 and the existing, built `packages/ext-antigravity/dist`. Do not rebuild the TypeScript workspace for these cases. `cases/record.mjs` clears its environment, uses an isolated `/tmp` directory, and runs its own `agy` fixtures. It does not run the real CLI or contact a service.

```sh
node crates/felan-ext-antigravity/cases/record.mjs
```

This records in memory and checks the committed files. To create a missing group, pass `--only=<group> --write`. The writer refuses to overwrite a file. To regenerate a group, move the old file to a fresh temporary directory, write the new file, run the check again without `--write`, and keep the old copy until the check passes. The groups are `models`, `activation`, `process`, `prompt`, `provider`, `session-files`, `tool-bridge`, `round-trip`, and `process-group`.

The recorder replaces temporary paths in file contents, removes generated tool IDs after checking their uniqueness, and normalizes timestamps and durations in stream traces. The Rust replay compares the order of stream events and the terminal message fields. Partial messages follow ADR-022, so the Rust test checks their state at emission instead of comparing JavaScript's shared objects. Terminal message field order follows `felan-models`, not the original object literal.

## Check the crate

On macOS or Linux, from the repository root:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/x17 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-ext-antigravity --check
cargo-clippy clippy -p felan-ext-antigravity --all-targets --features migration -- -D warnings
cargo test -p felan-ext-antigravity -- --test-threads=2
cargo test -p felan-ext-antigravity --features migration -- --test-threads=2
```

Keep `PI_OFFLINE` unset for the registration test. The tests use stub executables and temporary directories. The `migration` feature also runs the generated hook, the process-group fixture, and two simultaneous provider sessions through the MCP shim. Those tests need Node on `PATH`. They do not need the TypeScript build. The two-session test uses the same MCP request ID in both sessions and returns a denial to one before approving the other. It tests the provider boundary. The host still needs daemon broker and packaged-host coverage.

The runtime supplies process groups, termination, and buffered stdout. Its stdout ring can drop data if `agy` writes faster than the reader can consume it. The provider reports a buffer overrun rather than parsing a fragment as a complete record. Activation and stream tests use fakes only and make no claim about real `agy` behavior or sign-in.
