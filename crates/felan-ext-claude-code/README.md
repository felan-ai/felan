# Claude Code provider

Felan uses the installed Claude Code CLI on macOS and Linux. It does not install Claude Code or the Agent SDK. Set `pathToClaudeCodeExecutable` to an absolute executable path, or put `claude` in an absolute entry on `PATH`. Felan needs version 2.1.322 or later. Run `/claude-code status` to see which CLI Felan found and whether it could list models. If model discovery fails, sign in through Claude Code and run `/reload` in Felan.

Felan starts the CLI without a shell and removes `NODE_OPTIONS`. By default it also removes `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_BASE_URL`. Set `inheritAnthropicEnvironment` to keep those credentials. The model probe does not send a user message. The CLI runs on Felan's host. For non-host workspaces Felan uses its own `claude-code/workspace` for Claude's files.

Felan validates and executes its own tools. The CLI starts a stdio MCP program that connects to a private Unix socket. The bridge pairs each `tools/call` request with Felan's result by `claudecode/toolUseId`. Each server advertises a timeout of 604,800,000 ms. This does not change Felan's tool deadlines. When a steer accompanies tool results, Felan waits for the CLI's acknowledgment before it sends the results. If the CLI rejects the steer, Felan still sends the results, ends the failed turn and rebuilds before continuing. If the CLI answers a parked call itself, Felan discards that process and rebuilds the next turn from Felan's history.

## Build and run

Build `felan` from the repository root. The CLI starts that same executable with `--internal-claude-code-mcp` when it needs the stdio bridge.

```sh
cargo build --locked --release -p felan-cli --bin felan
```

The standalone daemon binary of the comparisons, `felan-daemon`, serves the bridge in the same internal mode, so neither program needs another executable beside it. The small executable `felan-claude-mcp` of this crate exists for the crate's own tests, whose test binary cannot be started that way.

The extension does not start Node. It rebuilds Claude's JSONL transcript under `CLAUDE_CONFIG_DIR` when it cannot keep using the live process or resume its transcript as written. The Rust writer uses the parts of `cc-session-io` 0.4.0 that the TypeScript bridge uses. Its license is in `LICENSE.cc-session-io`.

Set `CLAUDE_BRIDGE_DEBUG=1` to write `claude-bridge.log` in the active agent directory. `CLAUDE_BRIDGE_DEBUG_PATH` overrides that path. The extension forwards CLI stderr there and asks each CLI process to write its own trace in the adjacent `cc-cli-logs` directory. `CLAUDE_BRIDGE_RECORD_STREAM` appends the messages consumed by provider turns to a file you choose. Diagnostics for prompt capture and transcript verification use `claude-bridge-diag.log` in the agent directory. These files can contain private data. Review them before sharing.

## Check

Run `cargo test --locked -p felan-ext-claude-code` from the repository root. Add `--features migration` from an isolated shell with Node 22.23.4 on `PATH` to replay the CLI and provider fixtures and check the history importer. To test the internal MCP mode, set `FELAN_MCP_TEST_BIN` to the absolute path of the built `felan` binary and run `cargo test --locked -p felan-ext-claude-code felan_internal_mcp_lists_tools -- --ignored`.

Run `node crates/felan-ext-claude-code/tests/record-all.mjs` to check the recordings against the built TypeScript package. Add `--write` to update those recordings. The recorder sets an isolated home, denies dependency installation and uses only its fake CLIs. See `tests/transcript-rebuild/README.md` for the file format and normalization cases. The old Agent SDK recordings remain for reference.

The two daemon cases use fake CLIs and temporary stores. The packaged case is `migration/session-cases/scenarios-packaged/claude-code-worker/record.mjs`. The standalone k7b fixture runner is `migration/session-cases/scenarios-k7b/claude-code.mjs`. Pass an absolute `--daemon-cmd` to use the release Rust daemon. The k7b runner compares against the recorded original by default. To make a fresh capture, run it against the original with `--write --reference=<new temporary directory>`, then pass the same `--reference` without `--write` to compare. Run the daemon cases one at a time because they share the session comparison directory.

`tests/k7b-record.mjs --write` copies the raw capture after the scenario compares two original runs. Its manifest entry uses comparison slot 7, matching the checked-in capture. Raw captures retain generated UUIDs, Pi entry and branch IDs, transcript dates and filenames, daemon clock values, assistant durations and request identity hashes. The recorder manifest declares these run-dependent fields. Tool schemas, messages, request payloads and store row order remain compared.
