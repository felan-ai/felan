# Felan API extension

Load `FelanApiExtension::default()` with `felan_extension::Runner::load`. Bind an `Arc<dyn FelanPlatform>` under `FELAN_PLATFORM_SERVICE` to enable it. Without the service the package registers nothing, even when the host has an API key in its environment. With the service it registers the sequential `felan_api` tool and the `felan-api` capability. The package has no commands, hooks, UI or configuration schema.

`service::PlatformService::explicit` implements the provider exported by the TypeScript `/service` entry. It requires the API key, API base URL, public docs base URL and host transport. `Fetch::fetch_without_redirects` must reject redirects and return a streaming body. The provider sends authorization only for API requests. It limits the request and response to one MiB each, redacts the key and bounds model output by UTF-16 code units. A timeout covers response body reads as well as the initial request.

`FelanApiExtension::standalone` corresponds to the separate `createFelanApiExtension` factory. Its caller supplies a transport and environment lookup. Each registration resolves the current key. An explicit blank key disables the extension. The default package used by the daemon never calls this factory.

## Reference checks

Run `node tests/generate.mjs` in this directory to check the fixtures. Use `--write` to regenerate them from the built TypeScript package. The generator creates and removes an isolated temporary home. It uses a recording platform service and a fake HTTP transport. Neither the generator nor the Rust tests connect to a server. A missing TypeScript build skips the live check with a diagnostic.

`cargo test -p felan-ext-felan-api` replays the fixtures without Node. On Unix the tests load the extension into a real runner. They compare the serialized registration, service requests, results and HTTP call arguments. Two model preview cases and two one-MiB boundary cases compare the SHA-256 digest of the complete serialized result instead of storing repeated text. Timeout cases use paused Tokio time.

## TypeScript test map

The TypeScript locations are under `packages/ext-felan-api/test`. The Rust tests are in `tests/parity.rs`.

| TypeScript test | Behavior | Rust test |
| --- | --- | --- |
| `extension.test.ts:19` | No key | `registered_definition_and_optional_service` |
| `extension.test.ts:29` | Environment key enables one gateway | `registered_definition_and_optional_service` |
| `extension.test.ts:42` | Explicit blank key disables fallback | `registered_definition_and_optional_service` |
| `extension.test.ts:52` | Explicit key wins, query encoding and redacted path | `bounded_api_and_docs_requests` |
| `extension.test.ts:76` | Environment team slug in the prompt | `registered_definition_and_optional_service` |
| `extension.test.ts:91` | Explicit slug wins | `registered_definition_and_optional_service` |
| `extension.test.ts:103` | Explicit blank slug disables fallback | `registered_definition_and_optional_service` |
| `extension.test.ts:115` | API base normalization and JSON mutation | `bounded_api_and_docs_requests` |
| `extension.test.ts:138` | Unauthenticated docs index | `bounded_api_and_docs_requests` |
| `extension.test.ts:160` | All five rejected path cases, no fetch | `bounded_api_and_docs_requests` |
| `extension.test.ts:177` | No redirects, HTTP failure and key redaction | `bounded_api_and_docs_requests` |
| `extension.test.ts:197` | Caller abort reaches the caller as an error | `bounded_api_and_docs_requests` |
| `service.test.ts:14` | Optional service requirement, no ambient activation | `registered_definition_and_optional_service` |
| `service.test.ts:21` | Service-only registration, exact request and cancellation token | `registered_definition_and_optional_service`, `forwards_requests_and_signal` |
| `service.test.ts:35` | Invalid service team slug | `registered_definition_and_optional_service` |
| `service.test.ts:40` | Explicit local provider, including required arguments | `explicit_platform_provider` |
| `package.test.ts:8` | Package identity, license and TypeBox notice | `package_and_notice` |

## Not ported

The crate does not implement npm publishing or JavaScript peer version checks. It does not open sockets or run an external program. The host supplies HTTP I/O through the platform service or a `Fetch` implementation. The standalone constructor does not use a process-global fetch function.

## Differences and contract limits

- `PlatformRequest.query` is a map, not an optional map. An injected platform implementation cannot distinguish an omitted query from an explicit empty object. Both produce the same HTTP request.
- `CancellationToken` has no caller-supplied reason. A transport error raised on abort passes through. If cancellation ends a pending transport future first, Rust reports `This operation was aborted`.
- The service rejects credentials in a resolved API URL even if the origin and base path match. That prevents malformed relative paths from giving the transport a URL with user information.
- Rust strings cannot contain a lone surrogate. A rejected path whose 256-code-unit diagnostic cuts a supplementary character ends before that character. Model previews can preserve this split because they carry JSON text. Response parsing also inherits `felan-json`'s documented numeric and Unicode limits.
- A typed service accepts JSON values and schema-valid methods and targets. JavaScript values such as cyclic bodies and non-finite numbers have no representation here.
