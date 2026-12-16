# Felan MCP extension

`McpExtension` loads the agent and project configuration through `AgentRuntime`. It requires Core Secrets and accepts the optional `felan.mcp.oauth-callback@1` service. The command `/mcp` is available even when no OAuth HTTP servers are configured. The `mcp` tool and its capability appear only when at least one server is configured. Remote tools are discovered lazily, cached per session and called only through this gateway.

## Transport research

The TypeScript package uses `@modelcontextprotocol/client` 2.3.1 with Streamable HTTP, legacy SSE and `auto` fallback. Its OAuth client reads and updates Felan's versioned Secrets records, and explicit sign-in requires a host-only transient form and a host-owned callback reservation. The Rust client must preserve those boundaries. A transport's own ambient credential store or callback listener cannot replace them.

The official [`rmcp`](https://crates.io/crates/rmcp) package had 58,002,550 downloads when checked. Its [current client](https://github.com/modelcontextprotocol/rust-sdk/tree/main/crates/rmcp/src/transport) includes a Streamable HTTP adapter and an OAuth `CredentialStore` trait. It no longer provides the legacy SSE client in the current manifest. Felan still needs that transport for `auto` and explicit SSE. The OAuth `CredentialStore` format is different, so a client using that trait also needs a versioned Secrets adapter.

The port uses one `reqwest` client per extension session for both MCP transports and OAuth. It accepts HTTPS or explicit loopback HTTP, disables redirects and proxy discovery, and bounds buffered responses and SSE frames at 8 MiB. The extension stores credentials through versioned Core Secrets in `mcp.oauth`, not in `auth.json`. It does not depend on `rmcp`. Splitting the connection lifecycle across `rmcp` and a separate legacy SSE implementation would require two authorization and diagnostic adapters.

## Streamable HTTP

The client opens a separate GET when the server answers `notifications/initialized` with HTTP 202. HTTP 405 declines the GET without affecting tool calls. The GET carries the negotiated protocol version and session ID when the server supplied one. The connection token cancels the GET, its retry timer and server-request replies when the session closes or `/mcp` disconnects the server.

An interrupted POST response stream needs an event ID to resume. The client sends `Last-Event-ID` on a GET and keeps the original request pending. It does not resend the POST. A background GET can reconnect without an event ID. A failed reopen retries once, after 1,000 ms and then 1,500 ms unless a valid `retry:` field supplied a different interval. An opened stream resets the attempt count. An expired session reported by a tool POST disconnects that server. A later operation starts a new session.

The GET can deliver a pending tool result or a server request. The client answers ping and rejects unsupported requests with JSON-RPC `-32601`. As in Felan's TypeScript extension, tool list, resource, prompt, logging and progress notifications do not change the gateway's cached tools or produce UI output.

## Host requirements for OAuth authorization

- `ExtensionUi::can_request` must report whether an eligible local console can display a host-audience form. The probe has title `Authorize MCP server`, fallback `Authorize on this machine`, no fields and one element action with ID `cancel`, label `Cancel` and outcome `cancel`.
- `ExtensionUi::request` must route the waiting form only to that local console. The options are `audience: host`, `deferrable: false`, `transient: true` and a cancellation signal. Never fall back to the session audience or fan out to attachments. Do not write the form or its answer to the control store, transcript, audit log or replay stream. Its Markdown or plain-text description contains the full authorization URL and its OAuth state. Cancel with `Unsupported` when no console is eligible.
- The waiting form has title `Authorize <server>`, explanatory text and fallback `Complete MCP authorization on the host machine.` It has no input fields. Its only action has ID `cancel`, label `Cancel authorization`, target `element` and outcome `cancel`; there is no submit action. The user completes consent in their browser. The UI must withdraw the form when the supplied signal aborts, including when the callback completes. A user dismissal cancels the authorization attempt. Render the link destination as supplied. A URL containing brackets appears as plain text in the description instead of Markdown.
- Bind the session-scoped `felan.mcp.oauth-callback@1` under `MCP_OAUTH_CALLBACK_SERVICE`. Implement `McpOAuthCallbackService::reserve(redirect_uri, state, signal, timeout_ms)` and return an `OAuthCallbackReservation` with the same `redirect_uri`. The default redirect is `http://127.0.0.1:3118/callback`; configuration may supply a different HTTP loopback host, explicit port and path. When `timeout_ms` is `None`, the TypeScript host uses five minutes. Accept a GET only for the reserved path and state, settle it once, and return `OAuthCallbackResult { code, issuer }` from `wait()`, with optional `issuer` taken from the callback's `iss` parameter. Abort outstanding waits on cancellation or timeout. Make `release()` idempotent and close the listener when no reservations remain. Do not persist the state or code. The optional `open_authorization_url(url, signal)` runs on the host only; if unavailable or it errors, the extension displays manual instructions. The extension, not the callback provider, performs discovery, PKCE token exchange and Secrets writes.

## Not ported

- Explicit sign-in requires a host authorization console. The local Rust daemon routes the transient form and binds the callback service. Discovery, saved credentials and refresh do not require the form or callback service.
- The Rust crate does not export the TypeScript package's alternate JS OAuth session factory, injected `fetch` option or SDK connection factory. It uses the extension contracts for runtime files, environment, Secrets, UI and the callback. There is no late async OAuth session factory result to clean up.
- The gateway does not expose SDK callbacks or host handlers for sampling, elicitation, resource updates or logging.

## Differences

- Native connection cleanup drops the HTTP stream and cancels in-flight work. It has no SDK `close()` error or JavaScript `AggregateError` cause chain. An injected caller abort reason is replaced by `MCP operation aborted`.
- The HTTP client bounds incoming frames before JSON parsing and does not follow redirects or use ambient proxy settings. Transport errors and unsupported protocol replies can have different underlying diagnostics from the JavaScript SDK. The authorization flow uses the authorization-code grant with S256 and sends a configured client secret as a form field, not via SDK-specific authentication methods.
- The Rust client keeps at most 32 server-request replies in flight per connection. It drops further server requests rather than block the stream that may be carrying a tool result. The SDK has no such limit.
- The Rust client stops reading a POST or its resumed GET once it has the request's result or error. The SDK can still receive messages until that stream closes. Rust times out an unanswered request locally, without posting the SDK's `notifications/cancelled`.
- Rust cannot carry an unpaired UTF-16 surrogate. The gateway counts UTF-16 units and stops before a code point that would cross the limit.

## Verification

Run `FELAN_COMPARE_SLOT=9 node crates/felan-ext-mcp/tests/generate.mjs` at the repository root to check the fixtures. Add `--write` to regenerate the cases from the built TypeScript package. Fixtures use disposable directories and a local HTTP server. They do not start a Felan daemon or contact a remote server.

Run `FELAN_COMPARE_SLOT=9 node crates/felan-ext-mcp/tests/record-streamable.mjs` at the repository root with Node 22 to check the Streamable HTTP recording. To record again, move `tests/fixtures/streamable.json` out of the way, run the script with `--write`, then run it without `--write` to check the new bytes. The script runs the built TypeScript manager and permits fetch only to its loopback server. It controls the SDK's retry timer and records GET and POST in separate lists because the initial GET and tool discovery can run concurrently. Rust checks the recorded requests, manager results and retry delays with a clock that does not sleep.

Run `FELAN_COMPARE_SLOT=9 node crates/felan-ext-mcp/tests/record-redirects.mjs` with Node 22.23.4 to check the redirect recording. To record again, move `tests/fixtures/redirects.json` out of the way, run the same command with `--write`, then check without `--write`. The recorder loads the SDK installed for `original/packages/ext-mcp` and uses its default redirect policy without replacing fetch. Each of five POST cases sends a custom header, a fixture bearer token and a body to one loopback origin, which returns HTTP 301, 302, 303, 307 or 308 to a second loopback origin. The recording includes both origins' received requests and whether the SDK rejected the response. `transport::redirects::cross_origin_redirects_do_not_forward_headers_or_bodies` replays those cases through Rust's transport and its production OAuth HTTP client. It compares the status and request bytes, not SDK-specific error text. Both listeners stop before each case finishes.

Use the isolated Cargo environment in `crates/AGENTS.md`. Run `cargo-fmt fmt -p felan-ext-mcp`, `cargo-clippy clippy --locked -p felan-ext-mcp --all-targets -- -D warnings` and `/opt/homebrew/bin/cargo nextest run --locked -p felan-ext-mcp --features migration --no-fail-fast` from the repository root. Rust replays the checked-in fixtures even if Node or the built TypeScript packages are unavailable. The live comparison prints the reason when it skips. The fixture compares tool definitions, capabilities, replies, command completions and UI output using `felan-json`.

## TypeScript test map

All locations refer to `packages/ext-mcp/test/`. The map has one row per declaration, including the 53 standalone `it` cases and seven `it.each` templates. A parameterized row covers every input unless noted.

### `boundary.test.ts`

| TypeScript case | Rust test or recorded case |
| --- | --- |
| JSON-escapes attempted boundary breakouts in remote metadata | `escapes_metadata_boundary_breakouts` |
| preserves MCP errors and safe images without putting image data in JSON | `preserves_remote_error_and_separates_safe_images` |
| bounds deeply nested and oversized remote values before serializing them | `bounds_oversized_and_deep_json` |
| redacts credentials and preserves structured transport diagnostics | `redacts_credentials_and_keeps_cause`, `preserves_structured_error_precedence_and_validates_codes_and_status` |

### `config.test.ts`

| TypeScript case | Rust test or recorded case |
| --- | --- |
| clones and resolves explicit OAuth HTTP servers | `validates_local_oauth_and_security` |
| rejects unsupported config %# | `validates_local_oauth_and_security` covers missing and bearer auth, stdio, non-HTTP schemes and embedded credentials. The public TypeScript config validator's rejection of the `oauth` field is not ported. Rust only has the file loader, which accepts `oauth` in that file. |
| allows HTTP only for explicit loopback development endpoints | `validates_local_oauth_and_security` |
| rejects server names that could inject trusted capability text | `rejects_invalid_names_and_oauth_options` |

### `extension.test.ts`

| TypeScript case | Rust test or recorded case |
| --- | --- |
| registers one fixed gateway and owns an injected OAuth session lifecycle | `recorded_extension_matrix`: `gateway` |
| recovers a complete gateway request nested as %s | `recorded_extension_matrix`: `gateway`, object and JSON string |
| returns fixed corrective guidance for invalid args-only gateway requests | `recorded_extension_matrix`: `gateway`, invalid nested variants |
| keeps normal call args unchanged when a top-level action is present | `recorded_extension_matrix`: `gateway`, proxy call and wire arguments |
| advertises configured servers and lazy reconnect behavior without exposing server URLs | `recorded_extension_matrix`: `gateway`, registration |
| does not advertise an MCP capability when no servers are configured | `recorded_extension_matrix`: `empty` |
| shows configured server status through /mcp | `recorded_extension_matrix`: `gateway`, status commands |
| lets the model explicitly reconnect a configured server | `recorded_extension_matrix`: `gateway`, reconnect |
| returns authentication guidance when reconnecting needs OAuth | `recorded_extension_matrix`: `unauthorized` |
| keeps reconnect failures sanitized, action-specific, and host-neutral | `recorded_extension_matrix`: `http-error` |
| does not connect when closing the previous server connection fails | Not ported. The Rust client drops and cancels the old connection. There is no injectable SDK close error. |
| preserves a connection when reconnect is already aborted | `already_aborted_reconnect_does_not_close` |
| selects a server when /mcp auth is invoked without a server | `recorded_extension_matrix`: `gateway`, auth selection |
| shows structured diagnostics without copying unstructured provider text into /mcp auth notifications | `authorization_diagnostics_omit_callback_error_text` |
| does not copy provider or remote error text into model-visible results | `authorization_diagnostics_omit_callback_error_text`, `recorded_extension_matrix`: `http-error` |

### `default-entry.test.ts`

| TypeScript case | Rust test or recorded case |
| --- | --- |
| requires only Secrets and makes the loopback service optional | `recorded_extension_matrix`, requirements |
| rejects missing Secrets before reading configuration or registering behavior | `missing_secrets_prevents_loading` |
| loads global and project servers through Runtime without a loopback service | `recorded_extension_matrix`: `gateway` |
| shows the authorization URL only in a host-audience, nondeferrable form | `recorded_authorization_forms`: `manual` |
| opens the authorization URL on the host before showing the waiting form | `recorded_authorization_forms`: `opened` |
| falls back to manual opening when the host cannot open a browser | `recorded_authorization_forms`: `open-error` |
| keeps bracketed URLs as plain text because UI markdown links cannot carry them | `recorded_authorization_forms`: `brackets` |
| does not silently accept an unavailable local console | `recorded_authorization_forms`: `unsupported` |

### `local-config.test.ts`

| TypeScript case | Rust test or recorded case |
| --- | --- |
| loads confidential-client settings: %j | `keeps_literal_and_environment_client_secrets_in_oauth_config` |
| does not retain credential text from an agent config %s failure | `recorded_extension_matrix`: `unreadable-agent`, `malformed-agent` |
| reads the Felan agent mcp.json and separates OAuth host config | `validates_local_oauth_and_security`, `recorded_extension_matrix`: `gateway` |
| loads standard OAuth HTTP servers from the exact project cwd and skips unsupported entries | `project_skips_stdio_and_warns_without_leaking_headers`, `recorded_extension_matrix`: `gateway` |
| lets project servers and settings override agent config without inheriting OAuth settings | `project_override_does_not_inherit_agent_oauth_and_uses_project_timeout` |
| keeps valid agent config when the project file is malformed | `recorded_extension_matrix`: `malformed-project` |
| keeps valid agent config when the optional project file cannot be read | `recorded_extension_matrix`: `unreadable-project` |
| uses an empty snapshot when both MCP files are absent | `recorded_extension_matrix`: `empty` |
| rejects unsupported Felan-owned MCP config %# | `validates_local_oauth_and_security`, `rejects_invalid_names_and_oauth_options` |

### `manager.test.ts`

| TypeScript case | Rust test or recorded case |
| --- | --- |
| single-flights connections, paginates tools, calls listed tools, and closes | `manager_shares_connection_paginates_and_reconnects`. The Rust client has no injected fetch option. |
| maps SDK authorization failures to a credential-free needs-auth state | `recorded_extension_matrix`: `unauthorized` |
| records non-authentication connection failures without exposing their message in status | `recorded_extension_matrix`: `http-error` |
| rejects an already-aborted request before starting a connection | `manager_shares_connection_paginates_and_reconnects` |
| opens a fresh connection after an explicit server close | `manager_shares_connection_paginates_and_reconnects` |
| fences and closes a connection that completes after shutdown begins | `manager_shutdown_fences_unfinished_handshake` drops the unfinished HTTP request rather than waiting on a JavaScript factory. |

### `oauth-store.test.ts`

| TypeScript case | Rust test or recorded case |
| --- | --- |
| stores secrets in the injected secure store and binds them to name, URL, and namespace | `credentials_reuse_typescript_record_and_rotate_once_under_concurrency`, `authorization_uses_one_host_form_and_exchanges_pkce_code` |
| serializes concurrent refresh-token updates for one credential | `credentials_reuse_typescript_record_and_rotate_once_under_concurrency` covers concurrent callers sharing one refresh. |
| uses versioned shared Secrets and a namespaced credential address | `credentials_reuse_typescript_record_and_rotate_once_under_concurrency`, `credentials.json` |
| rejects a conflicting external credential write without replaying the update callback | `credential_refresh_does_not_overwrite_on_conflict_or_cancel` uses a conflicting write during the refresh exchange. |
| does not publish a cancelled credential update | `credential_refresh_does_not_overwrite_on_conflict_or_cancel` |
| keeps malformed credentials out of the entire parse error | `malformed_credentials_do_not_enter_diagnostics` |

### `service.test.ts`

| TypeScript case | Rust test or recorded case |
| --- | --- |
| uses only the explicit server snapshot and OAuth session | `recorded_extension_matrix`: `gateway`, `session_replacement_fences_previous_state`. The Rust entry does not expose a JavaScript OAuth factory. |
| propagates %s cancellation to configured OAuth work | `authorization_cancels_for_caller_shutdown_and_logout` |
| aborts pending startup before waiting and disposes a late session exactly once | Not ported. Rust constructs its OAuth session synchronously and cannot receive a late provider from a factory. |
| settles shutdown when pending initialization rejects %s | Not ported. Rust has no asynchronous OAuth session factory. |
| drains superseded startup when shutdown cancels its queued replacement | `session_replacement_fences_previous_state` covers replacement of an existing Rust session. There is no late factory result. |
| disposes superseded startup before activating its replacement | `session_replacement_fences_previous_state` |

### `package.test.ts`

| TypeScript case | Rust test or recorded case |
| --- | --- |
| publishes a host-injected portable package with pinned dependencies | `package_metadata_and_attribution`; npm exports and publish pins do not apply to a private Cargo crate. |
| preserves reviewed MCP source attribution | `package_metadata_and_attribution` |
