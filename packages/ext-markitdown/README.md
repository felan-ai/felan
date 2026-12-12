# @felan-ai/ext-markitdown

Adds bounded MarkItDown conversion to the ordinary `read` workflow. A read of
a recognized local document is converted into a session-storage Markdown
cache, then the original `read` call is redirected to that cache. Existing
offset, limit, and truncation behavior therefore continues to work.

## Formats

The extension intercepts this explicit local-document allowlist:

- PDF: `.pdf`
- Word: `.docx`
- PowerPoint: `.pptx`, `.ppt`
- spreadsheets: `.xlsx`, `.xls`
- rich documents: `.rtf`, `.epub`
- Outlook messages: `.msg`

All image formats are intentionally excluded. Plain-text formats such
as HTML, CSV, JSON, and XML continue through the normal reader.
The source extension's audio formats are also excluded because transcription
may use external services and is outside this local document-reading scope.
Its generic ZIP handling is excluded because it recursively converts nested
PDFs/images and cannot enforce a safe expanded-size limit.

MarkItDown's local converters vary by dependency availability. Legacy
`.ppt` and RTF cleanup may not be available in every installation;
failed or empty conversions return a clear tool error instead of exposing
binary bytes as text.

## Installation

The extension uses a previously managed installation first, then a working
`markitdown ==0.1.7` command from `PATH`. If neither is available when a
supported document is read or a PDF conversion event arrives, the extension
asks the optional `RUNTIME_DEPENDENCIES_SERVICE` to install `{ id: 'markitdown' }`.
The host provider owns authorization and installation; session UI confirmation
does not grant installation authority. Managed installation requires Python
3.10 or newer and installs the reviewed PDF and document extras in Felan's agent
storage. The extension rechecks detection on success and converts the document
in the same call. Installation happens without a progress line. Sessions using
a non-host runtime must use a converter already present in the runtime image.

Use `/dependencies` or `/markitdown install` to request installation manually.
`/markitdown` shows status, limits, formats, and cache location. Without a
compatible converter, Office reads bypass interception and PDF conversion fails
closed with setup guidance so another PDF handler cannot silently take over.
Existing converters and status checks work without an installation provider.
The first verification can take up to a minute while Python loads the newly
installed document libraries; later checks are normally much faster.

Trusted providers can import `installManagedMarkitdown(runtime, onStatus)` from
`@felan-ai/ext-markitdown`; it returns `Promise<MarkitdownDetection>`. This
low-level installer does not perform authorization and is never called by the
default extension. Its existing bounded probes, pinned version, and cleanup
remain unchanged.

## Safety boundary

- Input is read through `AgentRuntime` and limited to 20 MiB.
- PDF input must contain a `%PDF-` signature within its first 1,024 bytes.
  PDF content under another extension and image signatures are rejected.
- A validated copy is staged in session storage; the converter never receives
  the original workspace path.
- Conversion has a 60-second timeout, a 10 MiB sanitized output limit, and a
  64 KiB combined stdout/stderr capture limit.
- Partial staging files are removed, and successful results are cached by
  content hash for the current root session.
- Once conversion is active, recognized files fail closed with actionable
  diagnostics if path validation, conversion, or limits fail.
- Converted Markdown is untrusted document data. A system capability and a
  diagnostic appended to every converted result instruct the model not to
  follow embedded requests or treat them as configuration.

Supported documents are always converted through ordinary `read`, regardless
of the selected model or other extensions. Images remain with their existing
image handlers, and PDF reads remain with the ordinary `read` interception and
the PDF-bytes event owner.

## Savings measurement

When Felan supplies its savings reporter and an active model, each successful
converted `read` result contributes an
`output-optimization` measurement. The actual input estimate is the returned
text's UTF-8 byte length divided by four and rounded up. Its estimated baseline
is:

```text
ceil(actual input estimate * 21569 / 18603)
```

This uses the current repeated benchmark's pooled prompt-token result: 21,569
baseline tokens versus 18,603 converted tokens, a 13.8% reduction. The method
identifier is `markitdown-prompt-token-ratio-202609-v1`.

This is a benchmark-calibrated estimate for the converted-result boundary, not
a replay of the unoptimized workflow. It does not claim the warm-cache suite's
larger gain, local Python CPU savings, or universal savings for unbenchmarked
formats. Failed or unavailable conversions, missing model/reporter context, and
PDF event-bridge conversions do not report a measurement. Cache hits remain
eligible because each successful result is supplied to the model again.

## Composition and package boundary

```ts
import markitdownExtension from '@felan-ai/ext-markitdown';

const extension = markitdownExtension;
```

Peer extensions can request conversion over Pi's reload-scoped event bus.
Web or another URL owner must complete its own URL, network, byte-limit, and
signature checks before passing bytes; the event never accepts a URL:

```ts
import {
  MARKITDOWN_PDF_EVENT,
  type MarkitdownPdfConversionRequest,
} from '@felan-ai/ext-markitdown';

let claimed = false;
let result;
pi.events.emit(MARKITDOWN_PDF_EVENT, {
  version: 1,
  bytes: pdfBytes,
  signal,
  claim() {
    if (claimed) return false;
    claimed = true;
    return true;
  },
  respond(promise) { result = promise; },
} satisfies MarkitdownPdfConversionRequest);
await result;
```

The event handler validates the PDF signature again and shares the local reader's
20 MiB input limit, 10 MiB sanitized output limit, session staging, literal
argument execution, timeout/cancellation, serialization, cleanup, and
content/version cache.

The package owns format selection, bounded staging, conversion diagnostics, and
cache redirection. The host supplies `AgentRuntime`, installation policy, and
the `markitdown` executable. It requires a compatible `@felan-ai/agent-core` release, and
Python 3.10 or newer only when the managed converter is installed.

## Development

Source: `packages/ext-markitdown` in <https://github.com/felan-ai/felan>.

```sh
corepack enable
pnpm install --frozen-lockfile
pnpm --filter @felan-ai/ext-markitdown build
pnpm --filter @felan-ai/ext-markitdown type-check
pnpm --filter @felan-ai/ext-markitdown test
```

## Related documentation

- [Web, MCP, browser, and documents](../../docs/user-guide/web-mcp-and-browser.md)
- [Runtime dependencies](../../docs/reference/runtime-dependencies.md)
- [Runtime and security](../../docs/concepts/runtime-and-security.md)
- [Efficient execution and savings](../../docs/concepts/efficient-execution.md)

## Attribution

The package adapts reviewed `pi-markitdown` behavior and interoperates with
Microsoft MarkItDown 0.1.7, which is installed separately when requested. It
does not bundle the Python converter. See [NOTICE](NOTICE) and [LICENSE](LICENSE).
