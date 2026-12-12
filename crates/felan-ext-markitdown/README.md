# MarkItDown

`MarkitdownExtension` registers the `markitdown` capability, `/markitdown`, the `tool_call`, `tool_result` and `session_shutdown` hooks, and the `felan:markitdown:pdf-convert:v1` event. It adds no tool or configuration fields. It rewrites a supported `read` path to a session-local Markdown cache file and restores the original path for the result. Unavailable conversion blocks PDFs and leaves other supported documents to ordinary `read`.

## Host requirements

Load `MarkitdownExtension::default()` with the session's `AgentRuntime`, UI notifications and the existing `read` tool. The runtime must support bounded file reads, process execution, and agent and session storage. The host can keep the extension instance and call `set_active` with the same runtime when ordinary `read` is disabled or enabled. PDF consumers send `felan_extension::named_events::PdfRequest` on the registered channel. The optional savings reporter receives measurements only for attributable reads with visible text.

A conversion that cannot find MarkItDown requests setup through `RUNTIME_DEPENDENCIES_SERVICE`. `/markitdown install` can request setup before the first conversion. Without the service, an installed converter still works and the install command reports that setup is unavailable. Caller cancellation or session shutdown cancels conversion requests. The host can use `detect_version` and `install_managed` to implement its `markitdown` dependency provider. Registration never installs Python packages.

## TypeScript test map

The source directory is `packages/ext-markitdown/test`. Backticked case names refer to `tests/recorded.jsonl`, replayed by `replays_recorded_extension`, unless the row names another test. `replays_installer_and_runtime_paths` reads `tests/installer/recorded.json`. `replays_paths_and_versioned_bytes` reads `tests/bytes/recorded.json`. The generators run the built TypeScript package against fake storage and processes. They replace only the random staging UUIDs in process traces. Parameterized rows keep the source title and list their arguments.

### [extension.test.ts](../../packages/ext-markitdown/test/extension.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| uses the explicit supported-format allowlist | `replays_paths_and_versioned_bytes`, allowed and excluded paths. |
| converts a staged copy, preserves read navigation, caches by content, and appends an untrusted-data diagnostic | `office`, `read-error`, `no-text`. |
| intercepts a signature-validated local PDF through MarkItDown | `pdf`. |
| does not inspect images, text files, or non-read tool calls | `ignored`, `not-read`, `provider-ok`. |
| requires PDF signatures and rejects PDF or image content under the wrong extension | `invalid`, `renamed`, `image`. |
| serializes concurrent reads so identical content is converted once | `parallel-reads`, two overlapping local calls. |
| lets the host disable interception immediately | `disabled`, both paths. |
| keeps Office bypass but fails PDF reads closed when MarkItDown is unavailable | `office-missing`, `missing`. |
| fails closed on path errors after MarkItDown is available | `absent`. |
| enforces input, output, timeout, nonzero-exit, and empty-output boundaries | `input-limit`, `output-limit`, `timeout`, `failed`, `empty`. |
| handles byte-only PDF events with shared staging, cache, and converter metadata | `parallel`, `pdf`. A non-byte payload cannot construct `PdfRequest`. |
| takes ownership of event bytes before asynchronous detection and staging | `parallel`; the TypeScript caller overwrites its bytes after emission. The Rust event owns immutable bytes. |
| validates event PDF signatures and shared input/output bounds before returning content | `invalid`, `malformed-event`, `oversize-event`, `output-limit`. |
| cancels the converter process and removes event staging files | `cancel-queued`, including the interrupted active request and remaining files. |
| cancels outstanding event conversions on session shutdown | `cancel-shutdown`. |
| rejects a queued PDF promptly on cancellation without starting it | `cancel-queued`. |
| serializes local and event PDF conversion through one content cache | `parallel-read-event`, plus the subsequent hit in `pdf`. |
| includes converter version in the PDF content cache key | `replays_paths_and_versioned_bytes`, identical bytes with versions 0.1.7 and 0.1.8. |
| subscribes to the stable PDF conversion event for each load generation | `replays_recorded_extension` emits on the recorded channel after every fresh load. |
| lets only one listener claim and start a PDF conversion | `parallel`; each request is emitted twice before the caller takes its response. |
| contains a rejected conversion when the response callback throws | not ported. `PdfRequest::respond` stores a future. The Rust contract has no caller-supplied response callback that can throw. The `failed` case checks the conversion error. |
| reports only explicit installation and supported-format status through /markitdown | `missing`, `provider-ok`, including status, install and invalid arguments. |

### [installer.test.ts](../../packages/ext-markitdown/test/installer.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| prefers a compatible managed environment and falls back to PATH | `replays_installer_and_runtime_paths`: `managed`, `path`, `windows`. |
| rejects an exact-version installation whose PDF extra is missing | `replays_installer_and_runtime_paths`: `bad-probe`. |
| rejects missing and obsolete commands with explicit installation guidance | `replays_installer_and_runtime_paths`: `obsolete`, `missing-python`, `unverified`; `missing` also exercises absent commands. |
| creates a managed venv and installs the pinned document extras only after explicit invocation | `replays_installer_and_runtime_paths`: `install`. |
| reports Python and pip failures without throwing raw process output | `replays_installer_and_runtime_paths`: `missing-python`, `pip-failure`, `venv-failure`. |
| keeps an unresponsive CLI probe bounded | `replays_installer_and_runtime_paths`: `timeout`. |

### [runtime-path.test.ts](../../packages/ext-markitdown/test/runtime-path.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| joins paths according to the runtime root rather than the controller platform | `replays_installer_and_runtime_paths`, drive-letter, POSIX and UNC roots. |
| detects extensions across POSIX and Windows separators | `replays_paths_and_versioned_bytes`, mixed-case paths and separators. |

### [savings.test.ts](../../packages/ext-markitdown/test/savings.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| requires attribution and visible text, and keeps reporter failures fail-open | `savings_require_attribution_and_fail_open` and the measurements in `office`. |

### [service.test.ts](../../packages/ext-markitdown/test/service.test.ts)

| TypeScript test | Rust coverage |
| --- | --- |
| declares optional setup authority and keeps status/capability available without it | `missing`, registration and command traces without a provider. |
| routes only an explicit install to host authority and rechecks availability afterwards | `provider-ok`. |
| keeps %s separate from installation success | `provider-cancelled`, `provider-unavailable`. |
| joins in-flight setup at shutdown (abort rejection: %s) | `provider-join` for `false`, `provider-reject` for `true`. |
| releases setup admission after a provider failure without invoking an installer | `provider-failure`. |

## Not ported

The map gives the reason for each entry.

- `extension.test.ts`: contains a rejected conversion when the response callback throws

## Differences from TypeScript

- The Rust event type fixes the schema and owns `Arc<[u8]>`. It accepts one response future. There are no JavaScript callback exceptions or mutable input arrays to guard against.
- `set_active` uses the extension instance and runtime identity rather than a module-level weak map. Host setup helpers return a version or an error. Conversion and formatting helpers used by the TypeScript package are private in Rust.
- Native strings cannot contain a lone UTF-16 surrogate. If a diagnostic length limit splits a surrogate pair, Rust writes a replacement character. Process and provider failures use the runtime's typed result or error string rather than JavaScript exceptions.
