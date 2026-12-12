# Claude Code provider

Felan uses the installed Claude Code CLI on macOS and Linux. It does not install Claude Code or the Agent SDK. Set `pathToClaudeCodeExecutable` to an absolute executable path, or put `claude` in an absolute entry on `PATH`. Felan needs version 2.1.322 or later. Run `/claude-code status` to see which CLI Felan found and whether it could list models. If model discovery fails, sign in through Claude Code and run `/reload` in Felan.

Felan starts the CLI without a shell and removes `NODE_OPTIONS`. By default it also removes `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_BASE_URL`. Set `inheritAnthropicEnvironment` to keep those credentials. The model probe does not send a user message. The CLI runs on Felan's host. For non-host workspaces Felan uses its own `claude-code/workspace` for Claude's files.

Felan validates and executes its own tools. The CLI starts a stdio MCP program that connects to a private Unix socket. The bridge pairs each `tools/call` request with Felan's result by `claudecode/toolUseId`. Each server advertises a timeout of 604,800,000 ms. This does not change Felan's tool deadlines. When a steer accompanies tool results, the CLI must acknowledge it before Felan sends the results on the MCP socket. If the CLI answers a parked call itself, Felan discards that process and rebuilds the next turn from Felan's history.

## Build and run

Build both binaries from the repository root:

```sh
cargo build --locked --release -p felan-daemon-bin -p felan-ext-claude-code --bin felan-daemon --bin felan-claude-mcp
```

Keep `felan-claude-mcp` next to the executable that loads the provider. The program only forwards stdio to the supplied socket. A later change to the executable entry point can use `run_claude_code_mcp_stdio` directly instead of shipping a separate program.

Discovery, prompts and tool calls do not use Node. The host helper still uses Node to rebuild Claude's transcript when live reuse or ordinary resume cannot continue it. The helper also writes the bridge diagnostics for history and prompt-capture failures.

## Check

Run `cargo test --locked -p felan-ext-claude-code` from the repository root. Add `--features migration` from an isolated shell with Node 22.23.4 on `PATH` to replay the CLI and provider fixtures and check the history importer. Run `node crates/felan-ext-claude-code/tests/record-all.mjs` to check the current recordings against the built TypeScript package. Add `--write` to update those recordings deliberately. The recorder sets an isolated home, denies dependency installation and uses only its fake CLIs.

The current recordings cover CLI detection and status, query arguments and protocol failures, socket tools and cancellation, activation and model-cache changes, steers, a parked call, and transcript ordering. The old Agent SDK recordings remain for reference. Recorders tied to SDK internals are not part of `record-all.mjs` now that the original no longer exports those APIs.

The two daemon cases use fake CLIs and temporary stores. The packaged case is `migration/session-cases/scenarios-packaged/claude-code-worker/record.mjs`. The standalone k7b fixture runner is `migration/session-cases/scenarios-k7b/claude-code.mjs`. Pass an absolute `--daemon-cmd` to use the release Rust daemon. The k7b runner compares against the recorded original by default. To make a fresh capture, run it against the original with `--write --reference=<new temporary directory>`, then pass the same `--reference` without `--write` to compare. Run the daemon cases one at a time because they share the session comparison directory.
