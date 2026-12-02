# Web tool parity

`tests/cases.mjs` adapts each tool test in `packages/ext-web-access/test/extension.test.ts` to a loopback HTTP fixture. `tests/tools.mjs` runs the tools registered by the built TypeScript extension and records complete results and thrown messages in `tests/tool_cases/recorded.json`. It also checks the HTTP method and request target, including repeated `llms.txt` probes and validation failures that must make no requests.

From the repository root:

```sh
node rust/crates/felan-ext-web-access/tests/tools.mjs --check
node rust/crates/felan-ext-web-access/tests/tools.mjs --write
(cd rust && /opt/homebrew/bin/cargo test -p felan-ext-web-access --test tool_cases -- --nocapture)
```

Use `--write` only to record the built TypeScript reference. On Unix, the Rust test checks that reference, then runs the public extension through `Runner::load` against the same addresses. It compares the complete tool results and errors. The test skips live replay if Node or the built TypeScript extension is missing.

Each case gets an ephemeral `127.0.0.1` listener. The inputs replace fixture URL markers with that address. The recording replaces only the fixture origin in response text with `http://127.0.0.1:00000`. The five-digit replacement keeps the length unchanged. Both implementations check `details.outputBytes` against the UTF-8 length before replacement. Search result URLs are data and are never fetched.

Both tool processes run in a fresh temporary directory with isolated `HOME` and `FELAN_AGENT_DIR`. They do not inherit provider or proxy environment variables, and every search explicitly selects the loopback SearXNG fixture. The TypeScript worker rejects DNS and connections to nonfixture addresses. The fixtures never redirect. No daemon or real PDF converter runs. Fake PDF listeners claim the test bytes synchronously and hold the responses until the tools are pending. The ordered case releases the second conversion before the first.

## Original test map

The TypeScript file is `extension.test.ts`. The full test names include the `web access extension` suite prefix. `matches_original_web_access_tools` starts the Rust replay of all 26 tool cases and their 30 calls.

| Original test | Rust parity case |
| --- | --- |
| web access extension > registers only bounded discovery and content tools without capabilities or hooks | Separate registration check in `src/tests.rs`, with definitions recorded by `tests/generate.mjs`. |
| web access extension > returns compact provider-attributed search results without storage identifiers | `search-results` |
| web access extension > keeps escaped search metadata inside the shared hard output bound | `search-bound` |
| web access extension > rejects invalid search query and result bounds before provider I/O | `search-invalid` |
| web access extension > batches several URLs in one call under one shared snippet budget | `shared-budget` |
| web access extension > uses llms.txt matching and provenance by default while allowing the HTML override | `llms-override` |
| web access extension > probes one llms.txt per origin concurrently and emits one replacement page | `llms-one-probe` |
| web access extension > does not duplicate output for explicit and replacement llms.txt pages | `llms-explicit` |
| web access extension > retains distinct requested HTML fallbacks after one failed same-origin probe | `llms-fallback` |
| web access extension > keeps llms.txt matches inside the shared snippet and hard envelope bounds | `llms-bound` |
| web access extension > deduplicates canonical URL spellings before fetching | `canonical-url` |
| web access extension > returns successful matches alongside bounded partial-fetch errors | `partial-error` |
| web access extension > keeps adversarial escaped query and URL metadata inside the hard envelope | `error-envelope` |
| web access extension > never returns unfiltered page content | `filtered-only` |
| web access extension > keeps fetch_content pending, then returns filtered PDF text in the same result | `pdf-pending` |
| web access extension > returns a bounded per-page error when no listener synchronously accepts the PDF | `pdf-unclaimed` |
| web access extension > returns bounded sanitized conversion errors as per-page failures | `pdf-error` |
| web access extension > keeps multi-URL output in input order under one shared post-conversion budget | `pdf-order` |
| web access extension > keeps escaped Unicode-heavy matches inside the hard output byte bound | `unicode-bound` |
| web access extension > coalesces nearby matches and keeps aggregate occurrence accounting in details | `nearby-matches` |
| web access extension > skips an oversized early passage so later pages and queries can use the shared budget | `skip-oversized` |
| web access extension > returns evidence when transitive overlap would otherwise create one oversized passage | `transitive-overlap` |
| web access extension > marks a no-match payload as complete rather than omitted | `no-match` |
| web access extension > round-robins accepted passages across pages and query indexes under a finite budget | `round-robin` |
| web access extension > returns separator-aware identifier matches inside an escaped local warning envelope | `separator-identifier` |
| web access extension > keeps five-page, ten-query JSON and XML escaping inside the hard envelope | `five-page-envelope` |
| web access extension > rejects malformed, non-HTTP, and credential-bearing URLs before fetching | `invalid-url` |
