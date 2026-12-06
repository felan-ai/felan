# Antigravity Extension

- This is original Felan code. Do not copy source from pi-agy or any other bridge. NOTICE credits pi-agy for the design only.
- Import Pi APIs only through `@felan-ai/agent-core`. Keep the package free of runtime dependencies.
- This is a host-only I/O exception: the package spawns the user's installed `agy` CLI, writes that process's session configuration under `<agentDir>/antigravity/`, and listens on a Unix socket in the OS temp directory. Keep other host operations behind `AgentRuntime`. macOS and Linux only.
- `agy` owns Google sign-in and all network traffic. Never read, copy or log its credentials, never call a Google endpoint, and never pass `--dangerously-skip-permissions`.
- Felan owns every tool. Run each `agy` process in its private session directory, never the user's workspace, and keep all of these in place:
  - the custom agent has `tools: []`;
  - the `--settings` deny rules cover `command`, `write_file`, `read_file`, `read_url`, `execute_url` and `download_url`;
  - the `PreToolUse` hook denies every tool that is not on the `felan` MCP server;
  - the agent body starts with the tool policy text, or for a one-off request without tools, with the text-only instruction;
  - the provider stops the process and fails the turn when a tool outside the `felan` MCP server completes.
- The MCP bridge parks a call and never executes it. Felan runs the tool under its own approval policy and returns the result on the next provider call.
- Activation and `isAntigravityReady` share the local checks in `src/index.ts`: settings, platform, executable and version. Felan's host calls `isAntigravityReady` before it creates a session, and the daemon awaits it while it answers `host.status`. Keep it free of network calls: `agy models` takes 10 seconds to fail offline, so only activation lists models.
- The provider is on unless `enabled` is `false`, so activation runs on every host. A machine without `agy` on `PATH`, an unsupported platform and `PI_OFFLINE` must log at `debug`, never `warn`. `PI_OFFLINE` stops activation before it looks for `agy`. `scripts/test-isolated.sh` sets it, and that is what keeps the tests of other packages from running a developer's installed `agy`.
- Tests must not spawn the real `agy` or use real user storage. `scripts/live-check.mjs` is the only check that spends plan quota. Run it by hand after an `agy` update, because the CLI updates itself.

## Verified `agy` behavior

Observed on `agy 1.5.25`, macOS arm64, with `--input-format stream-json --output-format stream-json`.

- `agy models` prints one `id<TAB>name` row per model and effort tier, for example `gemini-4-hydrogen-high`. `--model` takes that exact id.
- The process emits `init` before any input, then waits. A prompt is one stdin line: `{"event":"user","message":{"content":"..."}}`. Only text content is accepted.
- `init.tools` is a fixed list. It omits MCP tools and does not change with the agent, so it is not evidence of what a session can call. `init.agent` echoes the selected agent, and an unknown agent exits with code 1.
- Workspace agents load from `.agents/agents/<name>/agent.md`. With `tools: []` the model sees the eager MCP tools plus `list_resources`, `read_resource` and `manage_task`. Without the field it also gets `read_file`, `search_web` and others. Naming an MCP tool in `tools` fails with exit code 3.
- A conversation keeps the agent body it started with. Rewriting `agent.md` has no effect in the same process or after `--conversation` resume. A 45,000-character body is not truncated.
- An MCP tool marked `"eager": true` in `.agents/mcp_config.json` is called as `mcp_<server>_<tool>`. A lazy tool needs a built-in file read, which the tool policy denies, so every Felan tool must be eager.
- `agy` sends MCP calls one at a time, and the next call arrives only after the previous reply. With `"timeoutSeconds": -1` a call can stay open past the default 180 seconds.
- A `permissions.deny` rule fails a built-in call with `Matches user-configured deny rule`. A `PreToolUse` hook that returns `{"decision":"deny","reason":"..."}` fails it with `tool call denied by pre-tool hook`, and the model sees the reason. `{"decision":"auto_approve"}` lets a Felan MCP call run in the default permission mode.
- A finished `agent_response` step carries the usage of that model call. `output_tokens` includes `thinking_tokens`, and `input_tokens` excludes `cache_read_tokens`. `result.usage` is cumulative over the conversation.
- The stream did not include thinking text.
