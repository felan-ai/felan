use std::{rc::Rc, sync::LazyLock};

use felan_tui_core::Lines;
use felan_tui_view::{client::powerline_presenter::PowerlineInputs, theme::Theme};
use regex::Regex;
use serde_json::Value;
use time::{Date, OffsetDateTime, PrimitiveDateTime, format_description::well_known::Rfc3339};

use crate::{fixed, items, text, whitespace};

use super::{
    Config, PowerlineFooter,
    symbols::{Symbols, symbols},
};

const VERSION_PREFIX: &str = "Felan ";

impl PowerlineFooter {
    pub fn update_for_trial(
        &mut self,
        revision: u64,
        config: &Config,
        inputs: Option<&PowerlineInputs>,
        theme: Rc<Theme>,
        now_ms: i64,
        extra_rows: Lines,
    ) {
        if self.revision == Some(revision) {
            return;
        }
        self.update(revision, config, inputs, theme, now_ms, extra_rows);
        if let Some(frame) = &mut self.frame {
            for version in frame
                .segments
                .iter_mut()
                .flatten()
                .filter(|s| s.name == "version")
            {
                version.text.insert_str(VERSION_PREFIX.len(), "RS ");
            }
        }
    }
}

#[derive(Debug)]
pub struct RenderedSegment {
    pub name: String,
    pub color_key: String,
    pub text: String,
    pub right: bool,
}

pub fn render_segments(
    config: &Config,
    inputs: &PowerlineInputs,
    now_ms: i64,
) -> Vec<Vec<RenderedSegment>> {
    let symbols = symbols(config.display.charset);
    config
        .lines
        .iter()
        .map(|line| {
            let mut output = Vec::new();
            for (name, options) in line {
                if options["enabled"] == false {
                    continue;
                }
                let segment = inputs.segments.iter().find(|segment| segment.name == *name);
                let right = options["align"] == "right";
                let mut add = |value: String, role: &str| {
                    if value.trim_matches(whitespace).is_empty() {
                        return;
                    }
                    let color = options["colorKey"]
                        .as_str()
                        .or_else(|| {
                            segment
                                .filter(|s| s.color_key != *name)
                                .map(|s| s.color_key.as_str())
                        })
                        .unwrap_or(role);
                    output.push(RenderedSegment {
                        name: name.clone(),
                        color_key: color.to_owned(),
                        text: value,
                        right,
                    });
                };
                if name == "status" {
                    let colors = [
                        "extensionStatus1",
                        "extensionStatus2",
                        "extensionStatus3",
                        "extensionStatus4",
                    ];
                    for (i, status) in inputs
                        .statuses
                        .iter()
                        .map(|s| plain(s))
                        .filter(|s| !s.is_empty())
                        .enumerate()
                    {
                        add(status, colors[i % colors.len()]);
                    }
                } else if let Some(segment) = segment {
                    let (s, color) =
                        format_segment(name, &segment.values, options, symbols, now_ms);
                    add(s, color);
                }
            }
            output
        })
        .collect()
}

fn plain(s: &str) -> String {
    static ANSI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\x1B(?:[@-Z\\-_]|\[[0-?]*[ -/]*[@-~])").expect("valid regex")
    });
    let s = ANSI.replace_all(s, "");
    let mut result = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if matches!(c, '\x00'..=' ' | '\x7f') {
            space = !result.is_empty();
        } else {
            if space {
                result.push(' ');
            }
            space = false;
            result.push(c);
        }
    }
    result.trim_matches(whitespace).to_owned()
}

fn tokens(n: f64) -> String {
    if n < 1000.0 {
        n.to_string()
    } else if n < 10_000.0 {
        format!("{}k", fixed(n / 1000.0, 1))
    } else if n < 1_000_000.0 {
        format!("{}k", (n / 1000.0).round())
    } else if n < 10_000_000.0 {
        format!("{}M", fixed(n / 1_000_000.0, 1))
    } else {
        format!("{}M", (n / 1_000_000.0).round())
    }
}

fn num(value: &Value) -> f64 {
    value.as_f64().unwrap_or_default()
}

fn format_segment<'a>(
    name: &'a str,
    value: &Value,
    options: &Value,
    symbols: &Symbols,
    now_ms: i64,
) -> (String, &'a str) {
    let s = match name {
        "directory" => directory(text(&value["cwd"]), text(&options["style"])),
        "git" => git(value, options, symbols),
        "model" => {
            let mut model = value["id"].as_str().unwrap_or("no-model").to_owned();
            if num(&value["providerCount"]) > 1.0 {
                model = format!("({}) {model}", text(&value["provider"]));
            }
            let thinking = text(&value["thinkingLevel"]);
            if value["reasoning"] == true && !thinking.is_empty() {
                model.push_str(&format!(" • {thinking}"));
            }
            plain(&model)
        }
        "session" => {
            let cost = format!("${}", fixed(num(&value["cost"]), 3));
            if options["type"] == "cost" {
                return (cost, name);
            }
            let token = format!(
                "{}{} {}{}",
                symbols.input,
                tokens(num(&value["input"])),
                symbols.output,
                tokens(num(&value["output"]))
            );
            match text(&options["type"]) {
                "both" => format!("{token} {cost}"),
                "breakdown" => format!(
                    "{token} R{} W{} {cost}",
                    tokens(num(&value["cacheRead"])),
                    tokens(num(&value["cacheWrite"]))
                ),
                _ => token,
            }
        }
        "savings" => {
            let result = &value["result"];
            if result.is_object() {
                let amount = num(&result["savedCostUsd"]);
                format!(
                    "Est. Savings({}d): {}{}${}",
                    num(&value["periodDays"]),
                    if result["hasUnpricedMeasurements"] == true {
                        "~"
                    } else {
                        ""
                    },
                    if amount < 0.0 { "-" } else { "" },
                    fixed(amount.abs(), 2)
                )
            } else if value["loading"] == true {
                "savings …".into()
            } else {
                String::new()
            }
        }
        "context" => return context(value, options, symbols),
        "subscription" => return subscription(value, options, now_ms),
        "version" => {
            let version = text(&value["version"]);
            if version.is_empty() {
                String::new()
            } else {
                format!("{VERSION_PREFIX}{}", plain(version))
            }
        }
        _ => String::new(),
    };
    (s, name)
}

fn directory(path: &str, style: &str) -> String {
    if style == "full" {
        return plain(path);
    }
    let normalized = path.replace('\\', "/");
    let mut parts = normalized.split('/').filter(|s| !s.is_empty()).peekable();
    if style == "basename" {
        return plain(parts.last().unwrap_or(path));
    }
    let mut out = String::new();
    if normalized.starts_with('/') {
        out.push('/');
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_some() {
            let c = part.chars().next().unwrap_or_default();
            out.push(if c.len_utf16() == 2 { '\u{fffd}' } else { c });
            out.push('/');
        } else {
            out.push_str(part);
        }
    }
    plain(&out)
}

fn prefixed(prefix: &str, value: &str) -> String {
    if prefix.is_empty() {
        value.to_owned()
    } else {
        format!("{prefix} {value}")
    }
}

fn git(git: &Value, options: &Value, s: &Symbols) -> String {
    let mut parts = Vec::new();
    let repo = text(&git["repoName"]);
    if options["showRepoName"] == true && !repo.is_empty() {
        parts.push(plain(repo));
    }
    let branch = plain(text(&git["branch"]));
    if !branch.is_empty() {
        parts.push(prefixed(s.branch, &branch));
    }
    let sha = text(&git["sha"]);
    if options["showSha"] == true && !sha.is_empty() {
        parts.push(prefixed(s.sha, &plain(sha)));
    }
    match git["dirty"].as_bool() {
        Some(true) if num(&git["changedFiles"]) > 0.0 => {
            parts.push(prefixed(s.dirty, &num(&git["changedFiles"]).to_string()))
        }
        Some(true) if !s.dirty.is_empty() => parts.push(s.dirty.into()),
        Some(false) if !s.clean.is_empty() => parts.push(s.clean.into()),
        _ => {}
    }
    let tag = text(&git["tag"]);
    if options["showTag"] == true && !tag.is_empty() {
        parts.push(prefixed(s.tag, &plain(tag)));
    }
    let elapsed = text(&git["timeSinceCommit"]);
    if options["showTimeSinceCommit"] == true && !elapsed.is_empty() {
        parts.push(
            prefixed(s.clock, elapsed)
                .trim_matches(whitespace)
                .to_owned(),
        );
    }
    let stash = num(&git["stashCount"]);
    if stash != 0.0 {
        parts.push(format!("{} {stash}", s.stash));
    }
    if options["showUpstream"] == true {
        let upstream = &git["upstream"];
        let name = text(&upstream["name"]);
        if !name.is_empty() {
            parts.push(plain(name));
        }
        for (key, symbol) in [("ahead", s.ahead), ("behind", s.behind)] {
            let count = num(&upstream[key]);
            if count != 0.0 {
                parts.push(format!("{symbol}{count}"));
            }
        }
    }
    parts.join(" ")
}

fn context(usage: &Value, options: &Value, s: &Symbols) -> (String, &'static str) {
    let window = num(&usage["contextWindow"]);
    if window == 0.0 {
        return (String::new(), "context");
    }
    let percent = usage["percent"].as_f64();
    let percent_text = percent.map_or_else(|| "?".into(), |n| format!("{}%", fixed(n, 1)));
    let ratio = (percent.unwrap_or_default() / 100.0).clamp(0.0, 1.0);
    let width = options["width"].as_f64().unwrap_or(10.0);
    let used = format!(
        "{}/{}",
        usage["tokens"].as_f64().map_or_else(|| "?".into(), tokens),
        tokens(window)
    );
    let prefix = format!("ctx {percent_text}");
    let style = text(&options["displayStyle"]);
    let text = if options["showTokensOnly"] == true {
        format!("ctx {used}")
    } else if options["showPercentageOnly"] == true {
        prefix
    } else if style == "text" {
        format!("ctx {used} {percent_text}")
    } else {
        let blocks = matches!(style, "blocks" | "blocks-line") && s.blocks[0] == "█";
        let levels = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
        let exact = width * ratio;
        let filled = if blocks { exact.floor() } else { exact.round() };
        let partial = if blocks && exact.fract() > 0.0 && filled < width {
            levels[(exact.fract() * 8.0).ceil() as usize - 1]
        } else {
            ""
        };
        let [on, off] = if style == "dots" { s.dots } else { s.blocks };
        let empty = (width - filled - f64::from(!partial.is_empty())).max(0.0) as usize;
        let bar = format!(
            "{}{partial}{}",
            on.repeat(filled as usize),
            off.repeat(empty)
        );
        if style == "blocks-line" {
            bar
        } else {
            format!("{prefix} {bar}")
        }
    };
    let color = if percent
        .is_some_and(|p| p >= options["criticalThreshold"].as_f64().unwrap_or(90.0))
    {
        "critical"
    } else if percent.is_some_and(|p| p >= options["warningThreshold"].as_f64().unwrap_or(70.0)) {
        "warning"
    } else {
        "context"
    };
    (text, color)
}

fn subscription(value: &Value, options: &Value, now_ms: i64) -> (String, &'static str) {
    let provider = text(&value["provider"]);
    let label = match provider {
        "" => return (String::new(), "subscription"),
        "openai" => "ChatGPT",
        "codex" => "Codex",
        "xai" => "Grok",
        _ => "Claude",
    };
    let windows = items(&value["windows"]);
    let error = &value["error"];
    let code = text(&error["code"]);
    if value["loading"] == true && windows.is_empty() {
        return (format!("{label} …"), "subscription");
    }
    if code == "NO_CREDENTIALS" {
        return (format!("{label} no OAuth"), "warning");
    }
    if code == "COMPANION_UNAVAILABLE" {
        return ("ChatGPT usage: web only".into(), "warning");
    }
    if windows.is_empty() {
        if error.is_null() {
            return (String::new(), "subscription");
        }
        let status = num(&error["httpStatus"]);
        let detail = match code {
            "HTTP_ERROR" if status == 429.0 => "usage unavailable".into(),
            "HTTP_ERROR" if status != 0.0 => format!("HTTP {status}"),
            _ => "fetch failed".into(),
        };
        return (format!("{label} {detail}"), "warning");
    }
    let compact = matches!(provider, "openai" | "codex" | "xai");
    let mut parts = Vec::new();
    for window in windows {
        let label = text(&window["label"]);
        let mut part = if !compact && label.to_ascii_lowercase().starts_with("extra [") {
            label.to_owned()
        } else {
            let last = label.rsplit(' ').next().unwrap_or(label);
            let normalized = match last {
                "Day" => "24h",
                "Week" => "7d",
                other
                    if other.strip_suffix('h').is_some_and(|n| {
                        !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())
                    }) =>
                {
                    other
                }
                _ => label,
            };
            let used = num(&window["usedPercent"]);
            let percent = if compact { 100.0 - used } else { used };
            if options["showPercentage"] == false {
                normalized.to_owned()
            } else {
                format!("{normalized} {}%", percent.clamp(0.0, 100.0).round())
            }
        };
        let desc = text(&window["resetDescription"]);
        if options["showReset"] != false && desc != "__ACTIVE__" {
            let reset = reset_time(text(&window["resetAt"]), now_ms);
            if let Some(reset) = reset
                .as_deref()
                .or_else(|| (!desc.is_empty()).then_some(desc))
            {
                part.push_str(" | ");
                part.push_str(reset);
            }
        }
        if !part.is_empty() {
            parts.push(part);
        }
    }
    let windows = parts.join(" * ");
    let text = if options["showProviderName"] == false {
        windows
    } else if windows.is_empty() {
        label.into()
    } else {
        format!("{label} {windows}")
    };
    (
        plain(&text),
        if error.is_null() {
            "subscription"
        } else {
            "warning"
        },
    )
}

fn reset_time(s: &str, now_ms: i64) -> Option<String> {
    const DATE: &[time::format_description::FormatItem<'static>] =
        time::macros::format_description!("[year]-[month]-[day]");
    const LOCAL: &[time::format_description::FormatItem<'static>] =
        time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]");
    let date = OffsetDateTime::parse(s, &Rfc3339)
        .ok()
        .or_else(|| Date::parse(s, DATE).ok().map(|d| d.midnight().assume_utc()))
        .or_else(|| {
            PrimitiveDateTime::parse(s, LOCAL)
                .ok()
                .map(PrimitiveDateTime::assume_utc)
        })?;
    let minutes = (date.unix_timestamp_nanos() / 1_000_000 - i128::from(now_ms)).div_euclid(60_000);
    Some(match minutes {
        ..0 => "now".into(),
        0..60 => format!("{minutes}m"),
        60..1440 if minutes % 60 != 0 => format!("{}h{}m", minutes / 60, minutes % 60),
        60..1440 => format!("{}h", minutes / 60),
        _ if minutes / 60 % 24 != 0 => format!("{}d{}h", minutes / 1440, minutes / 60 % 24),
        _ => format!("{}d", minutes / 1440),
    })
}

#[cfg(test)]
mod tests {
    use felan_tui_core::{
        Component,
        colors::TerminalColorMode,
        utils::{strip_terminal_sequences, visible_width},
    };
    use felan_tui_view::{
        client::powerline_presenter::PowerlineSegment,
        theme::{ThemeOptions, default_client_theme},
    };
    use serde_json::json;

    use super::{super::Display, *};

    #[test]
    fn trial_version_segment_uses_the_same_fit_rules() {
        let config = Config::new(
            Display {
                padding: 0,
                ..Display::default()
            },
            &json!([{"segments": {"version": {}}}]),
        )
        .unwrap();
        let inputs = PowerlineInputs {
            segments: vec![PowerlineSegment {
                name: "version".into(),
                color_key: "version".into(),
                values: json!({"version": "0.42.0"}),
            }],
            statuses: vec![],
        };
        let theme = Rc::new(
            default_client_theme(ThemeOptions {
                mode: TerminalColorMode::TrueColor,
                attributes: false,
            })
            .unwrap(),
        );
        let mut standard = PowerlineFooter::default();
        standard.update(
            1,
            &config,
            Some(&inputs),
            theme.clone(),
            0,
            Lines::default(),
        );
        let mut trial = PowerlineFooter::default();
        trial.update_for_trial(1, &config, Some(&inputs), theme, 0, Lines::default());

        assert_eq!(
            strip_terminal_sequences(&standard.render(15)[0]),
            "Felan 0.42.0"
        );
        assert_eq!(
            strip_terminal_sequences(&trial.render(15)[0]),
            "Felan RS 0.42.0"
        );
        assert_eq!(
            strip_terminal_sequences(&standard.render(12)[0]),
            "Felan 0.42.0"
        );
        let trial_narrow = trial.render(12);
        assert_eq!(strip_terminal_sequences(&trial_narrow[0]), "Felan RS 0.…");
        assert_eq!(visible_width(&trial_narrow[0]), 12);
    }
}
