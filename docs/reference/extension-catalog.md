# Extension catalog

Felan publishes portable packages under `@felan-ai/*`. The local daemon composes
the source-controlled built-ins listed here; the TUI presents them. Local
clients can supply additive external extension paths with `--extension`/`-e`;
remote creates cannot. The host's `piExtensions.user` and `piExtensions.project`
opt-ins apply to every new root, including ACP, headless, web-created and
imported sessions. Children load their root's external extension paths, with
worker tool allowlists still limiting active tools.

Only the creating TUI prompts for project folder trust. Other creators skip
undecided folders without saving a decision and load already-trusted folders.
The host does not install arbitrary npm packages or load Pi project settings.
The separate `piExtensions.llamaCpp` opt-in remains root-only for any client.

## Composition layers

| Package | Capability | Local TUI surface | Conditions |
| --- | --- | --- | --- |
| [`@felan-ai/felan`](../../apps/felan/README.md) | Account-free local terminal host | `felan` binary and interactive TUI | Node.js 22.19.0 or newer; provider credentials configured locally |
| [`@felan-ai/agent-core`](../../packages/agent-core/README.md) | Runtime contracts, base prompt, coding tools, Pi composition | Local host runtime | Required by extensions |
| [`@felan-ai/ext-subagents`](../../packages/ext-subagents/README.md) | Asynchronous child agents, lifecycle tools, and optional classifier-guided catalog routing | `/agents`, `Alt+A`, agent rail | Local host supplies `SubagentHost`; routing also needs an injected classifier |
| [`@felan-ai/ext-ask-user`](../../packages/ext-ask-user/README.md) | One-question and one-to-four-question structured input | TUI question wizard | Host supplies `AskUserHost` |
| [`@felan-ai/ext-tasks`](../../packages/ext-tasks/README.md) | Shared dependency-aware session task graph | `/tasks`, `Ctrl+Shift+T` | Session storage required |
| [`@felan-ai/ext-prewalk`](../../packages/ext-prewalk/README.md) | Same-session planner-to-implementation handoff | `/prewalk` | Authenticated target model and explicit mutation tool |
| [`@felan-ai/ext-context`](../../packages/ext-context/README.md) | Progressive nested `AGENTS.md`/`CLAUDE.md` loading | `/progressive-context` | Structured reads or decoded `@file` blocks |
| [`@felan-ai/ext-context-view`](../../packages/ext-context-view/README.md) | Estimated context-window usage inspector | `/context` | Inline by default, optional TUI overlay, or compact headless report |
| [`@felan-ai/ext-fusion`](../../packages/ext-fusion/README.md) | Parallel model answers, automatic comparison, and explicit user-triggered synthesis | `/fusion <prompt>` | Authenticated models in the current session scope; local interactive TUI review |
| [`@felan-ai/ext-insights`](../../packages/ext-insights/README.md) | Local session analytics reports | `/insights` | Host-owned bounded session discovery and report storage |
| [`@felan-ai/ext-prompt-history`](../../packages/ext-prompt-history/README.md) | Prompt history search | `Ctrl+R`, `Cmd+R` | TUI-only; inline by default, optional overlay |
| [`@felan-ai/ext-memory`](../../packages/ext-memory/README.md) | Portable Markdown memory schema and checkpoint integration | `/memory` through local host | Host supplies memory coordinator for processing |
| [`@felan-ai/ext-output-style`](../../packages/ext-output-style/README.md) | Validated model-response style instructions | Root and child system prompts | Host selects a built-in style or supplies `custom` instructions inline or from a host-loaded file |
| [`@felan-ai/ext-web-access`](../../packages/ext-web-access/README.md) | Bounded URL discovery and matching text/PDF passages | `web_search`, `fetch_content` | Provider credentials/endpoints, PDF limits, domain policy, and SSRF ranges |
| [`@felan-ai/ext-mcp`](../../packages/ext-mcp/README.md) | OAuth-only remote MCP gateway | `/mcp` | Local host supplies OAuth credentials/callbacks |
| [`@felan-ai/ext-felan-api`](../../packages/ext-felan-api/README.md) | Single authenticated Felan REST API gateway | `felan_api` | `FELAN_API_KEY` or explicit factory `apiKey`; local built-in is disabled when no key is present |
| [`@felan-ai/ext-browser`](../../packages/ext-browser/README.md) | Reviewed `agent-browser` CLI integration with configurable existing-browser consent | Model-facing `browser` and local `browser_authorize` tools | Reviewed CLI; Chrome, consent policy, and attachment authorization are host-owned |
| [`@felan-ai/ext-markitdown`](../../packages/ext-markitdown/README.md) | Bounded document conversion through ordinary `read` | `/markitdown` | Managed `markitdown` executable |
| [`@felan-ai/ext-background-bash`](../../packages/ext-background-bash/README.md) | Provider-neutral foreground/background Bash, PTY input, process registry and logs | `/processes`, `Ctrl+Shift+J` | POSIX process utilities; PTY only when requested; programmatic consumers supply a presentation host |
| [`@felan-ai/ext-codex`](../../packages/ext-codex/README.md) | GPT-specific `apply_patch` replacement, OpenAI request controls, and Codex image models | Model-selected editing replacement; images through `generate_images` | Editing requires a GPT model on exact `openai`/`openai-codex`; images require the Models service, `imageGeneration`, and legacy `openai-codex` login |
| [`@felan-ai/ext-claude-code`](../../packages/ext-claude-code/README.md) | Claude plan transport; Felan retains its loop, tools, and history | `/claude-code [status\|install]`, `/model claude-code/<model-id>` | macOS/Linux host, explicitly installed managed Agent SDK, and local Claude Code login; see the [guide](../user-guide/claude-code.md) |
| [`@felan-ai/ext-antigravity`](../../packages/ext-antigravity/README.md) | Antigravity models through `agy`. Felan keeps its loop, tools, and history. | `/model antigravity/<model-id>` | On by default. Requires a macOS or Linux host and `agy` 1.5.0 or newer with a local login. See the [guide](../user-guide/antigravity.md). |
| [`@felan-ai/ext-discretestack`](../../packages/ext-discretestack/README.md) | DiscreteStack model provider | `/login` and `/model`; no model-facing tools | Enabled by default; requires a stored API key or `DISCRETESTACK_API_KEY`. See [configuration](../user-guide/configuration.md#discretestack-provider) |
| [`@felan-ai/ext-rtk-optimizer`](../../packages/ext-rtk-optimizer/README.md) | Command rewriting and output compaction | `/rtk` | Compaction ships; rewriting needs `rtk` |
| [`@felan-ai/ext-codebase-memory`](../../packages/ext-codebase-memory/README.md) | Structural code index, symbol reads, and bounded grep augmentation | `/codebase-memory` and four model tools | Exact reviewed `codebase-memory-mcp` 0.11.0 binary |
| [`@felan-ai/ext-powerline`](../../packages/ext-powerline/README.md) | ANSI-aware local status footer | TUI footer | TUI sessions only; enabled by default locally |
| [`@felan-ai/ext-session-title`](../../packages/ext-session-title/README.md) | Automatic first-prompt session names | Persisted Pi session name | Host-controlled root-session modes; enabled by default locally |
| [`@felan-ai/ext-session-compaction`](../../packages/ext-session-compaction/README.md) | Bounded verified compaction and active-lineage recall | `session_recall` | Pi session lifecycle; enabled by default locally |

## Breaking integration change

`@felan-ai/ext-background-bash` 0.11.0 requires programmatic consumers to supply
a presentation host for process views. Daemon-backed Felan clients provide it;
standalone consumers must adapt before upgrading.

## Host ownership rules

Portable extensions own schemas, validation, lifecycle behavior, and
model-facing contracts. The daemon owns credentials, storage roots, installation,
browser callbacks, and admission policy; clients own presentation and themes.
Cloud/team integration remains host-specific.
The package README for each extension is the API and development reference.

## Local defaults

Every listed built-in is enabled unless its key is explicitly set to `false` in
`$FELAN_AGENT_DIR/settings.json`. Binary-backed features can still remain
inactive when their runtime dependency is unavailable. The local host offers
interactive dependency onboarding; cloud and headless hosts should preinstall
dependencies or disable the affected feature.

The Powerline package is hostless by default, but the local TUI binds it to
local subscription usage and enables it by default. Set
`builtinExtensions.powerline` to `false` to disable it.

See [Configuration](../user-guide/configuration.md),
[Runtime dependencies](runtime-dependencies.md), and
[Runtime and security](../concepts/runtime-and-security.md).
