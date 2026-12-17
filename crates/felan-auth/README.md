# Felan auth

`AuthStorage::new(path)` takes an explicit `auth.json` path. It does not look up a home directory. `read` returns the raw credential. `list` returns only provider IDs and credential types. `modify` holds the same directory lock as Pi while it awaits the callback, then writes the merged object with Pi's indentation and no trailing newline. Returning `None` leaves the file alone. Use `delete` for logout. `legacy_radius_configs` reads only the old `gatewayConfig` objects from OAuth entries. It does not create or rewrite `auth.json`.

## OAuth providers

The provider IDs below cover the Pi 1.10.0 login modules Felan supports. Pi also has an opt-in Google AI Ultra flow that native Felan does not register. The regular Google provider still uses `GEMINI_API_KEY`.

| Provider ID | Login | Refresh |
| --- | --- | --- |
| `anthropic` | Browser callback or paste, copy code | Claude OAuth token |
| `openai-codex` | Browser callback or paste, device code | Codex OAuth token and account claim |
| `openai` | Sign in with ChatGPT, browser callback or paste | Token bound to the issued client ID |
| `github-copilot` | GitHub or enterprise device code, model catalog and policy requests | Copilot token and model catalog |
| `kimi-coding` | Kimi device code | Kimi subscription token |
| `meta` | Meta device code, then mint an API key | Mint a key with the stored identity token |
| `openrouter` | PKCE with a random local callback path, or paste | Return the existing non-expiring credential without HTTP |
| `radius` | Browser callback or device code on the configured gateway | Radius OAuth token |
| `xai` | xAI device code | xAI OAuth token |

## Driving login

Start `LoginSession` inside a Tokio runtime. Call `advance(None)` for its first step and after each `Notify`. Display the event or prompt unchanged. Pass the user's answer to `advance(Some(Ok(answer)))`. A `PrepareCallback` step asks the host to reserve a loopback listener. Return the bound URI, or pass the bind error instead. For `WaitForCallback`, pass actual HTTP callbacks to `receive_callback(method, url)`. Reserve `advance` for user input, not untrusted HTTP requests. An invalid callback route or state does not consume the pending answer. The host owns the listener, browser response, and cleanup. Drop the session to cancel it. `Complete` contains a credential for `AuthStorage::modify`, not a value to send to a client.

Login options are host-owned JSON. `openai` requires the installation's stable UUID in `deviceId`. Both OpenAI flows accept `agentName`. Radius accepts `gateway` and `name`. For Kimi, pass host overrides in `env.KIMI_CODE_OAUTH_HOST` or `env.KIMI_OAUTH_HOST`. An empty options object uses Pi's defaults where the flow does not require an installation ID.

`Resolver::resolve` takes the provider's ordered API-key variable names, or `None` for an OAuth-only provider. Explicit keys take precedence over stored credentials. Stored key templates support `$VAR`, `${VAR}`, `$$` and `$!`. A stored OAuth credential never falls back to an ambient key after refresh fails. The resolver rechecks expiration under the file lock. Once a refresh starts, dropping the caller does not discard the rotated token. The refresh itself has a 15-second deadline. `refresh` alone returns the new credential without storing it. `Resolver::current_oauth` takes the credential storage key and OAuth implementation ID separately. For a Radius alias, use the alias as the storage key, `radius` as the implementation, and pass the gateway in the OAuth options.

`host` contains the keychain entry interface, namespace and version checks for secrets, and subscription usage lookup and caching. Share one `SecretBackend` per storage backend and one `UsageCache` per host. `HttpRuntime` can send both OAuth and usage requests.

## Anthropic workload identity

`federation::FederationConfig::from_env` takes a provider base URL and a caller-supplied environment lookup. It requires `ANTHROPIC_FEDERATION_RULE_ID`, `ANTHROPIC_ORGANIZATION_ID` and `ANTHROPIC_IDENTITY_TOKEN_FILE`. It also accepts `ANTHROPIC_SERVICE_ACCOUNT_ID` and `ANTHROPIC_WORKSPACE_ID`. It does not read ambient environment variables, Anthropic profiles or `auth.json`.

`FederationCache::session` retains the last configuration. `FederationSession::token` coalesces overlapping exchanges and rereads the projected token file when it exchanges. It starts a background refresh with 31 to 120 seconds left and waits for a refresh with 30 seconds or less left. A failed background refresh leaves the existing token usable. `invalidate` evicts a rejected token if it is still current. No access token is written to disk.

The default exchange uses `HttpRuntime`. It refuses non-loopback HTTP and redirects. A host that supplies its own `OAuthRuntime` must not forward the assertion to a different origin. The [Anthropic adapter tests](../felan-models-anthropic/README.md#reference-tests) replay the recorded token exchange, cache and Messages requests.

## Verification

Run `crates/felan-auth/tests/regenerate.sh` with Node 22.23.4 and the built Pi 1.10.0 dependencies. It runs the original login and refresh implementations with fixture credentials. It sends HTTP through loopback, preserves the provider URL and headers, and saves each response and Pi's `auth.json` bytes. Pass `--stdout` to compare a fresh recording without replacing `tests/matrix.json`. The recording fixes the clock and the bytes used for PKCE and state. It assigns port 43862 to the original's ephemeral callback listener after the capture server has started. The Rust test uses the recorded callback port rather than rewriting the URL.

`cargo test -p felan-auth` replays 50 OAuth cases, including 27 failures, 78 provider requests and 11 API-key cases. Replay checks every request method, URL, header and body, Pi prompts and notifications, errors, derived request auth and stored bytes. Add `--features migration` to run the lock test with a Node writer and isolated home and agent directories. Both writers take turns holding the lock while the other waits and compare the final bytes with a Pi-only file. Fixture replay does not require Node. `tests/legacy_radius.rs` checks the same `auth.json` bytes before and after the legacy catalog read. The catalog crate records those cases with `tests/legacy-radius.mjs`.

## Limits and differences

- This crate does not register daemon setup operations, create browser windows, implement platform keychain entries, or manage the lifecycle of the host's secrets provider. It does not load JavaScript plugins. The caller supplies the installation ID, allowed secret namespaces, credential entry factory and provider-specific ambient configuration. Shell-backed `!command` keys require an `AuthContext::command` implementation. The default does not start a shell.
- The file store reads under the lock and returns errors instead of using Pi's last cached snapshot. It rejects non-object stores and invalid credential types when listing. It has no separate read-only cache or in-memory backend. The interprocess lock test has not run on Windows.
- Browser listeners use loopback addresses. The HTTP client rejects redirects and non-loopback HTTP endpoints and caps decoded responses at 8 MiB. OpenAI companion usage responses have a 256 KiB cap. Malformed tokens may be rejected before Pi rejects them. HTTP errors can have different wording, and the port does not reproduce V8's nonstandard date parsing for `Retry-After`.
- The host owns request cancellation. Dropping a subscription lookup cancels its Rust future. Rust does not expose a JavaScript `AbortError` or combine a provider lifetime signal with each secret request.
