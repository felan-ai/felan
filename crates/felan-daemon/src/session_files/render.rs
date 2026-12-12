use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_engine::AgentSession;
use felan_session::Transcript;
use serde_json::{Value, json};
use std::io::{self, Write};

pub(super) fn html(mut writer: impl Write, engine: &AgentSession) -> io::Result<()> {
    let state = engine.state();
    let tools: Vec<_> = state
        .context
        .tools
        .iter()
        .map(|tool| {
            let d = tool.declaration();
            json!({"name":d.name,"description":d.description,"parameters":d.parameters})
        })
        .collect();
    let data = engine.read_transcript(|t| {
        felan_json::to_string(&json!({
            "header":t.header(), "entries":t.entries().collect::<Vec<_>>(), "leafId":t.leaf_id(),
            "systemPrompt":state.system_prompt(), "tools":tools
        }))
    });
    let css = match engine.settings()["theme"].as_str() {
        Some("dark") => include_str!("html/dark.css"),
        Some("light") => include_str!("html/light.css"),
        _ => include_str!("html/system.css"),
    };
    let (head, body) = include_str!("html/template.html")
        .split_once("{{CSS}}")
        .expect("HTML template without stylesheet slot");
    let (body, tail) = body
        .split_once("{{SESSION_DATA}}")
        .expect("HTML template without data slot");
    writer.write_all(head.as_bytes())?;
    writer.write_all(css.as_bytes())?;
    writer.write_all(body.as_bytes())?;
    writer.write_all(STANDARD.encode(data).as_bytes())?;
    writer.write_all(tail.as_bytes())
}

pub(super) fn jsonl(mut writer: impl Write, t: &Transcript) -> io::Result<()> {
    let now = time::OffsetDateTime::now_utc();
    let date = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    );
    let header = json!({"type":"session","version":felan_session::CURRENT_SESSION_VERSION,"id":t.session_id(),"timestamp":date,"cwd":t.cwd()});
    writeln!(writer, "{}", felan_json::to_string(&header))?;
    let mut parent = Value::Null;
    for row in t.get_branch(None) {
        let mut row = row.clone();
        row["parentId"] = parent;
        parent = row["id"].clone();
        writeln!(writer, "{}", felan_json::to_string(&row))?;
    }
    Ok(())
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn html_export_renders_mixed_usage() {
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/export-template.mjs");
    let output = std::process::Command::new("node")
        .arg(script)
        .arg("--check-usage")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
