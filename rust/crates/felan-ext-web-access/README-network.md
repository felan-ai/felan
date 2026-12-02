# Web access network tests

`ssrf::fetch_remote_url` takes a URL, a `RemoteRequest`, `SsrfSettings`, and a `RequestSignal`. It validates each hop, checks every DNS answer before dialing, and gives the HTTP client only the checked addresses. The client's resolver rejects all other names. The client does not use ambient proxies or follow redirects itself. `RemoteRequest::default()` is a GET that permits cross-origin redirects after validation and strips known credential headers on those redirects. Provider requests use `http::EndpointTransport`, which blocks cross-origin redirects and reads only successful response bodies.

For page extraction, call `ssrf::ssrf_settings(&config)` and `http::combined_signal(signal, timeout_ms)`. Pass the same signal to `ssrf::fetch_remote_url` and `http::read_response_bytes` or `http::read_response_text`. The deadline covers DNS, redirects, headers, and body reads. Save any needed headers, status, or final URL before moving the response into a bounded reader. `http::decode_text` strips a UTF-8 BOM and replaces invalid UTF-8.

## Test map

- `tests/network/replay.rs`, `ssrf::tests::matches_original_url_and_policy_cases`: compares canonical keys, setting validation, domain filters, blocked address ranges, explicit CIDR allowances, DNS errors, and mixed address answers with the TypeScript recording.
- `tests/network/replay.rs`, `ssrf::tests::pins_every_hop_and_matches_original_redirects`: compares the exact destination, method, body, selected headers, and lookup trace for each hop. Covers hostname and port preservation, same-origin and cross-origin credentials, every redirect status, malformed or missing locations, private DNS answers, domain policy, and the five-redirect limit.
- `tests/network/replay.rs`, `ssrf::tests::matches_original_bounded_body_readers`: compares exact and overflowing streamed bodies, decoded gzip size, UTF-8 replacement and BOM handling, and valid and invalid JSON.
- `tests/network/replay.rs`, `ssrf::tests::endpoint_transport_applies_endpoint_only_policy_and_request_limits`: exercises the provider adapter with a real loopback HTTP response. Covers request headers and payload, the response size cap, ignoring page domain filters, HTTP errors, cross-origin rejection, and cancellation before dialing.
- `tests/network/replay.rs`, `ssrf::tests::rejects_unpinned_names_and_non_public_ipv6`: checks that the pinned resolver rejects a different hostname and that additional non-public IPv6 ranges fail closed.
- `tests/network/replay.rs`, `ssrf::tests::deadline_and_cancellation_stop_pending_dns`: uses Tokio's paused clock and a pending resolver. Compares cancellation and timeout messages with the original.
- `tests/network/replay.rs`, `ssrf::tests::cancellation_interrupts_pending_headers_and_body`: cancels requests while a loopback fixture holds headers or body bytes open. Compares the error with the original.

`tests/network/cases.json` holds the inputs. `tests/network/record.mjs` runs the built TypeScript `url`, `ssrf` and `http` modules to produce `tests/network/recorded.json`. It normalizes only the randomly assigned fixture port. Both implementations direct all test HTTP traffic to loopback. DNS-only cases use fixture answers without dialing those addresses. The Rust tests replay the checked-in JSON and do not require Node.

Check the recording from the worktree root with the prebuilt TypeScript distribution present:

```sh
node rust/crates/felan-ext-web-access/tests/network/record.mjs \
  | cmp - rust/crates/felan-ext-web-access/tests/network/recorded.json
```

For an intentional refresh, pass `--write` to the recorder. It reports a skip when the built TypeScript files are absent.

| Original file | Test name | Rust test in `ssrf::tests` |
| --- | --- | --- |
| `url.test.ts` | removes host casing, default ports, and fragments only | `matches_original_url_and_policy_cases` |
| `url.test.ts` | keeps non-default ports and query strings distinct | `matches_original_url_and_policy_cases` |
| `http.test.ts` | accepts the exact byte limit and cancels a multi-chunk overflow | `matches_original_bounded_body_readers` |
| `http.test.ts` | propagates mid-stream cancellation and cancels the response body | `cancellation_interrupts_pending_headers_and_body` |
| `http.test.ts` | shares caller and deterministic timeout signals across text and JSON reads | `matches_original_bounded_body_readers`, `deadline_and_cancellation_stop_pending_dns` |
| `ssrf.test.ts` | enforces domain allow and deny policies before DNS resolution | `matches_original_url_and_policy_cases` |
| `ssrf.test.ts` | blocks localhost, every private DNS answer, and IPv4-mapped IPv6 | `matches_original_url_and_policy_cases` |
| `ssrf.test.ts` | rejects direct private, loopback, link-local, mapped, and NAT64 address http://127.0.0.1/ | `matches_original_url_and_policy_cases` |
| `ssrf.test.ts` | rejects direct private, loopback, link-local, mapped, and NAT64 address http://169.254.10.20/ | `matches_original_url_and_policy_cases` |
| `ssrf.test.ts` | rejects direct private, loopback, link-local, mapped, and NAT64 address http://10.0.0.1/ | `matches_original_url_and_policy_cases` |
| `ssrf.test.ts` | rejects direct private, loopback, link-local, mapped, and NAT64 address http://[::1]/ | `matches_original_url_and_policy_cases` |
| `ssrf.test.ts` | rejects direct private, loopback, link-local, mapped, and NAT64 address http://[fe80::1]/ | `matches_original_url_and_policy_cases` |
| `ssrf.test.ts` | rejects direct private, loopback, link-local, mapped, and NAT64 address http://[::ffff:127.0.0.1]/ | `matches_original_url_and_policy_cases` |
| `ssrf.test.ts` | rejects direct private, loopback, link-local, mapped, and NAT64 address http://[64:ff9b::7f00:1]/ | `matches_original_url_and_policy_cases` |
| `ssrf.test.ts` | rejects direct private, loopback, link-local, mapped, and NAT64 address http://[64:ff9b:1::1]/ | `matches_original_url_and_policy_cases` |
| `ssrf.test.ts` | re-resolves and rejects private DNS answers at redirect destinations | `pins_every_hop_and_matches_original_redirects` |
| `ssrf.test.ts` | strips credentials from cross-origin redirects when they are permitted | `pins_every_hop_and_matches_original_redirects` |
| `ssrf.test.ts` | bounds redirect loops and revalidates every hop | `pins_every_hop_and_matches_original_redirects` |
| `ssrf.test.ts` | propagates a caller abort while waiting for response headers | `cancellation_interrupts_pending_headers_and_body` |
| `ssrf.test.ts` | propagates cancellation while DNS resolution is still pending | `deadline_and_cancellation_stop_pending_dns` |
| `ssrf.test.ts` | reapplies domain policy at redirect destinations | `pins_every_hop_and_matches_original_redirects` |
| `ssrf.test.ts` | pins validated DNS answers to the connection | `pins_every_hop_and_matches_original_redirects` |
| `ssrf.test.ts` | uses the package-matched Undici fetch with the pinned dispatcher | `pins_every_hop_and_matches_original_redirects` checks pinned connections. Package-specific Undici behavior is not ported. Rust uses reqwest and a pinned resolver. |
| `ssrf.test.ts` | builds the default dispatcher from the validated DNS answers | `rejects_unpinned_names_and_non_public_ipv6`, `pins_every_hop_and_matches_original_redirects` |
| `ssrf.test.ts` | permits only a narrow trusted CIDR exception | `matches_original_url_and_policy_cases` |

## Differences

Rust also rejects reserved IPv6 addresses outside the public unicast range and special-purpose prefixes inside it, unless an explicit CIDR permits them. The HTTP client supplies its own default headers and computes request framing. Transport and DNS errors may carry different diagnostics. A Rust cancellation token does not carry a JavaScript abort reason.
