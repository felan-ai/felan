use crate::{Outcome, aborted, diff, err, string, text};
use felan_runtime::{AgentRuntime, CancellationToken};
use icu_normalizer::ComposingNormalizer;
use serde_json::{Value, json};
use std::{ops::Range, path::Path};

fn single(v: &Value) -> bool {
    v["oldText"].is_string() && v["newText"].is_string()
}
pub(crate) fn prepare(mut args: Value) -> Value {
    if !args.is_object() {
        return args;
    }
    let input = &args["edits"];
    let parsed = input.as_str().and_then(|s| felan_json::parse(s).ok());
    if let Some(v) = parsed.filter(|v| v.is_array() || single(v)) {
        args["edits"] = if v.is_array() { v } else { json!([v]) };
    } else if single(input) {
        args["edits"] = json!([input]);
    }
    if single(&args) {
        let map = args.as_object_mut().unwrap();
        let old = map.shift_remove("oldText").unwrap();
        let new = map.shift_remove("newText").unwrap();
        let mut edits = args["edits"].as_array().cloned().unwrap_or_default();
        edits.push(json!({"oldText":old,"newText":new}));
        args["edits"] = edits.into();
    }
    args
}
fn lf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}
fn fuzzy(s: &str) -> String {
    ComposingNormalizer::new_nfkc()
        .normalize(s)
        .split('\n')
        .map(|s| {
            s.trim_end_matches(|c: char| c == '\u{feff}' || c.is_whitespace() && c != '\u{85}')
        })
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .map(|c| match c {
            '\u{2018}'..='\u{201b}' => '\'',
            '\u{201c}'..='\u{201f}' => '"',
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '\u{00a0}' | '\u{2002}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => ' ',
            c => c,
        })
        .collect()
}
pub(crate) struct Replacement {
    pub range: Range<usize>,
    pub new: String,
    index: usize,
}
fn replace(base: &str, edits: &[Replacement], start: usize) -> String {
    let mut result = String::new();
    let mut cursor = start;
    for r in edits {
        result.push_str(&base[cursor - start..r.range.start - start]);
        result.push_str(&r.new);
        cursor = r.range.end;
    }
    result.push_str(&base[cursor - start..]);
    result
}
pub(crate) fn line_starts(s: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(s.match_indices('\n').map(|(i, _)| i + 1))
        .collect()
}
fn widen(base: &str, normalized: &str, edits: &[Replacement]) -> Result<Vec<Replacement>, String> {
    let spans = |s: &str| {
        let mut starts = line_starts(s);
        if !s.ends_with('\n') && !s.is_empty() {
            starts.push(s.len());
        }
        starts
    };
    let a = spans(base);
    let b = spans(normalized);
    if a.len() != b.len() {
        return Err(
            "Cannot preserve unchanged lines because the base content has a different line count."
                .into(),
        );
    }
    let mut groups: Vec<(usize, usize, Range<usize>)> = Vec::new();
    for (i, r) in edits.iter().enumerate() {
        let start = b.partition_point(|&offset| offset <= r.range.start) - 1;
        let end = b
            .partition_point(|&offset| offset < r.range.end)
            .max(start + 1);
        if end >= b.len() {
            return Err("Replacement range is outside the base content.".into());
        }
        if let Some((_, prev, group)) = groups.last_mut()
            && start < *prev
        {
            *prev = (*prev).max(end);
            group.end = i + 1;
        } else {
            groups.push((start, end, i..i + 1));
        }
    }
    Ok(groups
        .into_iter()
        .map(|(start, end, group)| Replacement {
            range: a[start]..a[end],
            index: group.start,
            new: replace(&normalized[b[start]..b[end]], &edits[group], b[start]),
        })
        .collect())
}
fn matches(base: &str, edits: &[(String, String)], path: &str) -> Result<Vec<Replacement>, String> {
    let one = edits.len() == 1;
    for (i, (old, _)) in edits.iter().enumerate() {
        if old.is_empty() {
            return Err(format!(
                "{}oldText must not be empty in {path}.",
                if one {
                    String::new()
                } else {
                    format!("edits[{i}].")
                }
            ));
        }
    }
    let normalized = fuzzy(base);
    let used = edits
        .iter()
        .any(|(old, _)| !base.contains(old) && normalized.contains(&fuzzy(old)));
    let work = if used { &normalized } else { base };
    let fuzzy_base = fuzzy(work);
    let mut found = Vec::new();
    for (i, (old, new)) in edits.iter().enumerate() {
        let fuzzy_old = fuzzy(old);
        let m = work
            .find(old)
            .map(|p| (p, old.len()))
            .or_else(|| fuzzy_base.find(&fuzzy_old).map(|p| (p, fuzzy_old.len())));
        let Some((p, len)) = m else {
            return Err(if one {
                format!(
                    "Could not find the exact text in {path}. The old text must match exactly including all whitespace and newlines."
                )
            } else {
                format!(
                    "Could not find edits[{i}] in {path}. The oldText must match exactly including all whitespace and newlines."
                )
            });
        };
        let n = if fuzzy_old.is_empty() {
            fuzzy_base.encode_utf16().count().saturating_sub(1)
        } else {
            fuzzy_base.matches(&fuzzy_old).count()
        };
        if n > 1 {
            return Err(if one {
                format!(
                    "Found {n} occurrences of the text in {path}. The text must be unique. Please provide more context to make it unique."
                )
            } else {
                format!(
                    "Found {n} occurrences of edits[{i}] in {path}. Each oldText must be unique. Please provide more context to make it unique."
                )
            });
        }
        found.push(Replacement {
            index: i,
            range: p..p + len,
            new: new.clone(),
        });
    }
    found.sort_by_key(|r| r.range.start);
    for pair in found.windows(2) {
        if pair[0].range.end > pair[1].range.start {
            return Err(format!(
                "edits[{}] and edits[{}] overlap in {path}. Merge them into one edit or target disjoint regions.",
                pair[0].index, pair[1].index
            ));
        }
    }
    if used {
        widen(base, work, &found)
    } else {
        Ok(found)
    }
}
fn original(raw: &str, matched: &[Replacement]) -> String {
    let crlf: Vec<_> = raw
        .match_indices("\r\n")
        .enumerate()
        .map(|(n, (i, _))| i - n)
        .collect();
    let to_raw = |i: usize| i + crlf.partition_point(|&p| p < i);
    let mut out = String::new();
    let mut last = 0;
    let mut push = |s: &str| {
        if out.ends_with('\r') && s.starts_with('\n') {
            out.push('\n');
        }
        out.push_str(s);
    };
    for r in matched {
        let start = to_raw(r.range.start);
        push(&raw[last..start]);
        let newline = raw[start..]
            .find('\n')
            .map(|i| i + start)
            .or_else(|| raw[..start].rfind('\n'));
        let ending = match newline {
            Some(p) if p > 0 && raw.as_bytes()[p - 1] == b'\r' => "\r\n",
            None if raw.contains('\r') => "\r",
            _ => "\n",
        };
        push(&r.new.replace('\n', ending));
        last = to_raw(r.range.end);
    }
    push(&raw[last..]);
    out
}
pub(crate) async fn execute(
    rt: &dyn AgentRuntime,
    a: &Value,
    p: &Path,
    signal: &CancellationToken,
) -> Outcome {
    let name = string(a, "path")?;
    if let Err(e) = rt.read_file(p, &Default::default()).await {
        aborted(signal)?;
        let msg = e
            .code()
            .map(|c| format!("Error code: {c}"))
            .unwrap_or_else(|| format!("Error: {e}"));
        return Err(format!("Could not edit file: {name}. {msg}."));
    }
    aborted(signal)?;
    let bytes = rt.read_file(p, &Default::default()).await.map_err(err)?;
    aborted(signal)?;
    let raw = String::from_utf8_lossy(&bytes);
    let (bom, content) = raw
        .strip_prefix('\u{feff}')
        .map_or(("", raw.as_ref()), |s| ("\u{feff}", s));
    let base = lf(content);
    let mut edits = Vec::new();
    for r in a["edits"].as_array().ok_or("Expected edits array")? {
        edits.push((lf(string(r, "oldText")?), lf(string(r, "newText")?)));
    }
    let matched = matches(&base, &edits, name)?;
    let new = replace(&base, &matched, 0);
    if new == base {
        return Err(if edits.len() == 1 {
            format!(
                "No changes made to {name}. The replacement produced identical content. This might indicate an issue with special characters or the text not existing as expected."
            )
        } else {
            format!("No changes made to {name}. The replacements produced identical content.")
        });
    }
    let details = diff::generate(name, &base, &new, &matched);
    aborted(signal)?;
    let written = String::from(bom)
        + &if content == base {
            new
        } else {
            original(content, &matched)
        };
    rt.write_file(p, written.as_bytes(), &Default::default())
        .await
        .map_err(err)?;
    aborted(signal)?;
    Ok(text(
        format!("Successfully replaced {} block(s) in {name}.", edits.len()),
        Some(details),
    ))
}
