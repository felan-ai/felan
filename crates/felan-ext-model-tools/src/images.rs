use super::{blank, result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_agent::{AgentToolResult, CancellationToken};
use felan_extension::{
    Result,
    services::{ImageModelInfo, ImagesContext, ImagesStopReason, ModelsService},
};
use felan_models::{ContentBlock, ModelReference, Usage};
use felan_runtime::{AgentRuntime, StorageScope};
use serde_json::{Value, json};
use std::{path::Path, time::Instant};
use uuid::Uuid;

const CANCELLED: &str = "Image request was cancelled.";
const FAILED: &str = "Image generation failed. Check host provider configuration and request.";
const INVALID: &str =
    "Invalid image request. Use action=list or action=generate with provider, model and prompt.";
const BAD_OUTPUT: &str =
    "Image provider returned invalid image content. No artifacts were written.";
const UNREADABLE: &str = "Reference image could not be read or has an unsupported raster format.";
const UNSAVED: &str = "Generated image artifacts could not be saved.";

fn check(signal: &CancellationToken) -> Result<()> {
    if signal.is_cancelled() {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}
fn error(signal: &CancellationToken, message: &str) -> String {
    if signal.is_cancelled() {
        CANCELLED
    } else {
        message
    }
    .into()
}

pub(super) async fn discover(
    models: &dyn ModelsService,
    signal: Option<&CancellationToken>,
) -> Result<Vec<ImageModelInfo>> {
    if let Some(s) = signal {
        check(s)?;
    }
    let found = models.get_available_images(None, signal).await;
    if let Some(s) = signal {
        check(s)?;
    }
    found.map_err(|_| {
        "Configured image models could not be discovered. Check host provider configuration.".into()
    })
}

fn format(data: &[u8]) -> Result<(&'static str, &'static str)> {
    // Buffer's ASCII decoder drops the high bit for these signature comparisons.
    let ascii = |offset: usize, sig: &[u8]| {
        data.get(offset..offset + sig.len())
            .is_some_and(|s| s.iter().zip(sig).all(|(a, b)| a & 0x7f == *b))
    };
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok(("image/png", "png"))
    } else if data.starts_with(&[255, 216, 255]) {
        Ok(("image/jpeg", "jpg"))
    } else if ascii(0, b"GIF87a") || ascii(0, b"GIF89a") {
        Ok(("image/gif", "gif"))
    } else if ascii(0, b"RIFF") && ascii(8, b"WEBP") {
        Ok(("image/webp", "webp"))
    } else if data.len() >= 14 && data.starts_with(b"BM") {
        Ok(("image/bmp", "bmp"))
    } else {
        Err("Unsupported image data. Use PNG, JPEG, GIF, WebP or BMP raster images.".into())
    }
}
struct Image<'a> {
    bytes: Vec<u8>,
    mime: &'a str,
    ext: &'static str,
}
fn decode<'a>(data: &str, mime: &'a str) -> Result<Image<'a>> {
    if data.is_empty() {
        return Err("Invalid image data.".into());
    }
    let bytes = STANDARD.decode(data).map_err(|_| "Invalid image data.")?;
    let (kind, ext) = format(&bytes)?;
    if mime != kind {
        return Err("Image MIME type does not match its data.".into());
    }
    Ok(Image { bytes, mime, ext })
}
fn local(path: &str) -> bool {
    let sep = |c| matches!(c, '/' | '\\');
    let alpha = |c: char| c.is_ascii_alphabetic() || matches!(c, 'K' | 'ſ');
    if blank(path)
        || path.contains('\0')
        || path.chars().take(2).filter(|c| sep(*c)).count() == 2
        || path.split(sep).any(|s| s == "..")
    {
        return false;
    }
    if let Some((scheme, rest)) = path.split_once(':')
        && scheme.starts_with(alpha)
        && scheme
            .chars()
            .all(|c| alpha(c) || c.is_ascii_digit() || matches!(c, '+' | '.' | '-'))
    {
        return scheme.chars().count() == 1 && rest.starts_with(sep);
    }
    true
}

async fn save(
    runtime: &dyn AgentRuntime,
    images: &[Image<'_>],
    signal: &CancellationToken,
) -> Result<Vec<Value>> {
    let storage = runtime.storage(StorageScope::Session);
    let parent = Path::new("model-tools/images");
    let dir = format!("model-tools/images/{}", Uuid::new_v4());
    check(signal)?;
    storage
        .mkdir(parent, true)
        .await
        .map_err(|_| error(signal, UNSAVED))?;
    storage
        .mkdir(Path::new(&dir), false)
        .await
        .map_err(|_| error(signal, UNSAVED))?;
    let written = async {
        let mut artifacts = Vec::with_capacity(images.len());
        for (i, image) in images.iter().enumerate() {
            check(signal)?;
            let path = format!("{}/{}.{}", dir, i + 1, image.ext);
            storage
                .write_file(Path::new(&path), &image.bytes)
                .await
                .map_err(|_| error(signal, UNSAVED))?;
            artifacts.push(json!({"path":storage.root().join(path),"mimeType":image.mime}));
        }
        check(signal)?;
        Ok(artifacts)
    }
    .await;
    if written.is_err() {
        let _ = storage.remove(Path::new(&dir), true).await;
    }
    written
}

fn usage(value: &Usage, model: &ImageModelInfo) -> Option<Value> {
    let valid = |n: f64| n.is_finite() && n >= 0.;
    if ![
        value.input,
        value.output,
        value.cache_read,
        value.cache_write,
        value.total_tokens,
    ]
    .into_iter()
    .all(valid)
    {
        return None;
    }
    let mut usage = json!({"input":value.input,"output":value.output,"cacheRead":value.cache_read,"cacheWrite":value.cache_write,"totalTokens":value.total_tokens});
    if let Some(n) = value.reasoning.filter(|v| valid(*v)) {
        usage["reasoning"] = json!(n)
    }
    if let Some(n) = value.cache_write1h.filter(|v| valid(*v)) {
        usage["cacheWrite1h"] = json!(n)
    }
    let rate = &model.cost;
    let c = &value.cost;
    if [c.input, c.output, c.cache_read, c.cache_write, c.total]
        .into_iter()
        .all(valid)
        && (c.total > 0.
            || [
                rate.input,
                rate.output,
                rate.cache_read,
                rate.cache_write,
                rate.image_output.unwrap_or(0.),
            ]
            .into_iter()
            .any(|r| r > 0.))
    {
        usage["cost"] = json!({"input":c.input,"output":c.output,"cacheRead":c.cache_read,"cacheWrite":c.cache_write,"total":c.total});
    }
    Some(usage)
}

pub(super) async fn execute(
    runtime: &dyn AgentRuntime,
    models: &dyn ModelsService,
    input: &Value,
    signal: &CancellationToken,
) -> Result<AgentToolResult> {
    let args = input.as_object().ok_or(INVALID)?;
    let nonempty = |v: &Value| v.as_str().is_some_and(|s| !s.is_empty());
    if !args.iter().all(|(k, v)| match k.as_str() {
        "action" => matches!(v.as_str(), Some("list" | "generate")),
        "provider" | "model" | "prompt" => nonempty(v),
        "referencePaths" => v.as_array().is_some_and(|a| a.iter().all(nonempty)),
        _ => false,
    }) {
        return Err(INVALID.into());
    }
    let list = match input["action"].as_str() {
        Some("list") => true,
        Some("generate") => false,
        _ => return Err(INVALID.into()),
    };
    if list && args.len() != 1 {
        return Err("Image model listing accepts only action=list.".into());
    }
    if !list
        && ["provider", "model", "prompt"]
            .iter()
            .any(|k| input[k].as_str().is_none_or(blank))
    {
        return Err(
            "Image generation requires an explicit provider, model and nonempty prompt.".into(),
        );
    }
    let available = discover(models, Some(signal)).await?;
    if list {
        return Ok(result(
            json!({"models":available.iter().map(|m|json!({"provider":m.provider,"model":m.id,"name":m.name,"input":m.input,"output":m.output})).collect::<Vec<_>>()}),
        ));
    }
    let model = available.iter()
        .find(|m| input["provider"] == m.provider && input["model"] == m.id)
        .ok_or("Selected image model is no longer available. Use action=list and check host provider configuration.")?;
    let mut ctx = ImagesContext {
        input: vec![ContentBlock::Text {
            text: input["prompt"].as_str().expect("validated prompt").into(),
            text_signature: None,
        }],
    };
    if let Some(paths) = input["referencePaths"].as_array() {
        if !paths.is_empty() && !model.input.iter().any(|s| s == "image") {
            return Err("Selected image model does not accept reference images.".into());
        }
        for path in paths {
            let path = path.as_str().expect("validated path");
            if !local(path) {
                return Err(
                    "Reference images require local paths without traversal segments or URLs."
                        .into(),
                );
            }
            check(signal)?;
            let bytes = runtime
                .read_file(Path::new(path), &Default::default())
                .await
                .map_err(|_| error(signal, UNREADABLE))?;
            let (mime, _) = format(&bytes).map_err(|_| error(signal, UNREADABLE))?;
            ctx.input.push(ContentBlock::Image {
                data: STANDARD.encode(bytes),
                mime_type: mime.into(),
            });
        }
    }
    let started = Instant::now();
    check(signal)?;
    let response = models
        .generate_images(
            &ModelReference {
                provider: model.provider.clone(),
                id: model.id.clone(),
            },
            ctx,
            Some(signal),
        )
        .await
        .map_err(|_| error(signal, FAILED))?;
    check(signal)?;
    match response.stop_reason {
        ImagesStopReason::Stop => {}
        ImagesStopReason::Error => return Err(FAILED.into()),
        ImagesStopReason::Aborted => return Err(CANCELLED.into()),
    }
    let mut images = vec![];
    for block in &response.output {
        match block {
            ContentBlock::Image { data, mime_type } => {
                images.push(decode(data, mime_type).map_err(|_| BAD_OUTPUT)?)
            }
            ContentBlock::Text { .. } => {}
            _ => return Err(BAD_OUTPUT.into()),
        }
    }
    if images.is_empty() {
        return Err("Image provider returned no images. No artifacts were written.".into());
    }
    let artifacts = save(runtime, &images, signal).await?;
    let mut details = json!({"provider":model.provider,"model":model.id,"artifacts":artifacts,"elapsedMs":started.elapsed().as_millis() as u64});
    let mut accounting = None;
    if let Some(usage) = response.usage.as_ref().and_then(|u| usage(u, model)) {
        if usage.get("cost").is_some() {
            accounting = Some(usage.clone());
        }
        details["usage"] = usage;
    }
    let mut out = result(details);
    let content = out["content"].as_array_mut().expect("tool result content");
    for b in response.output {
        content.push(match b {
            ContentBlock::Text { text, .. } => json!({"type":"text","text":text}),
            ContentBlock::Image { data, mime_type } => {
                json!({"type":"image","data":data,"mimeType":mime_type})
            }
            _ => unreachable!("validated response"),
        });
    }
    if let Some(accounting) = accounting {
        out.insert("usage".into(), accounting);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recorded_raster_signatures() {
        let rows = felan_json::parse(include_str!("../tests/formats.json")).unwrap();
        for row in rows.as_array().unwrap() {
            let data = row["b64"].as_str().unwrap();
            let bytes = STANDARD.decode(data).unwrap();
            match format(&bytes) {
                Ok((kind, ext)) => {
                    assert_eq!(json!({"mimeType":kind,"extension":ext}), row["format"]);
                    assert_eq!(
                        STANDARD.encode(decode(data, kind).unwrap().bytes),
                        row["decoded"]
                    );
                }
                Err(e) => assert_eq!(e, row["error"]),
            }
        }
    }
}
