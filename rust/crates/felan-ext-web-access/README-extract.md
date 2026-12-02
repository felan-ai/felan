# Page extraction

`dom_smoothie` 0.20 ports Mozilla Readability's article selection, and `htmd` 0.7 ports Turndown's Markdown conversion. Both use `html5ever` 0.40. Neither performs network requests. At the crates.io check, `dom_smoothie` had 1,189,505 downloads and linked to [niklak/dom_smoothie](https://github.com/niklak/dom_smoothie). `htmd` had 13,645,395 downloads and linked to [letmutex/htmd](https://github.com/letmutex/htmd). Both published in November 2026. Extraction and matching use existing manifest dependencies for HTTP, regex, JSON and async work. PDF conversion goes through the typed MarkItDown extension event.

## Replay

`tests/extract/record.mjs` runs the built TypeScript original against local loopback servers. Pass `--record` to write the fixture. Without it, the script checks that the original still produces `tests/extract/recorded.jsonl`. It skips with a message when the built TypeScript or its dependencies are missing. Rust runs against the saved expectations and opens only loopback connections. The 50 rows record 36 extraction cases and 14 passage cases. Both implementations compare the SHA-256 digest and length for long pages rather than storing the full text. The HTTPS link embedded in one HTML fixture is text and neither runner opens it.

The expanded HTML cases match without suppressing differences. They check that article selection removes navigation, sidebars and footers; table captions and cells retain their text in order with two line breaks between blocks; lists retain numbering and nesting; code fences retain content, including a triple-backtick line; images retain alt text and relative links; definitions and recovered malformed markup retain text; and pages without an article element still produce content. Readability strips the language classes in the recorded examples, so both versions emit plain fences. The long HTML page reaches 750,000 UTF-16 code units and reports truncation. Both decode bytes as UTF-8 before parsing HTML, even when HTTP and HTML declare Windows-1252 or ISO-8859-1. Invalid UTF-8 bytes produce replacement characters in both.

### `packages/ext-web-access/test/extract.test.ts`

| Original test | Rust coverage |
| --- | --- |
| stops dequeuing URLs when the caller cancels | `cancellation_does_not_start_a_fourth_page` |
| waits for active cleanup before a concurrent cancellation settles | `waits_for_converter_cleanup_after_cancellation`, with the deferred PDF response in place of the TypeScript mock worker |
| converts readable HTML to Markdown | `readable-html`, `html-links-and-code`, and the ten expanded `html-*` cases |
| replaces HTML with a valid origin-root llms.txt and its final provenance | `replace-redirect-share`, which also checks one probe across four requests |
| falls back to fetched HTML when llms.txt redirects cross-origin | `cross-origin-probe`, including an assertion that the other listener saw no request |
| does not probe direct llms.txt, JSON, declared text, or PDF resources | `direct-and-declared` |
| does not probe again when requested HTML redirects to llms.txt | `redirect-to-direct` |
| falls back to fetched HTML for an invalid 404 llms.txt response | `invalid-probes` index 0 |
| falls back to fetched HTML for an invalid empty llms.txt response | `invalid-probes` index 1 |
| falls back to fetched HTML for an invalid HTML llms.txt response | `invalid-probes` index 2 |
| falls back to fetched HTML for an invalid binary llms.txt response | `invalid-probes` index 3 |
| falls back to fetched HTML for an invalid unsupported llms.txt response | `invalid-probes` index 5 |
| falls back to fetched HTML for an invalid oversized llms.txt response | `invalid-probes` index 6 |
| falls back to fetched HTML for an invalid streamed oversized llms.txt response | `invalid-probes` index 7 |
| falls back to fetched HTML when the llms.txt request times out | `invalid-probes`, stalled connection |
| falls back to fetched HTML when the llms.txt request fails on the network | `invalid-probes`, disconnected socket |
| falls back to fetched HTML when llms.txt redirects to a private target | `cross-origin-probe` checks that the probe does not follow a redirect to a different loopback origin, even when both origins have an allowed IP. `pins_every_hop_and_matches_original_redirects` covers private destination denial separately. |
| propagates caller cancellation during the llms.txt request | `cancellation_interrupts_the_llms_probe` |
| returns plain text unchanged | `plain-and-json` |
| rejects oversized text responses before retaining their bodies | `http-bounds`, declared and streamed oversize |
| cancels a stalled response body when the caller aborts mid-flight | `cancellation_closes_a_stalled_extraction_body` checks the cancellation error and socket closure. |
| rejects unsupported binary content | `pdf-signatures` |
| returns the exact conversion Promise accepted synchronously by the event listener | Not ported. The typed Rust event transfers the future by ownership. `pdf-pending` checks that Rust awaits that response, and `pdf-failure` checks a claim with no response. |
| emits owned PDF bytes through the versioned event contract and awaits conversion | `pdf-signatures` compares the bytes received by the typed event listener. `waits_for_converter_cleanup_after_cancellation` tests a deferred conversion. |
| accepts a valid PDF mislabeled as application/octet-stream | `pdf-signatures` |
| requires synchronous event acceptance and sanitizes conversion failures without a fallback | `pdf-failure`, which covers missing, disabled, cancelled and generic converter errors. The Rust event type excludes malformed conversion results. |
| rejects PDF signature and content-type mismatches | `pdf-signatures` |
| cancels before PDF conversion when the caller signal is already aborted | `pre_cancelled_extraction_does_not_request_pdf_conversion` |
| rejects oversized declared and streamed PDF responses before conversion | `pdf-limits`, including an assertion that the event listener received no bytes |
| uses caller cancellation rather than the expired HTTP timeout after download | `waits_for_converter_cleanup_after_cancellation` advances the clock beyond the HTTP deadline while the fake converter waits, then cancels the caller and releases converter cleanup. |
| formats JSON for matching | `plain-and-json`, including ECMAScript property order, rounded numbers and malformed JSON fallback |

### `packages/ext-web-access/test/content-find.test.ts`

| Original test | Passage recording |
| --- | --- |
| finds case-insensitive literal matches with bounded context | `alpha` after the long prefix |
| treats regular-expression characters literally and reports missing terms | `findContentMatches(value)` and `missing.*term` |
| matches bounded identifier separator variants without enabling fuzzy search | `foo_bar` against six spellings |
| preserves exact identifiers at punctuation and path boundaries without continuation matches | Separate `foo-bar` and `foo/bar` rows |
| keeps plain prose exact and rejects identifier substrings and unrelated punctuation | `web access`, `web-access policy` and `foo-bar` in the same page |
| bounds separator pattern complexity and treats adversarial input literally | The 40-token hyphenated query |
| merges touching context windows and deduplicates identical snippets with query attribution | Nearby `alpha` and `beta`; repeated `alpha` with two query indexes |
| splits transitive overlap chains before a merged snippet exceeds 4,000 UTF-8 bytes | The sequence of 20 numbered `term` matches |
| bounds pathological match enumeration per query | The 1,000 repetitions of `a` |

Rust compares the merged snippets and counts the caller sees. It does not expose the original's internal raw match offsets. Extra rows exercise Unicode case folding, identifier boundaries, whitespace and UTF-16 context.

## Incompatibilities

- HTML uses `html5ever`, `dom_smoothie` and `htmd` instead of LinkeDOM, Mozilla Readability and Turndown. Recorded HTML pages match; other markup can yield a different article, title or Markdown. Malformed markup and HTML fragments can make the parsers build different trees. The Rust port rejects deeply nested parsed HTML before invoking recursive article cleanup or Markdown conversion.
- The Rust port stops a capped page before an unpaired UTF-16 surrogate and emits U+FFFD if a snippet boundary splits a pair. It still measures both limits in UTF-16 code units.
- JSON the shared Rust parser cannot represent, such as a number outside `f64` range or a string containing an unpaired surrogate, falls back to the original text rather than JavaScript's pretty-printed JSON. The shared parser also limits nesting depth.
- The Rust cancellation token carries no custom JavaScript abort reason. The typed PDF event carries an owned future and a typed result, so malformed JavaScript results and Promise identity are not part of the Rust contract.
