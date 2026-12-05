# felan-ext-web-access

Load `WebAccessExtension` with `felan_extension::Runner::load`. It registers two tools. `web_search` searches SearXNG, OpenAI, Exa, or Brave and returns bounded, provider-attributed results. `fetch_content` matches literal query text in bounded content from public pages. It checks for a usable origin-root `llms.txt` before extracting HTML unless the call sets `ignoreLlmsTxt`. Both tools wrap their results as untrusted web content.

The host supplies the usual `Binding`. No extension service or UI is required. Trusted credential commands use the binding's `AgentRuntime::shell` with a restricted environment, a 5-second timeout, and a 16,384-byte combined output cap. The current context's model registry can supply OpenAI or Codex credentials. PDF content requires a listener on the same runner for `felan:markitdown:pdf-convert:v1`. The extension sends it validated PDF bytes and waits for its reply. Without a listener the page gets a bounded conversion error. The extension does not register hooks, commands, completions, capabilities, services, status text, or prompt instructions.

Config ID `webAccess` has eleven fields. `provider` defaults to `auto`; the legacy `searchProvider` alias defaults to `null`. Credential sources, `openaiSearchModel`, and `searxngBaseUrl` default to empty strings. `searxngHeaders`, `pdf`, `fetchContent`, and `ssrf` default to empty objects. The [TypeScript recording](src/definitions.json) lists the exact config fields and tool definitions.

## Reference tests

`node tests/generate.mjs` runs the built TypeScript extension against a recording host and checks the two declarations, config definition, configuration cases, and credential cases. Use `--write` only to regenerate from the original. Rust checks the recorded values with `felan_json`. HTTP tests use loopback fixtures, never a search provider or public page.

## TypeScript test map

The maps cover all 98 plain `it` declarations in `packages/ext-web-access/test/*.test.ts`, the seven parameter cases in `extract.test.ts` and eight in `ssrf.test.ts`, and the two checks in `dist-smoke.ts`. See [tool execution](README-tools.md#original-test-map), [providers](README-providers.md), [extraction and matching](README-extract.md#replay), and [network policy](README-network.md#test-map) for those files. The remaining files are listed here.

| TypeScript file | Test name | Rust test |
| --- | --- | --- |
| `boundary.test.ts` | wraps one JSON envelope and prevents delimiter breakout | `config_and_boundaries` |
| `config.test.ts` | publishes the complete current configuration surface and sensitive flags | `registration` |
| `config.test.ts` | uses bounded defaults and forwards configured PDF limits | `config_and_boundaries` |
| `config.test.ts` | rejects invalid or excessive PDF limits at runtime | `config_and_boundaries` |
| `config.test.ts` | validates PDF settings at the declarative configuration boundary | `config_and_boundaries` |
| `config.test.ts` | rejects invalid providers, endpoints, and headers declaratively | `config_and_boundaries` |
| `config.test.ts` | rejects invalid domain and allow-range configuration declaratively and at runtime | `config_and_boundaries` and the [network tests](README-network.md) |
| `credentials.test.ts` | declares every search credential setting sensitive and validates SearXNG endpoints | `registration`, `config_and_boundaries` |
| `credentials.test.ts` | preserves environment precedence and explicit or escaped sources | `credential_sources` |
| `credentials.test.ts` | runs trusted command sources through AgentRuntime with a restricted child environment | `credential_sources` |
| `credentials.test.ts` | bounds combined credential-command output during capture | `credential_sources` |
| `package.test.ts` | publishes only the current pinned runtime dependencies | `package_notice` checks the license and upstream attribution. The npm manifest and publish checks are not ported. |
| `dist-smoke.ts` | matches the two source tools and excludes image and PDF worker modules | `registration`, `original_registrations_and_cases`, `llms-override`, `search-invalid`, `invalid-url`. The JavaScript build inspection is not ported. |
| `dist-smoke.ts` | packs only the public package surface and executes both packed tools offline | `llms-override`, `search-invalid`, `invalid-url` exercise the public entry point offline. The npm tarball check is not ported. |

## Not ported

- The npm tarball, ESM export, package-specific Undici installation, JavaScript dependency pin, and built JavaScript worker checks do not apply to a Rust library. Rust retains the package license and upstream attribution in `NOTICE`.
- The typed PDF event makes JavaScript Promise identity, nested JS errors, and malformed conversion-result objects inapplicable. Rust tests check that a synchronous claim owns the deferred result and that the tool waits for it.
- The passage tests compare merged output and occurrence counts rather than checking raw TypeScript offsets as a public result. Unix runs the full tool and provider replays. Windows was not verified.

## Differences

When TypeScript string slicing splits a surrogate pair, Rust returns valid Unicode. See I-006. The [extraction](README-extract.md#incompatibilities), [network](README-network.md#differences), and [provider](README-providers.md) notes list the other differences. No comparison exception applies to the recorded tool calls or HTML pages.
