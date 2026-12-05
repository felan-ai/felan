# Progressive context

Load `ContextExtension` with `felan_extension::Runner::load`. It requires no services or config. The binding supplies an `AgentRuntime` that enforces workspace containment, including symlink checks. The callback context supplies the absolute session cwd.

A successful `read` result or a CLI `<file name=...>` block triggers discovery. The extension first checks that the observed file can be read through the runtime. It then checks each nested directory in order, starting just below the cwd and ending at the observed file's parent. It loads `AGENTS.md` or, if that read fails, `CLAUDE.md`. It does not retry directories during the same session.

The `context` hook inserts one hidden `pi-progressive-context` message. It stays after the same message as history grows. The extension repositions it when the instructions change or the anchor no longer exists, as when compaction replaces the history. `session_start` clears the instructions, anchor and status. `/progressive-context` reports the loaded files.

See [LICENSE](LICENSE) and [NOTICE](NOTICE) for attribution.

## Reference checks

`tests/generate.mjs` loads the built TypeScript extension and a workspace-contained TypeScript `HostAgentRuntime` with an isolated home and storage. It records registration, runtime reads, status changes, command output and context messages. It does not start a daemon, client or model provider. Run from the crate directory:

```sh
node tests/generate.mjs          # compare with the recorded bytes
node tests/generate.mjs --write  # regenerate using the TypeScript package
```

The Rust tests replay six recorded scenarios through `felan_extension::Runner`. The fixtures replace sandbox paths with `$CWD` and `$ROOT`. The replay compares message order and bytes. It checks that an unchanged anchor retains the same timestamp; a unit test with a controlled clock checks that a missing anchor gets a new one. The Unix replay requires no Node. The separate live check skips if Node or the built TypeScript packages are missing.

## TypeScript test map

The source locations are in `packages/ext-context/test/index.test.ts`. The corresponding Rust tests are in `tests/parity.rs`.

| Line | Behavior | Rust test |
| --- | --- | --- |
| 161 | Capability registration | All six replay tests compare the registration. |
| 169 | Next-context injection, reset and rediscovery | `session_and_command` |
| 199 | Stable prefix as history grows | `stable_anchor_and_compaction` |
| 215 | Anchoring after earlier transient guidance | `stable_anchor_and_compaction` |
| 238 | Newly discovered instructions move the anchor once | `stable_anchor_and_compaction` |
| 261 | Ignore failed and non-read tools | `nested_order_and_bytes` |
| 281 | Decode CLI attachment names and accept leading `@` | `cli_blocks` |
| 292 | Discover outermost first and skip the cwd | `nested_order_and_bytes` |
| 307 | Prefer `AGENTS.md` over `CLAUDE.md` | `nested_order_and_bytes` |
| 322 | Fall back to `CLAUDE.md` and decode invalid UTF-8 | `nested_order_and_bytes` |
| 334 | Deduplicate normalized relative and absolute paths | `nested_order_and_bytes` |
| 348 | Reject lexical escapes before calling the runtime | `containment` |
| 359 | Reject symlink escapes on input | `containment` |
| 372 | Read failures are nonfatal; do not retry directories | `failures_and_retries` |
| 387 | Keep instructions and re-anchor across compaction | `stable_anchor_and_compaction` |
| 410 | Report empty and loaded state through the command | `session_and_command` |
| 424 | Runtime containment rejects a real filesystem symlink | `containment` |

## Compatibility limits

- The headless command sends the same text to the runtime error logger. TypeScript writes raw stderr with `console.error`. A host can format or suppress log entries, so the recorded text matches but routing and stderr bytes can differ. The Rust extension contract has no raw stderr output method.
- On Unix, a literal backslash stays part of the filename for containment and deduplication. TypeScript replaces it with `/` when comparing paths. That can treat a sibling as contained or conflate two different paths. The Rust version uses the actual filesystem path instead.
- The Rust extension requires the host to pass an absolute cwd. It does not resolve a relative cwd against the daemon's process directory.
- The integration fixtures run on Unix because the Rust `HostAgentRuntime` has no Windows implementation. Windows path handling and daemon or client activation were not verified in this crate.
