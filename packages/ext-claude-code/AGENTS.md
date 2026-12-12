# Claude Code Extension

- Preserve pi-claude-bridge 0.9.3 attribution (Eli Dickinson; originally based on Prateek Sunal's claude-agent-sdk-pi) in LICENSE, NOTICE, and the root NOTICE. The vendored baseline is commit `874fa7c2678456336f23b64e784e2057e608d83e`.
- Keep upstream tabs and double quotes in `src/bridge/` so upstream changes remain diffable. Felan-owned files use two spaces and single quotes.
- Import Pi APIs only through `@felan-ai/agent-core`.
- This is a host-only I/O exception: the extension resolves and spawns the user's installed `claude` on the Felan process's host and serves Felan's tools over a private Unix socket through a stdio shim. `cc-session-io` reads and writes Claude Code session JSONL under `CLAUDE_CONFIG_DIR`; bridge debug and diagnostics logs use the activation `agentDir` (with explicit debug environment overrides). Keep other host operations behind `AgentRuntime`.
- The extension never downloads or loads the Claude Agent SDK. Never add Anthropic or MCP packages to dependency fields. Keep the stream-JSON and MCP boundaries Felan-owned rather than copying proprietary code or declarations.
- `src/bridge/` retains upstream's checked non-strict TypeScript settings: strict null checking adds assertions around state-machine invariants without proving them. Package configuration disables `strict`, `noUncheckedIndexedAccess`, and `exactOptionalPropertyTypes`, retains `verbatimModuleSyntax`, and enables upstream's unused-code, fallthrough, and return checks. Preserve state-machine behavior with tests.
- Keep `__test` hooks and the query override seam available for offline upstream test parity. Behavioral subprocess tests run the fake CLI in `test/fixtures`; tests must never run the real Claude Code or use real user storage.
