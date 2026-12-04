use std::collections::BTreeMap;

use felan_tui_mermaid::{DEFAULT_THEME, render, source_box, string_width, to_ansi};
use serde::Serialize;
use serde_json::Value;

const RECORDING: &str = include_str!("../cases/recorded.jsonl");

fn json(s: &str) -> Value {
    felan_json::parse(s).expect("valid recording")
}

fn bytes(value: &impl Serialize) -> String {
    let mut value = serde_json::to_value(value).expect("serializable art");
    felan_json::order_keys(&mut value);
    felan_json::to_string(&value)
}

#[test]
fn recorded_widths() {
    let metadata = json(RECORDING.lines().next().expect("recording metadata"));
    let rows = metadata["measuredWidths"].as_array().expect("widths");
    let mut different_core = 0;
    for row in rows {
        let text = row["text"].as_str().expect("width input");
        let expected = row["width"].as_u64().expect("width output") as usize;
        assert_eq!(string_width(text), expected, "width of {text:?}");
        let core: usize = felan_tui_core::utils::get_grapheme_segmenter(text)
            .map(felan_tui_core::utils::grapheme_width)
            .sum();
        different_core += usize::from(core != expected);
        if core != expected {
            println!("felan-tui-core width differs for {text:?}: {core} != {expected}");
        }
    }
    println!(
        "{}/{} widths match; felan-tui-core differs in {different_core}",
        rows.len(),
        rows.len()
    );
}

#[test]
fn recorded_source_boxes() {
    let metadata = json(RECORDING.lines().next().expect("recording metadata"));
    let rows = metadata["boxes"].as_array().expect("source boxes");
    for (i, row) in rows.iter().enumerate() {
        let source = row["source"].as_str().expect("source");
        let width = row["width"].as_u64().map(|w| w as usize);
        assert_eq!(
            bytes(&source_box(source, width)),
            bytes(&row["art"]),
            "source box {}",
            i + 1
        );
    }
    println!("{}/{} source boxes match", rows.len(), rows.len());
}

#[test]
fn recorded_render_and_ansi() {
    let mut counts = BTreeMap::<String, [usize; 3]>::new();
    let mut failures = Vec::new();
    for line in RECORDING.lines().skip(1) {
        let row = json(line);
        let Some(expected_art) = row.get("art") else {
            continue;
        };
        let kind = row["kind"].as_str().unwrap_or("unknown");
        let count = counts.entry(kind.to_owned()).or_default();
        count[0] += 1;
        let name = row["name"].as_str().expect("case name");
        let actual_art = render(row["source"].as_str().expect("source"));
        let actual_ansi = actual_art.as_ref().map(|art| to_ansi(art, DEFAULT_THEME));
        for (part, actual, expected, matches) in [
            ("render", bytes(&actual_art), bytes(expected_art), 1),
            ("ANSI", bytes(&actual_ansi), bytes(&row["ansi"]), 2),
        ] {
            if actual == expected {
                count[matches] += 1;
            } else {
                failures.push(format!("{name} {part}: {}", first_diff(&actual, &expected)));
            }
        }
    }
    for (kind, [total, render, ansi]) in counts {
        println!("{kind:>9}: render {render}/{total}, ANSI {ansi}/{total}");
    }
    assert!(
        failures.is_empty(),
        "{}\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn first_diff(actual: &str, expected: &str) -> String {
    let common = actual
        .chars()
        .zip(expected.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    let actual: String = actual[common..].chars().take(100).collect();
    let expected: String = expected[common..].chars().take(100).collect();
    format!("byte {common}, Rust {actual:?}, Node {expected:?}")
}

/// The transformer is driven by the Rust Markdown lexer. Its blocks must be the tokens the original's
/// parser produced for the same document, or the two would rewrite different blocks.
#[test]
fn recorded_tokens_match_the_markdown_lexer() {
    let mut total = 0;
    let mut failures = Vec::new();
    for line in RECORDING.lines().skip(1) {
        let row = json(line);
        let name = row["name"].as_str().expect("case name");
        let markdown = row["markdown"].as_str().map_or_else(
            || {
                format!(
                    "```mermaid\n{}\n```\n",
                    row["source"].as_str().expect("source")
                )
            },
            str::to_owned,
        );
        let expected = row["tokens"]
            .as_array()
            .expect("top-level Marked tokens")
            .iter()
            .map(|token| {
                (
                    token["raw"].as_str().expect("raw token").to_owned(),
                    token["source"].as_str().map(|source| {
                        (token["lang"].as_str().map(str::to_owned), source.to_owned())
                    }),
                )
            })
            .collect::<Vec<_>>();
        let actual = felan_tui_markdown::top_level_blocks(&markdown)
            .into_iter()
            .map(|block| (block.raw, block.code))
            .collect::<Vec<_>>();
        total += 1;
        if actual != expected && failures.len() < 20 {
            failures.push(format!("{name}: {actual:?} is not {expected:?}"));
        }
    }
    println!("lexer tokens: {}/{total}", total - failures.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn recorded_transformer() {
    use felan_tui_mermaid::{
        AnsiTheme, Context, MarkdownTheme, MarkdownToken, MessageType, Mode, Transformer,
    };

    let metadata = json(RECORDING.lines().next().expect("recording metadata"));
    let opts = metadata["options"].as_array().expect("transform options");
    let mut counts = BTreeMap::<String, [usize; 2]>::new();
    let mut failures = Vec::new();
    for line in RECORDING.lines().skip(1) {
        let row = json(line);
        let name = row["name"].as_str().expect("case name");
        let kind = row["kind"].as_str().unwrap_or("unknown");
        let count = counts.entry(kind.to_owned()).or_default();
        let tokens = row["tokens"].as_array().expect("top-level Marked tokens");
        let markdown = row["markdown"].as_str().map_or_else(
            || {
                format!(
                    "```mermaid\n{}\n```\n",
                    row["source"].as_str().expect("source")
                )
            },
            str::to_owned,
        );
        let mut transformer = Transformer::default();
        for (i, option) in opts.iter().enumerate() {
            let width = option["availableWidth"].as_u64().expect("width") as usize;
            let mode = match option["mode"].as_str().expect("mode") {
                "off" => Mode::Off,
                "final" => Mode::Final,
                "streaming" => Mode::Streaming,
                mode => panic!("unknown mode {mode}"),
            };
            let streaming = option["isStreaming"].as_bool().expect("streaming");
            let message_type = match row["messageType"].as_str().unwrap_or("assistant") {
                "user" => MessageType::User,
                "assistant" => MessageType::Assistant,
                "summary" => MessageType::Summary,
                _ => MessageType::Other,
            };
            let theme_name = option["name"].as_str().expect("theme name");
            let truecolor = option["trueColor"].as_bool().expect("color mode");
            let colors = &metadata["themes"][format!("{theme_name}/{truecolor}")];
            let theme = Some(MarkdownTheme {
                ansi: AnsiTheme {
                    border: colors["border"].as_str(),
                    text: colors["text"].as_str(),
                    edge: colors["edge"].as_str(),
                    edge_label: colors["edgeLabel"].as_str(),
                    title: colors["title"].as_str(),
                    none: None,
                },
                warning_prefix: colors["warnPrefix"].as_str().expect("warning style"),
                warning_suffix: colors["warnSuffix"].as_str().expect("warning style"),
                hyperlinks: colors["hyperlinks"]
                    .as_bool()
                    .expect("hyperlink capability"),
            });
            let tokens = tokens.iter().map(|token| {
                let raw = token["raw"].as_str().expect("raw token");
                token["source"]
                    .as_str()
                    .map_or(MarkdownToken::Other(raw), |source| MarkdownToken::Code {
                        raw,
                        lang: token["lang"].as_str(),
                        source,
                    })
            });
            let context = Context {
                mode,
                message_type,
                streaming,
                width,
                theme,
            };
            let actual = transformer.transform(&markdown, tokens, context);
            let answer = row["transforms"][i].as_u64().expect("transform index") as usize;
            let expected = row["pool"][answer].as_str().expect("transform result");
            count[0] += 1;
            if actual == expected {
                count[1] += 1;
            } else if failures.len() < 30 {
                failures.push(format!(
                    "{name} option {i}: {}",
                    first_diff(&actual, expected)
                ));
            }
        }
    }
    for (kind, [total, passed]) in counts {
        println!("{kind:>9}: transformer {passed}/{total}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn benchmark_30_node_flowchart() {
    let row = RECORDING
        .lines()
        .skip(1)
        .map(json)
        .find(|row| row["name"] == "flowchart/bench30")
        .expect("30-node flowchart");
    let source = row["source"].as_str().expect("diagram source");
    let samples = if cfg!(debug_assertions) { 1 } else { 200 };
    let start = std::time::Instant::now();
    for _ in 0..samples {
        assert!(std::hint::black_box(render(std::hint::black_box(source))).is_some());
    }
    println!(
        "30-node flowchart: {:?} per render across {samples} renders",
        start.elapsed() / samples
    );
}
