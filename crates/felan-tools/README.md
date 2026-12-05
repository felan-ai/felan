# Felan coding tools

`create_runtime_coding_tools` returns six `AgentTool` implementations in registration order: `read`, `edit`, `write`, `grep`, `find`, `ls`. The session can use `definitions()` for their prompt snippets and guidelines. Register `bash` through `ext-background-bash`. Felan's TypeScript factory does not enable `powershell`.

Use `create_runtime_coding_tools_with_model` when a session has a model. `read` uses its image limits and reports the model ID when it does not accept images. Recreate the tools when the session switches models. The runtime supplies the session working directory. Callers outside the agent loop must call `prepare_arguments` and validate against the declaration before execution.

The runtime owns file reads, writes, directory creation, file listings and `rg` execution. Two checks use the local filesystem as in Pi: `read` tests alternate spellings of a path, and the shared edit/write queue resolves symlinks before registering a mutation. Both tools wait for in-flight filesystem work to settle after cancellation. Independent files can change concurrently.

## Reference tests

`node tests/generate.mjs` runs Felan's built `createRuntimeCodingTools` against `HostAgentRuntime` and Pi 1.7.0. It creates a fresh temporary copy for each case. It does not start a client or daemon. The generator needs the built TypeScript packages, Node 22.23.4 and `rg` on `PATH`. The recordings use macOS, the en-US locale and ripgrep 14.1.1.

- `src/definitions.json` records declarations and prompt contributions. The provider test uses `felan_models::build_request` and compares the six serialized tool entries against `migration/session-cases/reference/s01/provider-requests.jsonl`.
- `tests/oracle.json` records 173 calls across 126 cases, including prepared arguments, results, errors and file contents after mutations. The matrix covers text and binary data, all five image formats, image resizing and orientation, mixed newlines, diff alignment, Unicode paths, glob filtering, byte limits, symlink aliases and invalid arguments. Absolute fixture directories in errors are the only normalized output values.
- `tests/queue.json` records an independent mutation completing while another file is held. A queued mutation through a symlink observes the first file's settled contents even after cancellation.

`cargo test -p felan-tools` replays the recordings without Node. On Unix it needs `rg` for the execution tests. The crate uses ICU4X for Unicode normalization and collation and the `image` 0.24.9 codec used by Pi's Photon build. The checked cases match byte for byte. They do not establish parity for every codec input, ICU locale or operating-system error. Unknown `realpath` errors retain Rust's message. Windows path and filesystem behavior has not been verified.
