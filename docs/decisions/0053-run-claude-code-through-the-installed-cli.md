# ADR 0053: Run Claude Code through the installed CLI

> Status: Accepted
> Date: 2026-12-12
> Deciders: Felan maintainers
> Related: [ADR 0044](0044-bridge-claude-code-through-managed-agent-sdk.md), [Claude Code guide](../user-guide/claude-code.md), [upstream tracking](../maintainers/upstream-extensions.md#claude-code-bridge)

## Context

ADR 0044 kept Felan's tools and session history while using a separately
managed Anthropic runtime for model requests. That approach required a download
for users who already had Claude Code. Felan fetched a proprietary package and
had to maintain a pinned lockfile for it.

## Decision

Supersede ADR 0044. Run the user's installed `claude` on macOS and Linux over
stream-JSON. Discover it on `PATH` or take the executable selected by
`pathToClaudeCodeExecutable`. Felan downloads nothing for this provider. The
transport does not set `CLAUDE_CODE_ENTRYPOINT`; the CLI classifies itself.
The transport ignores unknown message types for forward compatibility and
still validates the messages it handles.

Felan keeps the agent loop, approvals, tools, and canonical history. Claude
Code reaches Felan's active tools through a stdio MCP shim backed by a private
Unix socket. Felan infers sign-in from Claude Code's ability to list models;
this is not a separate authentication check.

## Alternatives Considered

- Keep the managed runtime. It pins the behavior Felan tests against, but
  retains the proprietary download and the lockfile maintenance burden.
- Use only the Anthropic API-key provider. It avoids this bridge, but does not
  provide a way to use the user's existing Claude Code login.

## Consequences

- Claude Code can update itself independently, so Felan can encounter versions
  it has not tested. `--thinking`, `--thinking-display`, and `--max-turns` are
  not listed in `claude --help`. The stream-JSON control messages `initialize`,
  `interrupt`, `apply_flag_settings`, and `get_settings` are not a published
  contract. A compatible version number does not guarantee compatible behavior.
- The vendored bridge now differs from upstream pi-claude-bridge at the query
  and MCP boundaries. Future upstream syncs must preserve those adaptations.
- Subprocess behavior was verified against a fake CLI fixture, not a live
  signed-in CLI. The tests do not establish live service compatibility.
- Before release, confirm whether the Anthropic plan-usage terms cited in ADR
  0044 for the Agent SDK also cover an application that runs `claude` directly.
