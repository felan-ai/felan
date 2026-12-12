# @felan-ai/ext-browser

Portable Felan browser automation backed by the reviewed `agent-browser 0.37.1`
CLI. The package does not vendor the upstream Rust daemon or Chrome. It probes
the exact reviewed CLI on Felan's `AgentRuntime` and asks the host to make it
available on first use if it is missing.

## Configured authorization service

The package root exports a service-backed execution entry. A trusted provider
may register `BROWSER_AUTHORIZATION_SERVICE` from
`@felan-ai/ext-browser/service` (`felan.browser.authorization@1`). Without it,
the extension still registers `browser` for isolated sessions and skills, but
does not register `browser_authorize`.

The service implements `authorize(request)` and optionally `checkExecution()`.
Each authorization request includes the existing `BrowserAuthorizationRequest`
fields plus `authorizationPolicy`, resolved from `pi.config.authorizationPolicy`
with the schema default `ask`. The provider must honor this policy, the request's
cancellation signal, and the attachment/lease contract. Policy persistence,
consent presentation, and Chrome discovery remain provider-owned; no ambient
policy lookup occurs in the execution entry. Changed configuration applies to
new extension activations. `checkExecution` retains the host's inherited CLI
configuration guard.

`createBrowserExtension` and the existing host types remain available for
explicit composition.

## Configured live-view service

A trusted provider may also register `BROWSER_LIVE_VIEW_SERVICE` from
`@felan-ai/ext-browser/service` (`felan.browser.live-view@1`) to watch the
agent's own browser. Without it, the extension runs no stream commands.

The service implements `report({ sessionId, port })` and
`withdraw({ sessionId })`. After a successful `browser` run that starts the
Felan-owned browser, the extension reads `agent-browser stream status` for that
session and namespace and reports the Felan session ID with `data.port`. It
reads the port again when a command response shows a new launch or daemon
restart, or after a failed command, and reports again when the port changes. A
`close`, `quit`, or `exit` run withdraws the report before it closes the
browser, and session shutdown withdraws it alongside browser cleanup.

agent-browser binds the stream to `127.0.0.1` in the runtime that runs the
CLI. The daemon can exit after its one-hour idle timeout without a withdrawal,
so a consumer should treat a refused port as no open browser. The operating
system can later assign that port to another agent-browser session in the same
runtime, so a reachable port is not proof that it still belongs to the
reported session. Reports never cover a browser attached through
`browser_authorize`, and the model still cannot run `stream` or `dashboard`.
Each report or withdrawal has five seconds to settle. Failures and timeouts
are logged and do not fail the browser command, and a failed report is retried
after the next successful command.

## Tool

The extension registers the ordinary `browser` tool and, when its host supplies
authorization, a separate `browser_authorize` control-plane tool.

`browser_authorize` supports `authorize`, `status`, and `revoke`. The
`authorize` operation requires a concise, non-blank `reason` explaining the
authenticated task. The configured provider presents an owner-only session
approval with that reason when policy requires consent, then opens a fresh
strict pinned tab in the existing Chrome session. Capable TUI and ACP clients
can present the approval; client kind alone grants no authority. Hosts can
configure `always-allow` through browser settings; changing it back to `ask` restores the prompt for
later authorizations. The host supplies a transient validated loopback CDP
endpoint. After authorization, the attached browser accepts the native CLI
command surface, including authenticated browser state and advanced
diagnostics. Felan replaces its session, namespace, configuration, output, and
connection options before dispatch. Direct `connect`, `--cdp`, and
`--auto-connect` arguments cannot replace the leased connection.

The `browser` tool has two operations:

- `skill` runs the installed CLI's `skills get <name>` command. Start with
  `core`, use `full: true` for the complete command reference, and request a
  specialized skill such as `electron`, `slack`, `dogfood`, or
  `vercel-sandbox` when appropriate. Skill content is retrieved at runtime so
  it remains matched to the installed CLI version rather than being copied
  into Felan's prompt. Any `args` supplied with a skill request are ignored.
- `run` accepts literal CLI argument tokens, for example
  `['open', 'https://example.com']`, `['snapshot', '-i']`, or
  `['fill', '@e3', 'value']`. The operation never accepts shell syntax. Felan owns
  the session, namespace, idle-timeout, JSON, content-boundary, and output-limit
  options, plus domain/action policy and local-file-access controls. Each tool
  operation also uses a freshly written Felan-owned config,
  so ambient project/global `agent-browser` configuration and plugins are not loaded;
  permitted options must be passed explicitly or supplied by the host
  environment. Sessions are namespaced to the Felan session, CLI JSON output
  is bounded, and page/CLI output is marked as untrusted data. Any `skill` or
  `full` fields supplied with a run request are ignored.

Install, upgrade, repair, plugin, MCP/stream/dashboard server, chat,
action-confirmation, raw skill, and cross-session close commands are not
available through the model tool. `batch` remains unavailable so each browser
call is visible to the agent runtime. The host owns dependency installation and
policy confirmation.

Use a bare `['screenshot']` (optionally with flags) when the selected model
accepts image input. Felan stages that screenshot at a random path in session
storage, validates PNG/JPEG/GIF/WebP magic bytes, bounds the read to 20 MiB,
resizes it to at most 2,000 pixels per side and 4 MiB of encoded data, and
returns native image content. Text-only models or unreadable/invalid staged
images receive a bounded text fallback instead. Model-selected screenshot
paths remain text-only and are never opened automatically.

The owned browser session is closed during session shutdown. Revocation and
shutdown disconnect an attached session without closing the user's Chrome.
CDP attachment remains browser-level authority. The initial authorization
observation and lease protect the connection, but Felan does not probe the
daemon or target before and after every command. A live authorized attachment
may read sensitive browser data or execute page JavaScript, so authorize it
only when that access is intended. The requested origin is only the initial
destination, and attached navigation may cross HTTP(S) origins. Felan makes
one connection attempt per approval and retries setup only after an explicit
user action.

A managed CLI install sets a one-hour daemon idle timeout; it does not install Chrome. Run
the explicit `agent-browser install` action when a local Chrome for Testing
binary is needed.

## Runtime dependency

If the exact reviewed CLI is unavailable, the first browser operation that
needs it requests a managed installation through the optional runtime-dependencies
service and can display `Installing browser control (first use)…`. On success,
the extension checks the CLI again and continues the same call. Use
`/dependencies` to request installation manually. The trusted provider
applies host policy and obtains eligible local-console consent when required;
an extension's session form is not installation authority. The managed
installer downloads the pinned npm archive into Felan agent storage, verifies
its SHA-512 integrity and platform native binary SHA-256 digest, extracts the
bundled version-matched skills without lifecycle scripts, and verifies the CLI
version. A readiness marker is written only after verification, and managed
binary integrity is checked again before discovery executes it. Concurrent
installers use separate candidate directories, and discovery considers only
fully verified candidates.

A session using a non-host runtime must use the reviewed CLI already present
in its runtime image. A non-interactive client on the Felan host can still use
managed installation if permitted by host policy.

## Development

```sh
pnpm --filter @felan-ai/ext-browser build
pnpm --filter @felan-ai/ext-browser type-check
pnpm --filter @felan-ai/ext-browser test
```

See [NOTICE](NOTICE) for upstream attribution and the reviewed immutable
release details.

## Package boundary and security

The extension owns literal-argv validation, session namespacing, bounded output,
version-matched skill retrieval, screenshot validation, and safe text/image
fallbacks. Hosts own credentials, attachment authorization, dependency
installation, and browser policy. Page content, CLI output, and bundled skill
text are untrusted. Existing-browser attachment requires `browser_authorize`.
When policy requires consent and no eligible owner client can answer, access
fails closed.

## Related documentation

- [Browser workflow](../../docs/user-guide/web-mcp-and-browser.md)
- [Runtime and security](../../docs/concepts/runtime-and-security.md)
- [Runtime dependencies](../../docs/reference/runtime-dependencies.md)

## Attribution

The integration is reviewed against `agent-browser` 0.37.1. The package does
not vendor its daemon or Chrome. See [NOTICE](NOTICE) and [LICENSE](LICENSE) for
the immutable upstream release, digests, and TypeBox attribution.
