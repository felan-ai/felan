use crate::{array, string};
use felan_ext_ask_user::data::read_ask_user_form;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

fn re(pattern: &'static str) -> Regex {
    Regex::new(pattern).expect("fixed regular expression")
}
static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"[\x1b\x9b][\[\]()#;?]*(?:(?:(?:(?:;[-a-zA-Z0-9/#&.:=?%@~_]+)*|[a-zA-Z0-9]+(?:;[-a-zA-Z0-9/#&.:=?%@~_]*)*)?(?:\x07|\x1b\x5c|\x9c))|(?:(?:[0-9]{1,4}(?:;[0-9]{0,4})*)?[0-9A-PR-TZcf-nq-uy=><~]))",
    )
});
static QUOTE: LazyLock<Regex> = LazyLock::new(|| re(r"^(?: {0,3}> ?)+"));
static FENCE: LazyLock<Regex> = LazyLock::new(|| re(r"^ {0,3}(`{3,}|~{3,})(.*)$"));
static CODE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?: {4}|\t|diff --|index [a-f0-9]+\.\.[a-f0-9]+|@@|[+-]{3} |(?:new|deleted) file mode |(?:old|new) mode |\\ No newline at end of file)",
    )
});
static INLINE: LazyLock<Regex> = LazyLock::new(|| re(r"`+[^`\n]*`+"));
static SPACE: LazyLock<Regex> = LazyLock::new(|| re(r"[\p{Cc}\p{Cf}\s\x{feff}]+"));
pub fn excerpt(value: &str, limit: usize) -> String {
    let mut fence: Option<String> = None;
    let mut diff = false;
    let mut output = String::new();
    let mut output_units = 0;
    let clean = ANSI.replace_all(value, "");
    for raw in clean.split('\n') {
        let line = QUOTE.replace(raw.strip_suffix('\r').unwrap_or(raw), "");
        let marker = FENCE.captures(&line);
        if let Some(f) = &fence {
            if marker
                .as_ref()
                .is_some_and(|m| m[1].starts_with(f) && js_trim(&m[2]).is_empty())
            {
                fence = None;
            }
            continue;
        }
        if let Some(m) = marker {
            fence = Some(m[1].into());
            diff = false;
            continue;
        }
        if line.starts_with("diff --") || line.starts_with("@@") {
            diff = true;
        }
        if diff {
            if js_trim(&line).is_empty() {
                diff = false;
            }
            continue;
        }
        if CODE.is_match(&line)
            || line.chars().next().is_some_and(|c| c == '+' || c == '-')
                && line.chars().nth(1).is_some_and(|c| !js_space(c))
        {
            continue;
        }
        let inline = INLINE.replace_all(&line, "");
        let text = SPACE.replace_all(&inline, " ");
        let text = text.trim();
        if !text.is_empty() {
            if !output.is_empty() {
                output.push(' ');
                output_units += 1;
            }
            output.push_str(text);
            output_units += text.encode_utf16().count();
        }
        if output_units > limit {
            let mut truncated = utf16_prefix(&output, limit.saturating_sub(1))
                .trim_end()
                .to_owned();
            truncated.push('…');
            return truncated;
        }
    }
    output
}
pub fn utf16_prefix(value: &str, limit: usize) -> &str {
    let mut used = 0;
    for (i, c) in value.char_indices() {
        used += c.len_utf16();
        if used > limit {
            return &value[..i];
        }
    }
    value
}
pub fn raw_message_text(message: &Value) -> String {
    array(&message["content"])
        .iter()
        .filter(|p| p["type"] == "text")
        .map(|p| string(&p["text"]))
        .collect::<Vec<_>>()
        .join("\n")
}
pub fn message_text(message: &Value, limit: usize) -> String {
    excerpt(&raw_message_text(message), limit)
}
pub fn session_title(value: &str) -> String {
    let title = excerpt(value, 120);
    if title.is_empty() {
        "Untitled session".into()
    } else {
        title
    }
}
pub fn question_text(item: &Value) -> String {
    if item["authority"] == "local-console" {
        return "This question must be answered in Felan.".into();
    }
    let request = &item["request"];
    fn choices(options: &[Value]) -> String {
        options
            .iter()
            .take(20)
            .enumerate()
            .map(|(i, o)| {
                let t = excerpt(string(&o["title"]), 80);
                format!(
                    "{}. {}",
                    i + 1,
                    if t.is_empty() { "Unnamed choice" } else { &t }
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
    fn rest(count: usize) -> String {
        if count > 20 {
            format!(" {} more in Felan.", count - 20)
        } else {
            String::new()
        }
    }
    match string(&request["kind"]) {
        "select" => format!(
            "{} Choices: {}.{}",
            excerpt(string(&request["title"]), 240),
            choices(array(&request["choices"])),
            rest(array(&request["choices"]).len())
        )
        .trim()
        .into(),
        "confirm" => [
            excerpt(string(&request["title"]), 180),
            excerpt(string(&request["message"]), 240),
            "Choices: Yes or No.".into(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" "),
        "input" => {
            let t = excerpt(string(&request["title"]), 240);
            if t.is_empty() {
                "Text input requested.".into()
            } else {
                t
            }
        }
        "form" => {
            let Some(q) = read_ask_user_form(&request["form"]) else {
                return "This question must be answered in Felan.".into();
            };
            let questions = array(&q);
            let text = questions
                .iter()
                .map(|q| {
                    let options = array(&q["options"]);
                    format!(
                        "{}: {}{}{}{}",
                        excerpt(string(&q["header"]), 180),
                        excerpt(string(&q["question"]), 240),
                        if options.is_empty() {
                            String::new()
                        } else {
                            format!(" Choices: {}.", choices(options))
                        },
                        rest(options.len()),
                        if q["allowFreeform"] == true {
                            " Or give your own answer."
                        } else {
                            ""
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            format!(
                "{}{text}",
                if questions.len() > 1 {
                    format!("{} questions. ", questions.len())
                } else {
                    String::new()
                }
            )
        }
        _ => "This question must be answered in Felan.".into(),
    }
}
pub(crate) fn compare_ids(a: &str, b: &str) -> std::cmp::Ordering {
    static COLLATOR: LazyLock<icu_collator::CollatorBorrowed<'static>> = LazyLock::new(|| {
        icu_collator::Collator::try_new(Default::default(), Default::default())
            .expect("built-in ICU collation data")
    });
    COLLATOR.compare(a, b)
}

pub(crate) fn js_space(c: char) -> bool {
    c == '\u{feff}' || c.is_whitespace() && c != '\u{85}'
}
pub(crate) fn js_trim(value: &str) -> &str {
    value.trim_matches(js_space)
}
pub(crate) fn js_trim_end(value: &str) -> &str {
    value.trim_end_matches(js_space)
}
