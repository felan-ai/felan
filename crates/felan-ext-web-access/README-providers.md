# Search provider tests

`original_provider_matrix` replays the 23 cases in `tests/providers/matrix.json`. The generator calls TypeScript `searchProviders` with a fake model registry. Its module loader redirects all provider transport to a loopback HTTP server. The Rust replay compares the returned data, errors, request URLs, methods, headers, and request body bytes. From this crate, run `node tests/providers/generate.mjs` to check the recording or add `--write` to regenerate it. The Rust test uses the saved data even when the TypeScript build is absent.

| Test in `providers.test.ts` | Cases in `original_provider_matrix` |
| --- | --- |
| prefers configured SearXNG in auto mode and falls back to public Exa MCP after failure | `auto-fallback` |
| routes direct OpenAI Codex auth only from an official endpoint | `openai-codex`, `untrusted-model` |
| routes direct Exa and Brave credentials to their pinned endpoints | `exa-api`, `brave-direct` |
| keeps named providers strict and reports unavailable explicit-array providers as partial errors | `unavailable-strict`, `unavailable-array` |
| searches every available provider in all mode and preserves provider attribution | `all` |
| rejects invalid SearXNG endpoint and header configuration at runtime | `invalid-endpoint`, `invalid-header` |
| validates and canonically deduplicates result URLs before returning them | `searxng-results` |
| redacts configured headers and query text from bounded provider errors | `redact` |
| bounds provider response bodies before parsing | `body-limit` |

Rust also redacts resolved credential values from provider errors, including the output of a credential command.
