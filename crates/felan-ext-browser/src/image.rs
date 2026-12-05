use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_runtime::{AgentRuntime, FileReadOptions};
use image::{GenericImageView, ImageFormat, ImageOutputFormat, imageops::FilterType, io::Reader};
use serde_json::{Value, json};
use std::{io::Cursor, path::Path};

const MAX_INPUT: usize = 20 * 1024 * 1024;
const MAX_ENCODED: usize = 4 * 1024 * 1024;
fn mime(b: &[u8]) -> Option<(&'static str, ImageFormat)> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", ImageFormat::Png))
    } else if b.starts_with(b"\xff\xd8\xff") {
        Some(("image/jpeg", ImageFormat::Jpeg))
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some(("image/gif", ImageFormat::Gif))
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        Some(("image/webp", ImageFormat::WebP))
    } else {
        None
    }
}
fn tiff(b: &[u8]) -> Option<u16> {
    let le = b.get(..2)? == b"II";
    let short = |i: usize| {
        let v = b.get(i..i.checked_add(2)?)?.try_into().ok()?;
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
            let data = b.get(pos + 8..(pos + 8).checked_add(size)?)?;
            if &b[pos..pos + 4] == b"EXIF" {
                return tiff(data.strip_prefix(b"Exif\0\0").unwrap_or(data));
            }
            pos += 8 + size + (size & 1);
        }
    }
    None
}
fn fit(bytes: Vec<u8>, mime: &str, fmt: ImageFormat, path: &str) -> Option<(Value, Value)> {
    let reader = || Reader::with_format(Cursor::new(&bytes), fmt);
    let (w, h) = reader().into_dimensions().ok()?;
    if u64::from(w) * u64::from(h) > 32_000_000 {
        return None;
    }
    let img = reader().decode().ok()?;
    let img = match orientation(&bytes) {
        Some(2) => img.fliph(),
        Some(3) => img.rotate180(),
        Some(4) => img.flipv(),
        Some(5) => img.rotate90().fliph(),
        Some(6) => img.rotate90(),
        Some(7) => img.rotate270().fliph(),
        Some(8) => img.rotate270(),
        _ => img,
    };
    let (w, h) = img.dimensions();
    let result = |bytes: Vec<u8>, mime: &str, w: u32, h: u32, resized: bool| {
        (
            json!({"path":path,"delivered":true,"mimeType":mime,"width":w,"height":h,"wasResized":resized}),
            json!({"type":"image","data":STANDARD.encode(bytes),"mimeType":mime}),
        )
    };
    let size = |n: usize| 4 * n.div_ceil(3);
    if w <= 2000 && h <= 2000 && size(bytes.len()) < MAX_ENCODED {
        return Some(result(bytes, mime, w, h, false));
    }
    let img = image::DynamicImage::ImageRgba8(img.into_rgba8());
    let (mut w, mut h) = (w, h);
    if w > 2000 {
        h = ((f64::from(h) * 2000.0 / f64::from(w)).round() as u32).max(1);
        w = 2000;
    }
    if h > 2000 {
        w = ((f64::from(w) * 2000.0 / f64::from(h)).round() as u32).max(1);
        h = 2000;
    }
    loop {
        let resized = img.resize_exact(w, h, FilterType::Lanczos3);
        let encode = |fmt: ImageOutputFormat| {
            let mut buf = Cursor::new(Vec::new());
            resized.write_to(&mut buf, fmt).ok()?;
            Some(buf.into_inner())
        };
        let png = encode(ImageOutputFormat::Png)?;
        let jpeg = encode(ImageOutputFormat::Jpeg(80))?;
        let (b, m) = if size(jpeg.len()) < size(png.len()) {
            (jpeg, "image/jpeg")
        } else {
            (png, "image/png")
        };
        if size(b.len()) < MAX_ENCODED {
            return Some(result(b, m, w, h, true));
        }
        for q in [85, 70, 55, 40] {
            let b = encode(ImageOutputFormat::Jpeg(q))?;
            if size(b.len()) < MAX_ENCODED {
                return Some(result(b, "image/jpeg", w, h, true));
            }
        }
        if w == 1 && h == 1 {
            return None;
        }
        (w, h) = ((w * 3 / 4).max(1), (h * 3 / 4).max(1));
    }
}
pub(crate) async fn read(
    rt: &dyn AgentRuntime,
    path: &str,
    supports: bool,
) -> (Value, Option<Value>) {
    let trimmed = path.trim_matches(crate::js_whitespace);
    let fail = |p: &str, r: &str| (json!({"path":p,"delivered":false,"reason":r}), None);
    if trimmed.is_empty() {
        return fail(path, "empty screenshot path");
    }
    if !supports {
        return fail(trimmed, "selected model does not support image input");
    }
    let data = match rt
        .read_file(
            Path::new(trimmed),
            &FileReadOptions {
                max_bytes: Some(MAX_INPUT),
            },
        )
        .await
    {
        Ok(b) if b.len() <= MAX_INPUT => b,
        Ok(_) => {
            return fail(
                trimmed,
                "screenshot could not be read: screenshot exceeds the input limit",
            );
        }
        Err(e) => {
            let msg = e
                .to_string()
                .split(|c: char| c.is_ascii_control() || crate::js_whitespace(c))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            return fail(
                trimmed,
                &format!(
                    "screenshot could not be read: {}",
                    crate::boundary::prefix(&msg, 300)
                ),
            );
        }
    };
    let Some((mime, fmt)) = mime(&data) else {
        return fail(
            trimmed,
            "screenshot is not a supported PNG, JPEG, GIF, or WebP image",
        );
    };
    let name = trimmed.to_owned();
    match tokio::task::spawn_blocking(move || fit(data, mime, fmt, &name))
        .await
        .ok()
        .flatten()
    {
        Some((d, i)) => (d, Some(i)),
        None => (
            json!({"path":trimmed,"delivered":false,"mimeType":mime,"reason":"screenshot could not be decoded or resized within Felan image limits"}),
            None,
        ),
    }
}
