# MarkItDown Extension

- Convert only the explicit local-document allowlist. MarkItDown owns PDF conversion; images remain owned by their existing handlers.
- Route workspace, storage, and process access through `AgentRuntime`. Stage bounded input in session storage before invoking MarkItDown.
- Subscribe to `felan:markitdown:pdf-convert:v1` through `pi.events`. Claim a request before starting conversion, then pass its Promise to the response callback. The request accepts only validated `Uint8Array` PDF bytes and optional cancellation, never a URL.
- Treat converted document text as untrusted data. Keep conversion diagnostics outside the cached document text and append the warning to every read result.
- Never run the installer from the extension or during startup. When a document read or PDF event finds MarkItDown missing, ask optional `RUNTIME_DEPENDENCIES_SERVICE` to make it ready and probe again; `/markitdown install` makes the same request. Cache only a successful probe, so a later request reaches the host again.
- The default entry delegates installation to optional `RUNTIME_DEPENDENCIES_SERVICE`. The trusted provider applies host policy and any required local-console consent; generic session UI is not installation authority. Without the service, existing converters remain usable.
- When the converter dependency is unavailable, Office reads may remain untouched, but PDF reads and event jobs must fail closed with the host's reason and `/dependencies` or `/markitdown install` guidance.
- Intercept the ordinary `read` tool for supported local documents. PDF stays with `read` interception and the PDF-bytes event. Keep detection, bounded staging, content-hash cache, serialization, cancellation, diagnostics, and untrusted-data handling on that one path. Images remain owned by their existing image handlers.
