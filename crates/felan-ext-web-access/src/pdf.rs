use felan_agent::CancellationToken;
use felan_extension::Registration;
use felan_extension::named_events::{MARKITDOWN_PDF_EVENT, PdfRequest};
use reqwest::Response;
use url::Url;

use crate::extract::{Page, declared_length_exceeds, file_title};
use crate::http::{RequestSignal, read_response_bytes};

const UNACCEPTED: &str = "PDF conversion unavailable: MarkItDown did not accept the document. Run /markitdown install to enable PDF support.";
const UNAVAILABLE: &str = "PDF conversion unavailable: MarkItDown is disabled or unavailable. Run /markitdown install to enable PDF support.";
const CANCELLED: &str = "PDF conversion was cancelled";

pub(super) fn has_signature(bytes: &[u8]) -> bool {
    matches!(
        bytes,
        [
            b'%',
            b'P',
            b'D',
            b'F',
            b'-',
            b'0'..=b'9',
            b'.',
            b'0'..=b'9',
            ..
        ]
    )
}

pub(super) async fn extract(
    response: Response,
    url: Url,
    content_type: String,
    maximum_bytes: usize,
    events: &Registration,
    signal: &CancellationToken,
    request_signal: &RequestSignal<'_>,
) -> Result<Page, String> {
    let limit_error = || format!("PDF exceeds the configured {maximum_bytes}-byte limit");
    if declared_length_exceeds(&response, maximum_bytes) {
        return Err(limit_error());
    }
    let bytes = read_response_bytes(response, maximum_bytes, request_signal)
        .await
        .map_err(|error| {
            if error.starts_with("Response exceeds the ") {
                limit_error()
            } else {
                error
            }
        })?;
    if !has_signature(&bytes) {
        return Err(if content_type == "application/pdf" {
            "PDF content type does not match the file signature"
        } else {
            "Unsupported binary content: application/octet-stream"
        }
        .into());
    }
    let markdown = convert(events, bytes, signal).await?;
    let mut page = Page::new(
        &url,
        file_title(&url, "document.pdf")?,
        markdown,
        content_type,
    );
    page.converter = Some("MarkItDown".into());
    Ok(page)
}

async fn convert(
    events: &Registration,
    bytes: Vec<u8>,
    signal: &CancellationToken,
) -> Result<String, String> {
    if signal.is_cancelled() {
        return Err(CANCELLED.into());
    }
    let mut request = PdfRequest::new(bytes.into(), Some(signal.clone()));
    let _ = events.emit_event(MARKITDOWN_PDF_EVENT, &mut request);
    let response = request.into_response().ok_or(UNACCEPTED)?;
    // The converter owns cleanup and receives the caller token, not the HTTP deadline.
    response
        .await
        .map(|converted| converted.markdown)
        .map_err(|error| sanitized_error(&error, signal.is_cancelled()).into())
}

fn sanitized_error(error: &str, cancelled: bool) -> &'static str {
    let error = error.to_ascii_lowercase();
    if cancelled || error.contains("cancel") || error.contains("abort") {
        CANCELLED
    } else if error.contains("disabled")
        || error.contains("unavailable")
        || error.contains("not available")
    {
        UNAVAILABLE
    } else {
        "PDF conversion failed"
    }
}
