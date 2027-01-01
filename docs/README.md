# Felan documentation

Felan Code is an open-source, model-portable coding agent built for cost-efficient,
verifiable software work. Start with the path that matches what you are trying
to do.

## Use Felan Code locally

- [Getting started](getting-started.md) — install Felan Code, connect a model, and
  run the first session.
- [Local CLI](user-guide/local-cli.md) — invocation, sessions, storage, and the
  local resource policy.
- [Configuration](user-guide/configuration.md) — settings, built-ins, agent
  definitions, skills, and feature-specific files.
- [Commands and shortcuts](user-guide/commands-and-shortcuts.md) — Felan-owned
  commands and navigation controls.
- [Model Fusion](user-guide/fusion.md) — compare independent model answers
  before explicitly combining them.
- [Claude Code provider](user-guide/claude-code.md) — use Claude plan login
  through the installed Claude Code CLI while Felan keeps the tools and agent loop.
- [Antigravity provider](user-guide/antigravity.md) explains how to use your
  Antigravity login through `agy`.
- [Agents, tasks, and Prewalk](user-guide/agents-tasks-and-prewalk.md) — parallel
  work, the shared task graph, and same-session model handoff.
- [Context and memory](user-guide/context-and-memory.md) — project
  instructions, Agent Skills, and local-first project memory.
- [Web, MCP, browser, and documents](user-guide/web-mcp-and-browser.md) —
  bounded research and external-tool workflows.

## Understand the system

- [Architecture](concepts/architecture.md) — ownership from the local host,
  through extensions, to Agent Core and Pi.
- [Daemon and client communication](diagrams/daemon-client-communication/README.md)
  — an animated walk-through of connecting, framing, streaming, fan-out,
  recovery, commits, and rendering.
- [Classifier decisions and response latency](concepts/classifier-lifecycle.md)
  — which decisions gate the first response and which run later.
- [Runtime and security](concepts/runtime-and-security.md) — permissions,
  trusted boundaries, credentials, and untrusted content.
- [Efficient execution and savings](concepts/efficient-execution.md) —
  correctness-first optimization, estimated savings, and claim boundaries.
- [Local memory architecture](concepts/local-memory.md) — checkpointing,
  staging, validation, publication, and session projections.
- [ADR 0001](decisions/0001-retain-local-memory-as-standard-sessions.md) — why
  local memory workers use standard, segregated, read-only-inspectable sessions.
- [ADR 0007](decisions/0007-compose-tools-through-local-code-mode.md) — historical
  decision superseded by ADR 0010.
- [ADR 0010](decisions/0010-retire-code-mode.md) — why code mode and nested
  tool invocation were retired after benchmark evaluation.
- [ADR 0014](decisions/0014-own-jev-classifier-service.md) — historical Jev
  extension placement, superseded by ADR 0016.
- [ADR 0015](decisions/0015-agent-core-structured-logger.md) — why Agent Core
  owns a small structured logger and hosts own destinations.
- [ADR 0016](decisions/0016-jev-classifier-in-agent-core.md) — historical owned
  Jev client placement, superseded by ADR 0018.
- [ADR 0018](decisions/0018-use-pi-classifier-runtime.md) — why native Pi
  classifiers sit behind Felan's portable capability and host-owned selection.
- [ADR 0017](decisions/0017-session-compaction-methods.md) — why session
  compaction exposes mutually exclusive summary and classifier methods.
- [ADR 0044](decisions/0044-bridge-claude-code-through-managed-agent-sdk.md) —
  historical Claude Code transport decision, superseded by ADR 0053.
- [ADR 0045](decisions/0045-compact-before-prompt-cache-expiry.md) — why idle
  sessions may compact before a known prompt-cache expiry without native fallback.
- [ADR 0052](decisions/0052-install-optional-dependencies-under-host-policy.md) —
  why the daemon installs add-ons under host policy instead of showing a
  setup checklist.
- [ADR 0053](decisions/0053-run-claude-code-through-the-installed-cli.md) —
  why Felan runs the user's installed Claude Code CLI.
- [Extension catalog](reference/extension-catalog.md) — every first-party
  package, its host boundary, commands, and runtime conditions.
- [Runtime dependencies](reference/runtime-dependencies.md) — external
  executables, installation policy, and unavailable behavior.

## Integrate Felan

- [Client sign-in file](reference/client-sign-in.md) documents the shared local
  sign-in format for client implementers.
- [Workspace protocol](reference/workspace-protocol.md) documents how clients
  open workspace views and which methods each access level allows.
- [`@felan-ai/agent-core`](../packages/agent-core/README.md) — portable runtime
  contracts and Pi session composition.
- [Extension catalog](reference/extension-catalog.md) — entry points for all
  first-party extensions.
- [Architecture](concepts/architecture.md) — what belongs to a host versus a
  portable extension.

### Package README index

The package READMEs are the canonical npm-facing API and development references:

- [`@felan-ai/felan`](../apps/felan/README.md)
- [`@felan-ai/daemon`](../apps/daemon/README.md)
- [`@felan-ai/agent-core`](../packages/agent-core/README.md)
- [`@felan-ai/ext-ask-user`](../packages/ext-ask-user/README.md)
- [`@felan-ai/ext-background-bash`](../packages/ext-background-bash/README.md)
- [`@felan-ai/ext-browser`](../packages/ext-browser/README.md)
- [`@felan-ai/ext-claude-code`](../packages/ext-claude-code/README.md)
- [`@felan-ai/ext-antigravity`](../packages/ext-antigravity/README.md)
- [`@felan-ai/ext-codex`](../packages/ext-codex/README.md)
- [`@felan-ai/ext-context`](../packages/ext-context/README.md)
- [`@felan-ai/ext-context-view`](../packages/ext-context-view/README.md)
- [`@felan-ai/ext-discretestack`](../packages/ext-discretestack/README.md)
- [`@felan-ai/ext-insights`](../packages/ext-insights/README.md)
- [`@felan-ai/ext-prompt-history`](../packages/ext-prompt-history/README.md)
- [`@felan-ai/ext-markitdown`](../packages/ext-markitdown/README.md)
- [`@felan-ai/ext-mcp`](../packages/ext-mcp/README.md)
- [`@felan-ai/ext-felan-api`](../packages/ext-felan-api/README.md)
- [`@felan-ai/ext-fusion`](../packages/ext-fusion/README.md)
- [`@felan-ai/ext-memory`](../packages/ext-memory/README.md)
- [`@felan-ai/ext-output-style`](../packages/ext-output-style/README.md)
- [`@felan-ai/ext-powerline`](../packages/ext-powerline/README.md)
- [`@felan-ai/ext-session-title`](../packages/ext-session-title/README.md)
- [`@felan-ai/ext-session-compaction`](../packages/ext-session-compaction/README.md)
- [`@felan-ai/ext-prewalk`](../packages/ext-prewalk/README.md)
- [`@felan-ai/ext-rtk-optimizer`](../packages/ext-rtk-optimizer/README.md)
- [`@felan-ai/ext-subagents`](../packages/ext-subagents/README.md)
- [`@felan-ai/ext-tasks`](../packages/ext-tasks/README.md)
- [`@felan-ai/ext-web-access`](../packages/ext-web-access/README.md)

Felan Code's local application loads source-controlled built-ins and external
extension paths explicitly supplied by local clients. The host's opt-in
`piExtensions.user` and `piExtensions.project` settings load Pi's standard user
and trusted project directories for every new root, including ACP, headless,
web-created and imported sessions; children inherit their root's paths. Only
the creating TUI prompts for folder trust; other creators skip undecided
folders, and remote creates cannot supply explicit paths. Public extension
packages are composition building blocks
for Felan hosts; they are not ambient plugins automatically discovered by the
local CLI.

## Compare local coding agents

- [Comparison guide](comparisons/README.md) — choose a focused comparison.
- [Felan Code vs Codex](comparisons/codex.md)
- [Felan Code vs OpenCode](comparisons/opencode.md)
- [Felan Code vs Claude Code](comparisons/claude-code.md)
- [Felan Code vs Pi](comparisons/pi.md)
- [Felan Code vs Oh My Pi](comparisons/oh-my-pi.md)
- [Technical feature matrix](comparisons/feature-matrix.md)
- [Sources and methodology](comparisons/methodology.md)

Comparison pages are dated source reviews of local terminal behavior. They do
not compare model quality, pricing, or separate web and IDE products.

The previous top-level paths remain compatibility pages:

- [Legacy comparison path](comparison.md)
- [Legacy release path](releasing.md)
- [Legacy runtime-dependency path](runtime-dependencies.md)
- [Legacy upstream-review path](upstream-extensions.md)

## Contribute and maintain

- [Contributing](../CONTRIBUTING.md) — setup and contribution expectations.
- [Architecture map](maintainers/architecture-map.md) — code ownership,
  starting points, and verification commands.
- [Savings metrics design](maintainers/savings-metrics-design.md) — implemented
  reporting contracts, local persistence, and remaining follow-up decisions.
- [Release process](maintainers/releasing.md) — package selection, trusted
  publishing, and packed audits.
- [Upstream extension reviews](maintainers/upstream-extensions.md) — immutable
  adaptation and review baselines.

## Documentation ownership

To keep details from drifting:

- the root [`README.md`](../README.md) owns product positioning and the first
  successful run;
- `docs/user-guide/` owns local user workflows and configuration;
- `docs/concepts/` owns architecture and trust boundaries;
- `docs/decisions/` records accepted architecture choices and trade-offs;
- package READMEs own public APIs, host contracts, and package development;
- `docs/maintainers/` owns release and provenance procedures; and
- `docs/comparisons/` owns dated competitor claims and source snapshots.
