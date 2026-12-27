# @felan-ai/ext-claude-code

Use Claude models in Felan through Claude Code and your Claude plan login.
Felan keeps the agent loop, conversation, tools, approvals, and user interface.
Felan runs your installed `claude` directly over its stream-JSON CLI. A local
MCP server exposes Felan's tools to Claude Code. The bridge mirrors Felan
history into Claude Code sessions so resumed requests see the same conversation.
No Claude Code companion modification is required. Felan does not download the
CLI and has no Anthropic or MCP package dependencies.

## Requirements and setup

- A macOS or Linux process running Felan. Windows is not supported.
- Claude Code **2.1.322 or later** installed on that machine. Felan looks for
  `claude` on `PATH` unless you configure `pathToClaudeCodeExecutable`.
- A compatible Claude plan. Run `claude`, then `/login`, to sign in.

Start a new Felan session or run `/reload`, then choose a `claude-code` model in
`/model` (for example `/model claude-code/claude-opus-5-5`). Activation starts
Claude Code without a prompt to read its model list. If the CLI is missing,
too old, or cannot list models, the provider stays unregistered and other
providers still work.

`/claude-code status` shows the CLI path and version when detected, whether
Claude Code listed its models, provider registration, and the plan and
long-context settings. It reports incompatible CLI options separately from a
possible sign-in problem. `/claude-code` without arguments also shows status.

## Non-host runtimes

For `docker` and `daytona` workspaces, install Claude Code on the host running
the Felan process, not in the workspace image. Felan runs Claude Code locally.

The session workspace on those runtimes is usually not on the filesystem of the
process running Felan, so Claude Code cannot start in the pi session's cwd. It
runs in `<agent-storage>/claude-code/workspace` instead. Nothing is lost: the
provider path gives Claude Code no tools of its own and exposes Felan's tools
through the local MCP server, so Claude never reads the workspace itself.
Felan's own tools keep operating on the real workspace through the runtime.

Authentication still comes from the environment of the process that spawns
Claude Code, so a deployment that cannot run an interactive `claude /login`
supplies `CLAUDE_CODE_OAUTH_TOKEN` from `claude setup-token`, or an API key with
`inheritAnthropicEnvironment`. Keep that environment scoped to one tenant: these
variables and the Claude Code configuration directory are per process, not per
session. Activation reads Claude Code's model list before registering the
provider. If Claude Code does not list its models, Felan logs the failure and
leaves the provider unregistered.

## Models

The provider registers the Agent Core Anthropic catalog models that Claude Code
lists in its own `/model` picker for your login. That list depends on the Claude
Code version, your plan, and managed `availableModels` and `deniedModels`
settings. A catalog model Claude Code does not list, such as a model newer than
the installed Claude Code, is not registered. A model Claude Code lists but the
catalog lacks is not registered either; it appears after an Agent Core update.
Dated snapshot aliases are omitted.

The first activation in a Felan process asks Claude Code for the list. Later
sessions reuse it until the process restarts, the login, executable or version
changes, or `inheritAnthropicEnvironment` changes. A signed-out Claude Code still
lists its base models, so an activation also runs `claude auth status` and
leaves the provider unregistered while signed out. A signed-in answer is reused
for up to 10 minutes while the account in Claude Code's `.claude.json` and the
credential environment variables stay the same. A change to either is noticed by
the next session, and any other change to the login after at most 10 minutes.
Logins without a recorded account, such as an API key helper, are checked by
every activation. If Claude Code returns an
error or times out, Felan logs a warning, leaves the provider unregistered in
that session, and tries again on the next activation. Callers of
`activateClaudeCodeBridge` pass the list from `claudeCodeSupportedModels`.

Claude Code receives most of its `/model` lineup, including older and newly
rolled-out models, through its telemetry service. The model-list probe therefore
runs with Claude Code telemetry enabled; error reporting, the autoupdater and the
bug command stay disabled, and conversation turns keep
`CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`. Set
`CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` or `DISABLE_TELEMETRY=1` in Felan's
environment to keep the probe's telemetry off as well; Claude Code then lists
only its base models.

Models keep the catalog's Anthropic API prices, so session cost in the footer
and usage reports is an API-equivalent estimate at list prices, including
Claude Code's 1-hour cache writes. It is not your bill: Anthropic determines
plan limits, Extra Usage, and billing classification. Plan usage events are
forwarded as `anthropic-ratelimit-unified-*` response headers for compatible
footer extensions.

## Settings

Use `/settings`, or edit `extensionConfig["claude-code"]` in
`$FELAN_AGENT_DIR/settings.json`:

```json
{
  "extensionConfig": {
    "claude-code": {
      "plan": "pro",
      "longContextExtraUsage": false,
      "forceTwoHundredK": [],
      "strictMcpConfig": true,
      "autoMemoryEnabled": false,
      "inheritAnthropicEnvironment": false
    }
  }
}
```

| Setting | Default | Purpose |
| --- | --- | --- |
| `plan` | `"pro"` | `"pro"` or `"max"`; controls plan-gated long-context availability, not authentication. |
| `longContextExtraUsage` | `false` | Enable long-context models that may consume paid Extra Usage. |
| `forceTwoHundredK` | `[]` | Array of model IDs to pin to 200K context; omit `claude-code/` and `[1m]`. |
| `strictMcpConfig` | `true` | Exclude local Claude Code MCP configurations; use Felan's tools. Claude.ai-connected MCP servers are always disabled. |
| `autoMemoryEnabled` | `false` | Enable Claude Code's own auto-memory in addition to Felan's memory. |
| `pathToClaudeCodeExecutable` | unset | Optional absolute path to `claude`, instead of looking on `PATH`. |
| `inheritAnthropicEnvironment` | `false` | Preserve exported `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, and `ANTHROPIC_BASE_URL` in the Claude Code child. By default only these three variables are removed. |

Other Claude Code variables still pass through, including
`CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`,
`ANTHROPIC_MODEL`, and `ANTHROPIC_CUSTOM_HEADERS`. They can change authentication,
model selection, or request destination even when `inheritAnthropicEnvironment`
is `false`.

Invalid types, unknown fields, invalid plan values, non-string array entries, and
relative executable paths are rejected. Changes take effect on activation in a
new session or reload. Bridge settings are process-wide: in a shared daemon, the
latest activation supplies settings for subsequent calls.

Long-context support is model-specific. Fable 5.2 uses the 1M context shown in
Claude Code and requests `claude-fable-5-2[1m]`. Opus 4.6 uses 1M context on Max
or with Extra Usage; Sonnet 4.6 requires Extra Usage. Other supported 1M models
use the bridge's compatibility table. Unknown models default to 200K; use
`forceTwoHundredK` if the requested larger window is unavailable on your account.

## Compatibility and limitations

- Felan tools, tool approvals, and `ask_user` remain in Felan. Claude Code's native
  tools are disabled; Felan tools are exposed through the local MCP server.
- Project context, skills, custom and appended instructions, and structured
  `systemPromptOptions.sections` are forwarded. Extensions should use these
  structured sections rather than replace the complete system prompt.
- Felan's harness prompt is not forwarded. The bridge rejects prompts containing
  known Pi harness text rather than silently sending them. Anthropic determines
  whether a request is eligible for plan quota or Extra Usage.
- Compaction, branch summaries, and titles use isolated Claude Code queries.
  Prompt-only, tool-free calls with a single user message and no captured session
  prompt also use isolated queries, including Fusion through Felan's Models
  service. Subagents receive their own Claude Code conversations. The deprecated
  upstream AskClaude tool is not included; use Felan subagents.
- Each Felan session keeps its Claude Code process between prompts and writes
  the next prompt to it. A new thinking level is applied to the running process
  first. A change of model, tools, working directory, projected instructions, or
  bridge settings, switching thinking off or back on, or a history rewrite,
  starts a new process that resumes the conversation. The process stops when the
  session shuts down (including daemon idle eviction) or switches to another
  model; an idle process uses roughly 200–260 MB of memory.
- Compaction, tree navigation, aborts, and model switches can require rewriting
  the mirrored history. A rebuild resends history and can miss the prompt cache.
- Mid-session prompt changes may not reach Claude Code until a rebuild. Start a
  new session when updated instructions must take effect immediately.
- Claude Code settings and hooks can affect its subprocess. Review machine-local
  hooks if they duplicate Felan instructions. Enabling inherited Anthropic
  environment variables can redirect requests or change authentication/billing.
- Every Felan session using `claude-code` creates a Claude Code session JSONL
  copy under `~/.claude/projects/<cwd>/` (or
  `$CLAUDE_CONFIG_DIR/projects/<cwd>/`). These copies remain after Felan sessions
  close or are deleted and appear in Claude Code's own `/resume` list. This
  host-only bridge is not a sandbox and requires access to those files for
  history mirroring.

## Debugging

Set `CLAUDE_BRIDGE_DEBUG=1` before starting Felan to enable bridge debug output and
per-query Claude Code CLI logs:

- `claude-bridge.log` under the extension's activation `agentDir` records calls,
  history synchronization, tool results, and subprocess stderr.
- `CLAUDE_BRIDGE_DEBUG_PATH` overrides the bridge log path. CLI logs go into
  `cc-cli-logs/` beside that path.
- `claude-bridge-diag.log` under `agentDir` records exceptional invariant failures.

For session-resume errors, inspect the `syncResult:` lines and matching CLI log.
Logs can contain prompts, tool output, and other sensitive data; redact them
before sharing. For authentication errors, run `claude` and `/login` on the host.

## Development

```sh
pnpm --filter @felan-ai/ext-claude-code build
pnpm --filter @felan-ai/ext-claude-code type-check
pnpm --filter @felan-ai/ext-claude-code test
```

Tests use a fake CLI or injected query functions with isolated storage. They
never run the real Claude Code executable and do not require a Claude login.

## Attribution

Adapted from MIT-licensed
[pi-claude-bridge](https://github.com/elidickinson/pi-claude-bridge) **0.9.3** by
Eli Dickinson, commit `874fa7c2678456336f23b64e784e2057e608d83e`, originally based
on [claude-agent-sdk-pi](https://github.com/prateekmedia/claude-agent-sdk-pi) by
Prateek Sunal. See [NOTICE](NOTICE) and [LICENSE](LICENSE). Claude Code is
separately licensed and installed by the user.
