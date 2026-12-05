# Antigravity provider

Use Google's Antigravity CLI, `agy`, to run models in Felan under your
Antigravity login. Felan keeps the agent loop, tools, approvals, and history.
This provider is separate from `google`, which uses a Google API key. Choose an
`antigravity/<model-id>` entry in `/model` to use `agy`.

## Setup

1. Read [Google's terms](#googles-terms) before you use the provider.
2. Install `agy` 1.5.0 or newer on the macOS or Linux machine that runs Felan.
   Windows is not supported. Run `agy` in a terminal there and finish signing
   in. Felan's `/login` does not sign in this provider.
3. Start a new session or use `/reload`, then choose an Antigravity model in
   `/model`.

The provider is on by default. Felan offers Antigravity models when it finds
`agy`, and a machine without `agy` sees no change. To turn the provider off,
open `/settings`, choose Antigravity, and set `enabled` to `false`. You can
also edit `extensionConfig["antigravity"]` in `$FELAN_AGENT_DIR/settings.json`:

```json
{
  "extensionConfig": {
    "antigravity": {
      "enabled": false
    }
  }
}
```

Antigravity can be your only model provider. Before Felan creates a session, it
checks that `agy` is installed at a supported version. It then starts the
session on an Antigravity model.

Felan does not look for `agy` while the `PI_OFFLINE` environment variable is
set, because every Antigravity request needs the network.

Set `pathToAgyExecutable` to an absolute path if Felan cannot find `agy` on
`PATH`. Set `contextWindow` to a positive integer to override the estimated
window in tokens for all Antigravity models. Set `builtinExtensions.antigravity`
to `false` to stop Felan from loading the built-in at all.

## Choose a model and thinking level

Felan gets the model list from `agy models` when the extension activates and
keeps it for the life of the Felan process. Restart the daemon to refresh the
list. `/reload` does not refresh it. If `agy models` fails, Felan waits one
minute before it runs the command again, so a signed-out or offline `agy`
delays one new session and not each one.

If `agy` lists two or more effort tiers for a family, Felan shows one model
entry for that family. For example, `gemini-4-hydrogen-low` and
`gemini-4-hydrogen-high` appear as `antigravity/gemini-4-hydrogen`. Your Felan
thinking level selects the matching tier, the nearest lower tier if there is
no match, or the lowest tier if there is no lower one. Felan does not offer
levels above the highest tier.

Felan displays a cost of zero and reports token counts from `agy`. Usage counts
against your Antigravity plan quota. Felan cannot see your bill. The context
window is an estimate. It defaults to 1,000,000 tokens for IDs that start with
`gemini-` and 200,000 for other models.

## What Felan and Antigravity control

Felan runs tools under its usual approval policy. `agy` requests them over
MCP and waits for Felan to return the result. The bridge denies Antigravity's
own tools and stops the turn if one completes. Use Felan subagents for
delegation.

`agy` handles sign-in and sends prompts, tool arguments, and tool results to
Google. The extension does not read or store your Google credentials or connect
to Google. `agy` keeps its own conversation files under
`~/.gemini/antigravity-cli` by default. Felan runs the CLI in a private session
directory instead of your workspace. Global Antigravity rules and skills can
still reach the model. The hook denies tool calls to global MCP servers.

## Limits

- The provider sends text only. It omits images.
- Antigravity keeps its own system prompt. Felan puts its system prompt in
  the custom agent's instructions. Felan sends small instruction changes in
  the next prompt and starts a new conversation for larger changes.
- Compaction, session tree navigation, a failed or cancelled turn, an
  interrupted tool request, or a transcript mismatch starts a new Antigravity
  conversation. Felan replays a limited copy of the transcript as text without
  the old prompt cache. Cancelling a turn stops the CLI process.
- Felan checked the CLI behavior on `agy` 1.5.25. `agy` updates itself, so a
  newer installation can behave differently.

## Google's terms

This provider is not affiliated with or endorsed by Google. Read the
[Antigravity terms](https://antigravity.google/terms) and
[FAQ](https://antigravity.google/docs/faq). Google's terms govern whether
a particular use is allowed.

As of 2026-11-30, the terms permit running the unmodified Antigravity harness
through supported interfaces, including headless mode and configuration through
custom agents, MCP servers, and hooks. They prohibit using Antigravity credentials
outside the official runtime, modifying or bypassing the runtime, and repurposing
the harness as a raw model proxy for an external agent loop or inference backend.
They also prohibit sharing, pooling, or reselling individual entitlements
across users.

The provider uses the official binary and supported configuration. Felan keeps
its own agent loop and restricts `agy` to Felan's tools. Decide whether that
use fits Google's terms before you select an Antigravity model. If you decide
against it, set `enabled` to `false`. Until then Felan runs only
`agy --version` and `agy models` when a session starts, unless Antigravity is
your only provider. In that case Felan starts sessions on an Antigravity
model. Google may suspend Antigravity access for violations. Each user must sign in to `agy` with their
own account. Do not share one login across a team or hosted deployment.

## Troubleshooting

- If Antigravity is your only provider and Felan reports `No model is
  available. Log in with /login or configure a provider API key.`, Felan found
  no usable `agy`. Follow the next item.
- If `/model` has no Antigravity models, check that `enabled` is not `false`.
  Then look for the `Antigravity provider not registered` entry in
  `$FELAN_AGENT_DIR/storage/agent/logs/felan.jsonl`. It names the failed check.
  Felan does not register the provider if it cannot find `agy`, verify version
  1.5.0 or newer, or get a model list from `agy models`. The daemon looks for
  `agy` on its own `PATH`, which can differ from your shell's.
- If Antigravity is your only provider and a prompt fails with `Model
  unknown/unknown is not available. Log in with /login or choose another
  model.`, the session started without a model because `agy models` failed.
  That happens when the machine is offline or `agy` is signed out. Fix it, wait
  one minute, then start a new session.
- If Felan says Antigravity is not signed in, run `agy` on the Felan host and
  sign in there.
- If a turn fails because Antigravity completed a tool Felan does not own,
  stop using the provider. Run the live check described in the
  [package README](../../packages/ext-antigravity/README.md#development).

See the [package README](../../packages/ext-antigravity/README.md) for the full
settings, tool policy, and file locations.
