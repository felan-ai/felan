use super::report::s;
use felan_agent::CancellationToken;
use felan_extension::{
    Result,
    ui::{ExtensionUi, PresentOptions},
};
use felan_protocol::UiActionRequestOutcome;
use serde_json::{Value, json};
use std::{
    fmt::Write,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn fixed(value: f64, places: usize) -> String {
    if value.abs() >= 1e21 {
        return felan_json::number_to_string(value);
    }
    // Rust rounds exact decimal ties to even. For one decimal place only
    // quarter fractions with an odd numerator can be exact ties in binary.
    if places == 0 {
        return felan_json::number_to_string(value.round());
    }
    let fraction = value.abs().fract();
    if fraction == 0.25 || fraction == 0.75 {
        return format!(
            "{}{}.{:01}",
            if value < 0. { "-" } else { "" },
            value.abs().trunc() as u64,
            if fraction == 0.25 { 3 } else { 8 }
        );
    }
    format!("{value:.1}")
}
pub(super) fn format_tokens(tokens: f64) -> String {
    let (n, suffix) = if tokens >= 1_000_000. {
        (tokens / 1_000_000., "M")
    } else if tokens >= 1_000. {
        (tokens / 1_000., "k")
    } else {
        return felan_json::number_to_string(tokens.round());
    };
    let n = fixed(n, 1);
    format!("{}{suffix}", n.strip_suffix(".0").unwrap_or(&n))
}
fn percent(n: Option<f64>) -> String {
    let Some(n) = n.filter(|n| n.is_finite()) else {
        return "n/a".into();
    };
    if n > 0. && n < 0.1 {
        return "<0.1%".into();
    }
    format!("{}%", fixed(n, usize::from(n < 10.)))
}
fn cell(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '\\' | '`' | '*' | '_' | '{' | '}' | '(' | ')' | '#' | '+' | '.' | '!' | '|' | '~' => {
                out.push('\\');
                out.push(c)
            }
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '[' => out.push_str("&#91;"),
            ']' => out.push_str("&#93;"),
            c if c.is_control() => write!(out, "\\u{:04x}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out
}
fn number(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_default()
}
fn document(r: &Value, id: &str) -> Result<Value> {
    let rows = |k: &str| r[k].as_array().map(Vec::as_slice).unwrap_or_default();
    let ext = rows("extensionDetails");
    let skills = rows("skillDetails");
    if [
        ("extensionDetailsTotal", ext.len()),
        ("skillDetailsTotal", skills.len()),
    ]
    .into_iter()
    .any(|(k, n)| r.get(k).is_some_and(|v| v.as_f64() != Some(n as f64)))
    {
        return Err("A full context report requires every extension and skill detail row.".into());
    }
    let window = r["contextWindow"].as_f64();
    let used = format_tokens(number(r, "usedTokens"));
    let estimate = r["estimated"] == true;
    let mut lines = vec![
        format!(
            "Model: {}  ",
            cell(r["modelLabel"].as_str().unwrap_or("unknown"))
        ),
        format!(
            "Used: {used} / {} ({}){}  ",
            window
                .map(format_tokens)
                .unwrap_or_else(|| "unknown".into()),
            percent(r["usagePercent"].as_f64()),
            if estimate { " estimated" } else { "" }
        ),
    ];
    let categories = [
        ("systemPrompt", "System Prompt"),
        ("systemTools", "System Tools"),
        ("extensions", "Extensions"),
        ("contextFiles", "Context Files"),
        ("skills", "Skills"),
        ("memory", "Memory"),
        ("messages", "Messages"),
        ("other", "Other"),
        ("available", "Free Space"),
    ];
    for chunk in categories.chunks(3) {
        let line = chunk
            .iter()
            .map(|(key, label)| {
                let n = number(&r["breakdown"], key);
                format!(
                    "{label}: {} ({})",
                    format_tokens(n),
                    percent(window.filter(|w| *w != 0.).map(|w| n / w * 100.))
                )
            })
            .collect::<Vec<_>>()
            .join(" · ");
        lines.push(format!("{line}  "));
    }
    let count = |key| felan_json::number_to_string(number(r, key));
    lines.push(format!(
        "Tools: {} system · {} extension · Context files: {} · Skills: {}  ",
        count("systemToolCount"),
        count("extensionToolCount"),
        count("contextFileCount"),
        count("skillCount")
    ));
    let memory = ["summary", "index", "schema", "recalls"]
        .map(|key| format!("{key} {}", format_tokens(number(&r["memory"], key))))
        .join(" · ");
    lines.push(format!("Memory: {memory}  "));
    lines.push(
        if estimate {
            "Token estimates, not provider billing measurements."
        } else {
            "Reported token values."
        }
        .into(),
    );
    lines.push(String::new());
    lines.push(format!("**Extensions ({})**", ext.len()));
    lines.extend(ext.iter().map(|row| {
        format!(
            "- {} · {} tools · {} tokens",
            cell(s(row, "label")),
            felan_json::number_to_string(number(row, "toolCount")),
            format_tokens(number(row, "tokens"))
        )
    }));
    lines.push(String::new());
    lines.push(format!("**Skills ({})**", skills.len()));
    lines.extend(skills.iter().map(|row| {
        format!(
            "- {} · {} tokens{}",
            cell(s(row, "label")),
            format_tokens(number(row, "tokens")),
            if row["promptVisible"] == true {
                ""
            } else {
                " · not included in prompt"
            }
        )
    }));
    let doc = json!({
        "id": id, "kind": "document", "revision": 1,
        "hint": {"id":"felan.context-report", "version":"1"},
        "title": "Context usage", "markdown": lines.join("\n"),
        "fallback": "Full context usage report with token estimates and all available detail rows.",
        "actions": [{"id":"close", "label":"Close report", "target":"element", "outcome":"cancel"}]
    });
    if felan_json::to_string(&doc).len() > 256 * 1024 {
        return Err(
            "Context report exceeds the UI document byte limit; no report content was omitted."
                .into(),
        );
    }
    Ok(doc)
}

pub(super) async fn show(
    ui: &dyn ExtensionUi,
    report: &Value,
    sequence: u64,
    signal: &CancellationToken,
) -> Result<()> {
    if signal.is_cancelled() {
        return Err("This operation was aborted".into());
    }
    let id = format!("context-report-{sequence}");
    let doc = document(report, &id)?;
    let requested = CancellationToken::new();
    let completed = CancellationToken::new();
    let presented = Arc::new(AtomicBool::new(false));
    let _finish = completed.clone().drop_guard();
    let options = PresentOptions {
        signal: Some(signal.clone()),
        on_action: Some(Arc::new({
            let requested = requested.clone();
            let presented = presented.clone();
            move |a, _| {
                let valid = a.element_id == id
                    && a.revision == 1
                    && a.action_id == "close"
                    && matches!(a.outcome, UiActionRequestOutcome::Cancel)
                    && a.item_id.is_none()
                    && a.values.is_empty();
                let wait = presented.load(Ordering::Acquire);
                let completed = completed.clone();
                let requested = requested.clone();
                Box::pin(async move {
                    if !valid {
                        return Err("Invalid context report action.".into());
                    }
                    requested.cancel();
                    if wait {
                        completed.cancelled().await
                    }
                    Ok(())
                })
            }
        })),
    };
    let handle = ui.present_wire(doc, options).await?;
    presented.store(true, Ordering::Release);
    tokio::select! { _=signal.cancelled()=>{}, _=requested.cancelled()=>{} }
    handle.close().await
}
#[cfg(test)]
#[path = "ui_tests.rs"]
mod tests;
