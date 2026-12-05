use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_agent::AgentToolResult;
use felan_models::{ContentBlock, Model};
use image::{DynamicImage, ImageOutputFormat, imageops::FilterType};
use serde_json::json;
use std::io::Cursor;

pub(crate) fn detect(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[255, 216, 255]) && b.get(3) != Some(&247) {
        Some("image/jpeg")
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        Some("image/png")
    } else if b.starts_with(b"GIF") {
        Some("image/gif")
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if b.starts_with(b"BM") && b.len() >= 26 {
        Some("image/bmp")
    } else {
        None
    }
}
fn encode(image: &DynamicImage, format: ImageOutputFormat) -> Option<Vec<u8>> {
    let mut b = Cursor::new(Vec::new());
    image.write_to(&mut b, format).ok()?;
    Some(b.into_inner())
}
fn tiff(b: &[u8]) -> Option<u16> {
    let le = b.get(..2)? == b"II";
    let short = |i: usize| {
        let v = b.get(i..i + 2)?.try_into().ok()?;
        Some(if le {
            u16::from_le_bytes(v)
        } else {
            u16::from_be_bytes(v)
        })
    };
    let v = b.get(4..8)?.try_into().ok()?;
    let ifd = (if le {
        u32::from_le_bytes(v)
    } else {
        u32::from_be_bytes(v)
    }) as usize;
    for i in 0..short(ifd)? as usize {
        let p = ifd + 2 + 12 * i;
        b.get(p..p + 12)?;
        if short(p)? == 274 {
            return short(p + 8);
        }
    }
    None
}
fn orientation(b: &[u8]) -> Option<u16> {
    if b.starts_with(b"\xff\xd8") {
        let mut i = 2;
        while b.get(i) == Some(&255) {
            let marker = *b.get(i + 1)?;
            if marker == 255 {
                i += 1;
                continue;
            }
            if matches!(marker, 218 | 217) {
                break;
            }
            let size = u16::from_be_bytes(b.get(i + 2..i + 4)?.try_into().ok()?) as usize;
            if size < 2 {
                break;
            }
            let segment = b.get(i + 4..i + 2 + size)?;
            if marker == 225
                && let Some(data) = segment.strip_prefix(b"Exif\0\0")
            {
                return tiff(data);
            }
            i += size + 2;
        }
    } else if b.starts_with(b"RIFF") {
        let mut pos = 12;
        while pos + 8 <= b.len() {
            let size = u32::from_le_bytes(b[pos + 4..pos + 8].try_into().ok()?) as usize;
            let data = b.get(pos + 8..pos + 8 + size)?;
            if &b[pos..pos + 4] == b"EXIF" {
                return tiff(data.strip_prefix(b"Exif\0\0").unwrap_or(data));
            }
            pos += 8 + size + (size & 1);
        }
    }
    None
}
fn process(
    image: DynamicImage,
    b: &[u8],
    original: &str,
    model: Option<&Model>,
    converted: bool,
) -> Option<(Vec<String>, String, String)> {
    let mut image = DynamicImage::ImageRgba8(image.into_rgba8());
    image = match orientation(b) {
        Some(2) => image.fliph(),
        Some(3) => image.rotate180(),
        Some(4) => image.flipv(),
        Some(5) => image.rotate90().fliph(),
        Some(6) => image.rotate90(),
        Some(7) => image.rotate270().fliph(),
        Some(8) => image.rotate270(),
        _ => image,
    };
    let resize = model
        .and_then(|m| m.input_limits.as_ref())
        .map(|l| &l["images"]["resize"]);
    let setting = |k: &str, default: f64| resize.and_then(|r| r[k].as_f64()).unwrap_or(default);
    let (mw, mh) = (
        setting("maxWidth", 2000.) as u32,
        setting("maxHeight", 2000.) as u32,
    );
    let cap = setting("maxBytes", 4718592.) as usize;
    let quality = setting("jpegQuality", 80.) as u8;
    let mut mime = original;
    let png;
    let bytes = if converted {
        mime = "image/png";
        png = encode(&image, ImageOutputFormat::Png)?;
        &png
    } else {
        b
    };
    let (ow, oh) = (image.width(), image.height());
    let (mut w, mut h) = (ow, oh);
    let fits = |b: &[u8]| b.len().div_ceil(3) * 4 < cap;
    let mut resized = false;
    let encoded = if w <= mw && h <= mh && fits(bytes) {
        STANDARD.encode(bytes)
    } else {
        resized = true;
        if w > mw {
            h = (h as f64 * mw as f64 / w as f64).round() as u32;
            w = mw;
        }
        if h > mh {
            w = (w as f64 * mh as f64 / h as f64).round() as u32;
            h = mh;
        }
        'resize: loop {
            if w == 0 || h == 0 {
                return None;
            }
            let resized = image.resize_exact(w, h, FilterType::Lanczos3);
            let png = encode(&resized, ImageOutputFormat::Png)?;
            let jpeg = encode(&resized, ImageOutputFormat::Jpeg(quality))?;
            let short_jpeg = jpeg.len().div_ceil(3) < png.len().div_ceil(3);
            let (best, kind) = if short_jpeg {
                (&jpeg, "image/jpeg")
            } else {
                (&png, "image/png")
            };
            if fits(best) {
                mime = kind;
                break STANDARD.encode(best);
            }
            for q in [85, 70, 55, 40] {
                if q != quality {
                    let jpg = encode(&resized, ImageOutputFormat::Jpeg(q))?;
                    if fits(&jpg) {
                        mime = "image/jpeg";
                        break 'resize STANDARD.encode(&jpg);
                    }
                }
            }
            if w == 1 && h == 1 {
                return None;
            }
            w = (w * 3 / 4).max(1);
            h = (h * 3 / 4).max(1);
        }
    };
    let mut hints = Vec::new();
    if converted {
        hints.push(format!("[Image converted from {original} to {mime}.]"));
    }
    if resized {
        let scale = ow as f64 / w as f64;
        // JavaScript toFixed rounds exact decimal ties up. Rust formatting rounds ties to even.
        let scale = if (scale * 8.).fract() == 0. && (scale * 8.) as u64 % 2 == 1 {
            let n = (scale * 100.).round() as u64;
            format!("{}.{:02}", n / 100, n % 100)
        } else {
            format!("{scale:.2}")
        };
        hints.push(format!(
            "[Image: original {ow}x{oh}, displayed at {w}x{h}. Multiply coordinates by {scale} to map to original image.]"
        ));
    }
    Some((hints, encoded, mime.to_owned()))
}
pub(crate) fn read(b: &[u8], mime: &str, model: Option<&Model>) -> AgentToolResult {
    let decoded = image::load_from_memory(b).ok();
    let conversion_failed = decoded.is_none() && mime == "image/bmp";
    if let Some((hints, data, mime)) =
        decoded.and_then(|image| process(image, b, mime, model, mime == "image/bmp"))
    {
        let note = std::iter::once(format!("Read image file [{mime}]"))
            .chain(hints)
            .collect::<Vec<_>>()
            .join("\n");
        let mut r = AgentToolResult::new();
        r.insert(
            "content".into(),
            json!([{"type":"text","text":note},{"type":"image","data":data,"mimeType":mime}]),
        );
        if let Some(m) = model
            && !m.input.iter().any(|s| s == "image")
        {
            r.insert("details".into(), json!({"imageUnsupportedByModel":m.id}));
        }
        r.insert(
            "structuredContent".into(),
            json!({"type":"image","data":data,"mimeType":mime,"note":note}),
        );
        r
    } else {
        let why = if conversion_failed {
            "converted to a supported inline image format"
        } else {
            "resized below the inline image size limit"
        };
        let s = format!("Read image file [{mime}]\n[Image omitted: could not be {why}.]");
        let mut r = crate::text(&s, None);
        r.insert("structuredContent".into(), json!(s));
        r
    }
}

const CONVERSION_ERROR: &str =
    "[Image omitted: could not be converted to a supported inline image format.]";
const RESIZE_ERROR: &str =
    "[Image omitted: could not be resized below the inline image size limit.]";

pub fn normalize_prompt_images(
    mut prompt: String,
    images: Vec<ContentBlock>,
    model: &Model,
    auto_resize: bool,
) -> (String, Vec<ContentBlock>) {
    let mut hints = Vec::new();
    let images = images
        .into_iter()
        .filter_map(|image| {
            let ContentBlock::Image { data, mime_type } = image else {
                return Some(image);
            };
            match normalize_attachment(&data, &mime_type, model, auto_resize) {
                Ok((notes, data, mime_type)) => {
                    hints.extend(notes);
                    Some(ContentBlock::Image { data, mime_type })
                }
                Err(note) => {
                    hints.push(note.into());
                    None
                }
            }
        })
        .collect();
    if !hints.is_empty() {
        prompt.push_str("\n\n");
        prompt.push_str(&hints.join("\n"));
    }
    (prompt, images)
}

fn normalize_attachment(
    data: &str,
    mime: &str,
    model: &Model,
    auto_resize: bool,
) -> Result<(Vec<String>, String, String), &'static str> {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mime = if mime == "image/jpg" {
        "image/jpeg"
    } else {
        &mime
    };
    let converted = !matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    );
    let bytes = STANDARD.decode(data).map_err(|_| {
        if converted {
            CONVERSION_ERROR
        } else {
            RESIZE_ERROR
        }
    })?;
    if !auto_resize && !converted {
        return Ok((Vec::new(), STANDARD.encode(bytes), mime.into()));
    }
    let image = image::load_from_memory(&bytes).map_err(|_| {
        if converted {
            CONVERSION_ERROR
        } else {
            RESIZE_ERROR
        }
    })?;
    if auto_resize {
        return process(image, &bytes, mime, Some(model), converted).ok_or(RESIZE_ERROR);
    }
    let png = encode(&image, ImageOutputFormat::Png).ok_or(CONVERSION_ERROR)?;
    Ok((
        vec![format!("[Image converted from {mime} to image/png.]")],
        STANDARD.encode(png),
        "image/png".into(),
    ))
}
