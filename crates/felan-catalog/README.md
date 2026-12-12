# Felan model catalog

`builtin_catalog()` loads the checked-in Pi catalog once. `models()` returns chat models in Pi registration order. `find(provider, id)` looks up an exact chat model for a `felan_models` adapter. Use `provider_models(provider)` for the full JSON definitions, including image models, classifiers and Radius metadata that the adapter's `Model` type does not carry.

`default_models()` preserves Pi's provider priority for initial selection. `supported_thinking_levels` and `clamp_thinking_level` honor each model's `thinkingLevelMap`. `find_env_keys` reports configured variable names in priority order. `env_api_key` takes the effective provider environment and the result of the caller's Google ADC file check. The catalog does not inspect the process environment or the user's home to discover credentials.

## Resolving models

Pass an explicit `models.json` path to `registry::ModelRegistry::load`. `get_all()` includes the built-ins and custom chat models. `find_of_type` returns the full model definition. If the file fails schema validation, the registry keeps the built-ins. If just one provider fails to compose, the others remain available. Check `diagnostics()` after loading. `get_api_key_and_headers` resolves request headers separately from public model metadata.

Use `resolver::resolve_cli` for CLI input. Pass `registry.get_all()` so an unauthenticated provider can still match, then supply a predicate for configured providers. An inline key does not break ties. Fuzzy matching prefers lower ranks before aliases and model IDs. An absent rank counts as zero, and rank does not change exact matches. `resolve_scope` expects only the available models. It returns matching models in scope order and diagnostics for ambiguous or unmatched patterns. `resolver::initial_model` uses Pi defaults. `host::select_initial_model` uses Felan's defaults, which differ for some providers. `host::ModelsView` projects model information without publishing credentials.

`host::FileModelsStore` reads and writes an explicit `models-store.json` path. Pass its decoded `ModelsCache` to `ModelRegistry::load_with_store` to apply offline entries before user overrides. Most providers overlay newer cached model definitions. OpenRouter uses a nonempty saved personal catalog instead of the baseline. If the saved list contains `openrouter-images` and no `openrouter-chat-images`, the loader changes the old API labels to `openrouter-chat-images` in memory. Refresh applies the same rule to a newer remote list before merging it with the built-ins. Neither path relabels entries from `models.json` or a list that already uses both APIs. Radius uses a saved catalog even when it is empty. If it has no saved entry, `ModelRegistry::load_with_legacy_radius` can restore chat models from the `gatewayConfig` inside a legacy OAuth credential. The daemon imports those models to `models-store.json` without replacing a current entry or modifying `auth.json`. It skips the write when the cache path is a symlink.

`tests/legacy-radius.mjs` records the import using Pi's credential store. Run `node crates/felan-catalog/tests/legacy-radius.mjs` to print the cases or add `--write` to create the file if it is missing. `cargo test -p felan-catalog --test legacy_radius` checks the model list and the imported cache.

## Refreshing a catalog

`discovery::refresh` uses the caller's HTTP client. It handles Pi's public shards for ordinary built-in providers, OpenRouter's personal catalog, and Radius gateway discovery. Pass the built-in models and stored entry before applying user overrides. The result separates the live list from any cache write because an HTTP failure can update `checkedAt` without changing the active models. A host should resolve auth, run the refresh only when enabled, and publish the result only if this refresh is still current. The daemon currently only restores the offline cache.

`tests/discovery.mjs` records provider refreshes against a loopback server. Run `node crates/felan-catalog/tests/discovery.mjs` to print the cases, or pass `--write` to create the recording if it does not exist. `cargo test -p felan-catalog --test discovery` replays the responses and compares paths, catalog headers, model lists and cache updates.

## Updating Pi

After updating the pinned Pi packages, run this command from the repository root with Node 22.23.4:

```sh
node crates/felan-catalog/scripts/generate.mjs --write
```

Without `--write`, the script prints the same JSON to stdout. It reads Pi's provider definitions, ordered model lists, configuration schema, thinking levels, environment key order and provider defaults. It does not call a model service. The Pi 1.10.0 snapshot contains 43 providers, 1,689 chat models, 88 image models and 104 classifiers. Pi and Felan default to `radius/deepseek-v4.1-flash` for Radius. Pi defaults to `opencode/kimi-k3.1-pro` for OpenCode. Felan still defaults to `opencode/kimi-k3`.

Run `cargo test -p felan-catalog --features migration` from the repository root to run the live oracles and replay tests. The generator test compares every provider and model with the installed Pi package and checks the full generated file byte for byte. The thinking-level test checks Pi's supported levels and clamping for every chat model. A run without `migration` needs only Rust.

`tests/resolver.mjs` exercises rank and reference matching, scope patterns, ambiguous providers, CLI errors and startup settings. `tests/targeted.mjs` records the Qwen request budget, Astra thinking levels and threshold pricing, and metadata for changed models. `tests/selection.mjs` passes synthetic `models.json` files through Pi's runtime and compares the resulting selections, warnings, thinking levels and request credentials. All credentials in the tests are fixtures.

`tests/scope.json` records minimatch 11.0.9 with Pi's `nocase: true` option. It includes direct patterns that Pi's scope parser would treat as ordinary model references if they contain no `*`, `?` or `[`. To record a fresh copy, run `node crates/felan-catalog/tests/scope.mjs` and capture stdout separately. `--write` creates the checked-in file only if it does not exist. The replay compares the matrix with the Rust matcher, and the migration test compares the recording with the installed minimatch.

Native providers can pass their model list to `ModelRegistry::overlay_native_models` after loading `models.json`. The method applies the provider base URL and compatibility flags, adds or replaces custom chat models, then applies model overrides. It returns `None` when there is no overlay. If composition fails, the caller keeps the original list. The method does not change how the provider resolves request credentials.

Run `node crates/felan-catalog/tests/record-federation-auth.mjs` with Node 22.23.4 to verify the seven Anthropic credential selection cases. Add `--write` to regenerate them. No exchange runs in the catalog tests. The [DiscreteStack tests](../felan-ext-discretestack/README.md#reference-checks) replay the original registry's model lists for a native provider with and without overlays.

## Not ported

- Pi's coding-agent runtime registers Google AI Ultra. Native Felan does not register it. The snapshot keeps Pi's default ID for the provider without adding its models.
- The catalog does not stream responses, run login flows or refresh OAuth tokens. The host supplies availability and resolved OAuth credentials. `account_allows_model` applies Pi's OpenAI and Copilot filters to a supplied credential. The optional llama.cpp extension owns its distinct discovery protocol and is not part of the built-in catalog.
- Public shard `Last-Modified` headers use HTTP date parsing rather than JavaScript's permissive `Date.parse`. Malformed JSON errors come from the Rust JSON parser. The host supplies the public shard request's user agent.
- Scope patterns are limited to 65,536 UTF-8 bytes before expansion. The matcher rejects all branches when brace expansion exceeds 1,024 results or spends more than 1,048,576 bytes; minimatch works in UTF-16 and can return a truncated expansion. Brace nesting, malformed brace rewrites and extended group nesting each stop at 64. Numeric brace endpoints are limited to signed 128-bit integers rather than JavaScript numbers. The matcher does not equate special Windows drive or UNC roots. Fuzzy ties use ICU's default collation rather than the process locale.
- The file store uses synchronous I/O rather than Pi's abortable, coalesced reads. It rejects non-object cache roots. It does not renew Pi's 30-second lock during a stalled operation. Do not rely on a long-running writer retaining its lock.
- Parse and schema validation errors identify `models.json` and its path, but the Rust parser and validator supply the diagnostic details. This is the existing invalid-model-configuration difference in `migration/INCOMPATIBILITIES.md`. The catalog does not execute `!command` itself. Supply a host callback to resolve command-backed values.
