# @felan-ai/ext-antigravity

Use Antigravity models in Felan through Google's official Antigravity CLI, `agy`.
Felan keeps the agent loop, tools, approvals, and conversation history. The
`antigravity` provider gives `agy` access to Felan's tools through an MCP server.

## Requirements and setup

- Run Felan on macOS or Linux. Windows is not supported.
- Install `agy` 1.5.0 or newer on the machine that runs Felan. Run `agy` in a
  terminal on that machine and finish signing in. Felan's `/login` does not
  sign in this provider.
- Read [Google's terms](#googles-terms) before you use the provider.

The provider is on by default. Start a new session or use `/reload`, then
choose an `antigravity/<model-id>` entry in `/model`. To turn the provider off,
choose Antigravity in `/settings` and set `enabled` to `false`.

The extension registers models only if it finds `agy` on a supported host,
verifies that the version is at least 1.5.0, and obtains at least one valid row
from `agy models`. If a check fails, Felan logs one `Antigravity provider not
registered` entry for that activation and does not register the provider.

The entry is a warning, with three exceptions that Felan logs at debug level
because they need no attention: `agy` is not on `PATH`, the host is not macOS
or Linux, or the `PI_OFFLINE` environment variable is set. Felan does not look
for `agy` while `PI_OFFLINE` is set, because every Antigravity request needs
the network.

Felan creates a session only when a model provider is configured. The provider
registers inside the session, so the Felan host calls `isAntigravityReady`
before it creates one. That function runs the checks that need no network: the
`enabled` setting, the host platform, the `agy` executable and its version.
Antigravity can therefore be the only model provider.

## Settings

Use `/settings`, or edit `extensionConfig["antigravity"]` in
`$FELAN_AGENT_DIR/settings.json`:

```json
{
  "extensionConfig": {
    "antigravity": {
      "enabled": false
    }
  }
}
```

| Setting | Default | Meaning |
| --- | --- | --- |
| `enabled` | `true` | Boolean. Set to `false` to keep the extension from looking for `agy` and registering the provider. |
| `pathToAgyExecutable` | unset | Absolute path to the executable. If unset, Felan looks for `agy` on `PATH`. |
| `contextWindow` | unset | Positive integer that overrides the estimated context window in tokens for every Antigravity model. |

Felan loads the built-in by default. Set `builtinExtensions.antigravity` to
`false` to stop Felan from loading it at all.

## Models

Felan reads `agy models` on activation and caches the successful list by
executable path for the life of the Felan process. Restart the Felan daemon to
pick up new models. `/reload` applies settings but does not refresh the list.
Felan keeps a failed listing for one minute before it runs `agy models` again,
so a signed-out or offline `agy` delays one new session and not each one.

`agy models` lists one row per model and effort tier. Felan groups a family
when the list includes at least two tiers for it. For example, Felan groups
`gemini-4-hydrogen-low` and `gemini-4-hydrogen-high` into one `/model` entry,
`antigravity/gemini-4-hydrogen`. The thinking level selects the matching tier
when one exists. Otherwise the provider uses the nearest lower tier, or the
lowest tier if there is no lower one. Felan does not offer thinking levels
above the highest tier in the family.

The provider accepts text only. It does not send images to `agy`.

Felan reports token counts from `agy` and displays a cost of zero. Usage
counts against your Antigravity plan quota. Felan cannot see your bill.

`agy` does not report context windows. Felan estimates 1,000,000 tokens for
model IDs that start with `gemini-` and 200,000 tokens for other IDs. Set
`contextWindow` to override both estimates.

## How it works

Felan starts one `agy` child process per live session that uses the provider,
with `--input-format stream-json --output-format stream-json`. It keeps the
process between prompts and stops it after 10 idle minutes or when the session
shuts down. After an idle stop, a later prompt resumes the same Antigravity
conversation if the history still matches.

Felan runs `agy` in a private session directory under
`<agent storage>/antigravity/sessions/<session id>`. It does not start `agy` in
your workspace, so the CLI does not load the workspace's `.agents` configuration.

Felan writes its system prompt into the custom agent's instructions after the
tool policy. `agy` adds its own system prompt, which the provider cannot remove.

A request without a session and without tools, such as a session title or a
compaction summary, runs as its own short `agy` conversation. Its agent
instructions ask for a text reply and leave out the tool policy. Felan stops
that process and removes its directory when the reply arrives.

## Tool policy

Felan owns every tool. The extension limits what `agy` can run in five ways:

1. The custom agent sets `tools: []`. This removes Antigravity's file, shell,
   browser, and web tools from the model's tool list.
2. The extension passes session-only deny rules for `command`, `write_file`,
   `read_file`, `read_url`, `execute_url`, and `download_url`.
3. A `PreToolUse` hook denies every tool call except calls to the Felan tools.
   The model still sees `list_resources`, `read_resource`, and `manage_task`,
   but the hook denies them.
4. The custom agent's instructions begin by telling the model to use only
   Felan tools.
5. The provider checks the CLI's event stream. If a tool Felan does not own
   completes, the provider stops the process and fails the turn.

The extension never uses `--dangerously-skip-permissions`.

The model sees Felan tools as `mcp_felan_<tool>`. The MCP server holds each
request open without a timeout while Felan applies its normal approval policy
and runs the tool. `agy` sends one request at a time, so Felan receives even
parallel calls from the model one after another.

## Known limits

- The provider cannot pass an output token limit or sampling settings to
  `agy`. One-off requests such as session titles count against your plan quota
  like any other turn.
- An Antigravity conversation keeps its original instructions. If Felan's
  system prompt changes within the update budget, the next prompt carries a
  short update. A larger change starts a new Antigravity conversation.
- The provider also starts a new conversation after compaction, session tree
  navigation, an aborted or failed turn, an interruption while a tool call
  was waiting, or a transcript mismatch. Felan replays its transcript as text
  and truncates it to the limits in [`src/prompt.ts`](src/prompt.ts). The replay
  does not reuse the previous conversation's prompt cache.
- Cancelling a turn stops the `agy` process.
- `agy` still loads global customizations, including settings under
  `~/.gemini/config`. Global rules and skill text can reach the model. The hook
  denies calls to tools from global MCP servers.
- `agy` updates itself. Felan checked the CLI behavior on `agy` 1.5.25. Run the
  live check after an update.
- The extension does not expose Antigravity delegation commands. Use Felan
  subagents for delegation.

## Privacy and files

`agy` sends prompts, tool arguments, and tool results to Google under your
Antigravity account. The extension does not read or store Google credentials
or connect to Google. `agy` handles sign-in and network requests. It stores
its conversations under `~/.gemini/antigravity-cli` by default.

The session directory holds `.agents/agents/felan/agent.md` with Felan's system
prompt, `.agents/mcp_config.json`, `.agents/hooks.json`, `mcp-shim.mjs`, and
`tool-hook.mjs`. Felan uses mode `0700` for the session and configuration
directories and `0600` for their generated files. It removes the session
directory when the session shuts down. The MCP bridge listens on a Unix
socket in a private directory under the OS temp directory.

## Google's terms

This package is not affiliated with or endorsed by Google. Google's terms
govern whether you can use it for a particular purpose. Read the
[Antigravity terms](https://antigravity.google/terms) and
[FAQ](https://antigravity.google/docs/faq) before enabling it.

As of 2026-11-30, section 6 of the Antigravity terms permits running the
unmodified harness through supported interfaces. It names headless mode and
configuration through custom agents, MCP servers, and hooks. It prohibits using
Antigravity credentials outside the official runtime, modifying or bypassing
the runtime, and repurposing the harness as a raw model proxy for an external
agent loop or inference backend. It also prohibits sharing, pooling, or
reselling individual entitlements across users.

The provider uses only the official binary and supported configuration. Felan
keeps its own agent loop and restricts `agy` to Felan's tools. Decide whether
that use fits Google's terms before you select an Antigravity model. If you
decide against it, set `enabled` to `false`. Until then Felan runs only
`agy --version` and `agy models` when a session starts, unless Antigravity is
your only provider. In that case Felan starts sessions on an Antigravity
model. Google may suspend Antigravity access for violations.

Each user must sign in to `agy` with their own account. Do not share one
Antigravity login across a team or a hosted deployment.

## Troubleshooting

- If `/model` has no `antigravity` entries, check that `enabled` is not
  `false`. If Felan cannot find `agy` on the daemon's `PATH`, set
  `pathToAgyExecutable`. Check that `agy --version` reports 1.5.0 or newer and
  that `agy models` lists at least one model. The `Antigravity provider not
  registered` entry in `$FELAN_AGENT_DIR/storage/agent/logs/felan.jsonl` names
  the failed check.
- If Antigravity is your only provider and Felan reports `No model is
  available. Log in with /login or configure a provider API key.`, Felan found
  no usable `agy` before the session started. The same entry names the failed
  check.
- If Antigravity is your only provider and a prompt fails with `Model
  unknown/unknown is not available. Log in with /login or choose another
  model.`, the session started without a model because `agy models` failed,
  for example offline or signed out. Fix it, wait one minute, then start a new
  session.
- If Felan reports ``Antigravity is not signed in. Run `agy` and sign in, then retry.``,
  run `agy` in a terminal on the Felan host and sign in.
- If a turn fails because Antigravity completed a tool Felan does not own, stop
  using the provider and run the live check. The installed CLI did not honor
  the tool policy.

## Development

```sh
pnpm --filter @felan-ai/ext-antigravity build
pnpm --filter @felan-ai/ext-antigravity type-check
scripts/test-isolated.sh pnpm --filter @felan-ai/ext-antigravity test -- --maxWorkers=2
```

Unit tests do not start the real `agy`. After a build, run the live check from
the repository root:

```sh
node packages/ext-antigravity/scripts/live-check.mjs [--model <id>]
```

This is the only package check that spends plan quota. It runs a tool round
trip, a follow-up turn, a tool policy check, and a tool error through the real
CLI. Run it after an `agy` update. See [`AGENTS.md`](AGENTS.md) for verified CLI
behavior.
