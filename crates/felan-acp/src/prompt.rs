use serde_json::{Value, json};

use crate::rpc::{RpcError, items, js_trim, text};

const MAX_ENCODED: usize = 512 * 1024;
const MAX_BLOCKS: usize = 128;
const MAX_BLOCK: usize = 64 * 1024;
const MAX_TEXT: usize = 256 * 1024;
const MAX_RESOURCE: usize = 16 * 1024;

pub(crate) fn prepare(blocks: &Value) -> Result<String, RpcError> {
    if felan_json::to_string(blocks).len() > MAX_ENCODED {
        return Err(RpcError::invalid_params(
            "Prompt payload exceeds the maximum encoded size",
            Some(json!({"maxBytes": MAX_ENCODED})),
        ));
    }
    let blocks = items(blocks);
    if blocks.len() > MAX_BLOCKS {
        return Err(RpcError::invalid_params(
            "Prompt contains too many content blocks",
            Some(json!({"maxBlocks": MAX_BLOCKS})),
        ));
    }
    let mut prompt = String::new();
    let mut total = 0;
    for (index, block) in blocks.iter().enumerate() {
        if index != 0 {
            prompt.push('\n');
        }
        let start = prompt.len();
        match text(&block["type"]) {
            "text" => {
                let value = text(&block["text"]);
                bounded(value, "Prompt text block", MAX_BLOCK)?;
                no_nul(value, "Prompt text block")?;
                prompt.push_str(value);
            }
            "resource_link" => {
                for (field, label, prefix) in [
                    ("name", "Resource name", "Resource link: "),
                    ("uri", "Resource URI", "\nURI: "),
                    ("description", "Resource description", "\nDescription: "),
                    ("title", "Resource title", ""),
                    ("mimeType", "Resource MIME type", ""),
                ] {
                    if let Some(value) = block[field].as_str() {
                        no_nul(value, label)?;
                        bounded(value, label, MAX_RESOURCE)?;
                        if !prefix.is_empty() {
                            prompt.push_str(prefix);
                            prompt.push_str(value);
                        }
                    }
                }
            }
            kind => {
                return Err(RpcError::invalid_params(
                    &format!("Unsupported prompt content type: {kind}"),
                    Some(json!({"contentType": kind})),
                ));
            }
        }
        total += prompt.len() - start;
        if total > MAX_TEXT {
            return Err(too_long());
        }
    }
    let prompt = js_trim(&prompt);
    if prompt.is_empty() {
        return Err(RpcError::invalid_params(
            "Prompt must contain text or a resource link",
            None,
        ));
    }
    if prompt.len() > MAX_TEXT {
        return Err(too_long());
    }
    Ok(prompt.into())
}

fn too_long() -> RpcError {
    RpcError::invalid_params(
        "Prompt exceeds the maximum encoded size",
        Some(json!({"maxBytes": MAX_TEXT})),
    )
}

fn no_nul(value: &str, label: &str) -> Result<(), RpcError> {
    if value.contains('\0') {
        return Err(RpcError::invalid_params(
            &format!("{label} must not contain NUL bytes"),
            None,
        ));
    }
    Ok(())
}

fn bounded(value: &str, label: &str, max_bytes: usize) -> Result<(), RpcError> {
    if value.len() > max_bytes {
        return Err(RpcError::invalid_params(
            &format!("{label} exceeds the maximum encoded size"),
            Some(json!({"maxBytes": max_bytes})),
        ));
    }
    Ok(())
}
