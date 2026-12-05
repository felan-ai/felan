use super::{history::History, ui::format_tokens};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub(super) fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
pub(super) fn tokens(text: &str) -> usize {
    text.encode_utf16().count().div_ceil(4)
}
fn section<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let Some(index) = text.find(start) else {
        return "";
    };
    let rest = &text[index..];
    rest.find(end).map_or(rest, |i| &rest[..i + end.len()])
}
fn project(prompt: &str) -> &str {
    if prompt.contains("<project_context>") {
        return section(prompt, "<project_context>", "</project_context>");
    }
    let Some(i) = prompt.find("# Project Context") else {
        return "";
    };
    let rest = &prompt[i..];
    &rest[..["\n<available_skills>", "\nCurrent date:"]
        .iter()
        .filter_map(|s| rest.find(s))
        .min()
        .unwrap_or(rest.len())]
}
fn skill_text(skill: &Value) -> String {
    let xml = |k| {
        s(skill, k)
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    };
    format!(
        "\n\nThe following skills provide specialized instructions for specific tasks.\nUse the read tool to load a skill's file when the task matches its description.\nResolve relative paths against the skill's directory (parent of SKILL.md). Use absolute paths in tool calls.\n\n<available_skills>\n  <skill>\n    <name>{}</name>\n    <description>{}</description>\n    <location>{}</location>\n  </skill>\n</available_skills>",
        xml("name"),
        xml("description"),
        xml("filePath")
    )
}
fn source_label(info: &Value) -> String {
    let source = s(info, "source");
    let path = s(info, "path");
    let inline = |s: &str| {
        s.strip_prefix("<inline:")
            .and_then(|v| v.strip_suffix('>'))
            .map(str::to_string)
    };
    if source == "builtin" {
        return "Built-in".into();
    }
    if source == "sdk" {
        return "SDK".into();
    }
    if let Some(name) = inline(path) {
        return name;
    }
    static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.[cm]?[tj]s$").unwrap());
    static INDEX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"/(?:src/)?index\.[cm]?[tj]s$").unwrap());
    static PACKAGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|/)packages/([^/]+)").unwrap());
    static EXTENSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|/)extensions/([^/]+)").unwrap());
    fn basename(s: &str) -> &str {
        s.rsplit('/').find(|x| !x.is_empty()).unwrap_or(s)
    }
    let compact = |s: &str| {
        let v = s.replace('\\', "/");
        inline(&v)
            .or_else(|| {
                v.strip_prefix('<')
                    .and_then(|s| s.strip_suffix('>'))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| {
                let reduced = SCRIPT.replace(basename(&v), "");
                if reduced.is_empty() {
                    s.to_owned()
                } else {
                    reduced.into_owned()
                }
            })
    };
    if !source.is_empty() && source != "local" {
        return compact(source);
    }
    let norm = info["baseDir"].as_str().unwrap_or(path).replace('\\', "/");
    if let Some(c) = PACKAGE.captures(&norm) {
        return c[1].into();
    }
    if let Some(c) = EXTENSION.captures(&norm) {
        return SCRIPT.replace(&c[1], "").into_owned();
    }
    let no_index = INDEX.replace(&norm, "");
    let no_script = SCRIPT.replace(&no_index, "");
    let name = basename(&no_script);
    if name.is_empty() {
        compact(path)
    } else {
        name.into()
    }
}
#[derive(Default)]
pub(super) struct Inputs<'a> {
    pub prompt: &'a str,
    pub files: Option<usize>,
    pub skills: Option<&'a [Value]>,
    pub commands: &'a [Value],
    pub project_instructions: Option<&'a str>,
    pub tools: &'a [Value],
    pub model: Option<(&'a str, f64)>,
    pub window: Option<f64>,
}
pub(super) fn collect(input: Inputs<'_>, h: History) -> Value {
    let project = project(input.prompt);
    let skills = section(input.prompt, "<available_skills>", "</available_skills>");
    let visible = !skills.is_empty();
    static HEADING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<project_instructions(?-u:\b)").unwrap());
    let files = input.files.unwrap_or_else(|| {
        project
            .split('\n')
            .filter(|l| l.starts_with("## "))
            .count()
            .max(HEADING.find_iter(project).count())
    }) + usize::from(input.project_instructions.is_some());
    let skill_details = if let Some(skills) = input.skills {
        skills
            .iter()
            .map(|skill| {
                let show = visible && skill["disableModelInvocation"] != true;
                let count = if show { tokens(&skill_text(skill)) } else { 0 };
                json!({"label": skill["name"], "tokens": count, "promptVisible": show})
            })
            .collect::<Vec<_>>()
    } else {
        input.commands.iter().filter(|c| c["source"] == "skill").map(|c| {
            let name = s(c,"name");
            let count = if visible { tokens(&format!("{}\n{}", name, s(c,"description"))) } else { 0 };
            json!({"label": name.strip_prefix("skill:").unwrap_or(name), "tokens": count, "promptVisible": visible})
        }).collect()
    };
    let mut extension_details = IndexMap::<String, (usize, usize)>::new();
    let mut builtin = 0;
    let mut builtin_count = 0;
    let mut extensions = 0;
    for tool in input.tools {
        let info = &tool["sourceInfo"];
        let path = s(info, "path");
        let n = tokens(&felan_json::to_string_pretty(
            &json!({"name":tool["name"],"description":tool["description"],"parameters":tool["parameters"]}),
        ));
        if info["source"] == "builtin"
            || path.starts_with("<builtin:")
            || path == "<inline:@felan-ai/agent-core/runtime-tools>"
        {
            builtin_count += 1;
            builtin += n;
        } else {
            let entry = extension_details.entry(source_label(info)).or_default();
            entry.0 += 1;
            entry.1 += n;
            extensions += n;
        }
    }
    let mut details: Vec<_> = extension_details.into_iter().collect();
    let collator = icu_collator::Collator::try_new(Default::default(), Default::default())
        .expect("built-in ICU collation data");
    details.sort_by(|(a, (_, x)), (b, (_, y))| y.cmp(x).then_with(|| collator.compare(a, b)));
    let details: Vec<_> = details
        .into_iter()
        .map(|(label, (count, n))| json!({"label":label,"toolCount":count,"tokens":n}))
        .collect();
    let sys = tokens(input.prompt).saturating_sub(tokens(project) + tokens(skills));
    let context = tokens(project) + tokens(input.project_instructions.unwrap_or_default());
    let used =
        sys + builtin + extensions + context + tokens(skills) + h.memory() + h.messages + h.other;
    let window = input.window.or_else(|| input.model.map(|(_, w)| w));
    let label = input.model.map(|(name, w)| {
        format!(
            "{name} ({})",
            if w != 0. {
                format!("{} context", format_tokens(w))
            } else {
                "unknown context".into()
            }
        )
    });
    json!({
        "breakdown": {
            "systemPrompt": sys, "systemTools": builtin, "extensions": extensions,
            "contextFiles": context, "skills": tokens(skills), "memory": h.memory(),
            "messages": h.messages, "other": h.other, "available": window.map_or(0., |w| (w-used as f64).max(0.))
        },
        "usedTokens": used, "contextWindow": window, "usagePercent": window.filter(|w| *w>0.).map(|w| used as f64 / w * 100.),
        "estimated": true, "systemToolCount": builtin_count, "extensionToolCount": input.tools.len()-builtin_count,
        "contextFileCount": files, "skillCount": skill_details.len(),
        "memory": {"summary": h.summary, "index": h.index, "schema": h.schema, "recalls": h.recalls},
        "extensionDetails": details, "skillDetails": skill_details, "modelLabel": label
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_reports() {
        let rows = felan_json::parse(include_str!("../tests/reports.json")).unwrap();
        for row in rows.as_array().unwrap() {
            let d = &row["data"];
            let options = &d["options"];
            let entries = d["entries"].as_array().unwrap();
            let messages = entries
                .iter()
                .flat_map(|e| e["messages"].as_array().unwrap().iter().cloned())
                .collect::<Vec<_>>();
            let h = History::project(
                &messages,
                entries.iter().map(|e| {
                    (
                        &e["sourceEntry"],
                        e["messages"].as_array().unwrap().as_slice(),
                    )
                }),
            );
            let model = d.get("model").map(|m| {
                let name = if s(m, "name").is_empty() {
                    s(m, "id")
                } else {
                    s(m, "name")
                };
                (name, m["contextWindow"].as_f64().unwrap())
            });
            let report = collect(
                Inputs {
                    prompt: s(d, "prompt"),
                    files: options["contextFiles"].as_array().map(Vec::len),
                    skills: options["skills"].as_array().map(Vec::as_slice),
                    commands: d["commands"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default(),
                    project_instructions: d["project"].as_str(),
                    tools: d["tools"].as_array().unwrap(),
                    model,
                    window: d["usage"]["contextWindow"].as_f64(),
                },
                h,
            );
            assert_eq!(
                felan_json::to_string(&report),
                felan_json::to_string(&row["report"]),
                "{}",
                d["name"]
            );
        }
    }
}
