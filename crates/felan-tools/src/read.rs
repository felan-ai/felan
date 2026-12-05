use crate::{MAX_BYTES, Outcome, err, files, images, js_num, slice_index, string, text};
use felan_models::Model;
use felan_runtime::AgentRuntime;
use serde_json::{Value, json};

pub(crate) struct Head {
    pub text: String,
    pub truncated: Option<Value>,
}
pub(crate) fn head(s: String, max: usize) -> Head {
    let lines: Vec<_> = s.split_terminator('\n').collect();
    if lines.len() <= max && s.len() <= MAX_BYTES {
        return Head {
            text: s,
            truncated: None,
        };
    }
    let mut count = 0;
    let mut bytes = 0;
    let mut by = "lines";
    for &line in lines.iter().take(max) {
        let size = line.len() + usize::from(count > 0);
        if bytes + size > MAX_BYTES {
            by = "bytes";
            break;
        }
        bytes += size;
        count += 1;
    }
    let output = lines[..count].join("\n");
    let truncated = json!({"content":output,"truncated":true,"truncatedBy":by,"totalLines":lines.len(),"totalBytes":s.len(),"outputLines":count,"outputBytes":bytes,"lastLinePartial":false,"firstLineExceedsLimit":lines.first().is_some_and(|s|s.len()>MAX_BYTES),"maxLines":max,"maxBytes":MAX_BYTES});
    Head {
        text: output,
        truncated: Some(truncated),
    }
}
fn size(bytes: usize) -> String {
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let (scale, unit) = if bytes < 1024 * 1024 {
        (1024, "KB")
    } else {
        (1024 * 1024, "MB")
    };
    let tenths = (bytes * 10 + scale / 2) / scale;
    format!("{}.{}{unit}", tenths / 10, tenths % 10)
}
pub(crate) async fn execute(rt: &dyn AgentRuntime, args: &Value, model: Option<&Model>) -> Outcome {
    let name = string(args, "path")?;
    let p = files::read_path(rt.cwd(), name).await?;
    rt.read_file(&p, &Default::default()).await.map_err(err)?;
    let mime = images::detect(&rt.read_file(&p, &Default::default()).await.map_err(err)?);
    let buffer = rt.read_file(&p, &Default::default()).await.map_err(err)?;
    if let Some(mime) = mime {
        let model = model.cloned();
        return tokio::task::spawn_blocking(move || images::read(&buffer, mime, model.as_ref()))
            .await
            .map_err(err);
    }
    let content = String::from_utf8_lossy(&buffer);
    let lines: Vec<_> = content.split('\n').collect();
    let total = lines.len();
    let offset = args["offset"].as_f64().unwrap_or(1.0);
    let start = (offset - 1.0).max(0.0);
    let end = args["limit"]
        .as_f64()
        .map(|n| (start + n).min(total as f64));
    if start >= total as f64 {
        return Err(format!(
            "Offset {} is beyond end of file ({total} lines total)",
            js_num(offset)
        ));
    }
    let first = slice_index(start, total);
    let tail = end.map_or(total, |e| slice_index(e, total));
    let h = head(lines[first..tail.max(first)].join("\n"), 2000);
    let mut output = h.text;
    if let Some(d) = &h.truncated {
        let line = js_num(start + 1.0);
        if d["firstLineExceedsLimit"] == true {
            if start.fract() != 0.0 {
                return Err("The \"string\" argument must be of type string or an instance of Buffer or ArrayBuffer. Received undefined".into());
            }
            output = format!(
                "[Line {line} is {}, exceeds 50.0KB limit. Use bash: sed -n '{line}p' {name} | head -c {MAX_BYTES}]",
                size(lines[first].len())
            );
        } else {
            let last = start + d["outputLines"].as_f64().unwrap();
            let cap = if d["truncatedBy"] == "lines" {
                ""
            } else {
                " (50.0KB limit)"
            };
            output += &format!(
                "\n\n[Showing lines {line}-{} of {total}{cap}. Use offset={} to continue.]",
                js_num(last),
                js_num(last + 1.0)
            );
        }
    } else if let Some(e) = end
        && e < total as f64
    {
        output += &format!(
            "\n\n[{} more lines in file. Use offset={} to continue.]",
            js_num(total as f64 - e),
            js_num(e + 1.0)
        );
    }
    let mut result = text(&output, h.truncated.map(|d| json!({"truncation":d})));
    result.insert("structuredContent".into(), json!(output));
    Ok(result)
}
