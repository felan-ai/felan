use std::{collections::HashMap, rc::Rc};

use felan_tui_core::Component;
use felan_tui_markdown::{
    DefaultTextStyle, Markdown, MarkdownOptions, MarkdownTheme, StreamingMarkdown, Style,
    render_latex,
};
use serde_json::Value;

fn sgr(open: impl ToString, close: u8) -> Style {
    let open = open.to_string();
    Rc::new(move |text| format!("\x1b[{open}m{text}\x1b[{close}m"))
}

fn fg(n: u8) -> Style {
    sgr(format!("38;5;{n}"), 39)
}

fn theme(highlighted: bool) -> Rc<MarkdownTheme> {
    let mut theme = MarkdownTheme {
        heading: fg(20),
        link: fg(21),
        link_url: fg(22),
        code: fg(23),
        code_block: fg(24),
        code_block_border: fg(25),
        quote: fg(26),
        quote_border: fg(27),
        hr: fg(28),
        list_bullet: fg(29),
        bold: sgr(1, 22),
        italic: sgr(3, 23),
        strikethrough: sgr(9, 29),
        underline: sgr(4, 24),
        highlight_code: None,
        code_block_indent: None,
    };
    if highlighted {
        theme.highlight_code = Some(Rc::new(|text, lang| {
            text.split('\n')
                .map(|line| format!("\x1b[38;5;32m{}:{line}\x1b[39m", lang.unwrap_or("?")))
                .collect()
        }));
        theme.code_block_indent = Some("> ".into());
    }
    Rc::new(theme)
}

fn default_style() -> DefaultTextStyle {
    DefaultTextStyle {
        color: Some(fg(30)),
        bg_color: Some(sgr("48;5;31", 49)),
        bold: true,
        italic: true,
        strikethrough: true,
        underline: true,
    }
}

fn recording(source: &str) -> impl Iterator<Item = Value> {
    source
        .lines()
        .map(|line| felan_json::parse(line).expect("Valid reference case"))
}

fn text<'a>(case: &'a Value, key: &str) -> &'a str {
    case[key].as_str().expect("Reference text field")
}
fn integer(case: &Value, key: &str) -> usize {
    case[key].as_u64().unwrap_or_default() as usize
}
fn flag(case: &Value, key: &str) -> bool {
    case[key].as_bool().unwrap_or_default()
}

#[derive(Default)]
struct Report {
    checked: usize,
    failures: usize,
}

impl Report {
    fn compared(&mut self, equal: bool, diff: impl FnOnce() -> String) {
        self.checked += 1;
        if !equal {
            self.failures += 1;
            if self.failures <= 8 || std::env::var_os("FELAN_TUI_MARKDOWN_DIFFS").is_some() {
                eprintln!("{}", diff());
            }
        }
    }

    fn finish(self, name: &str) {
        eprintln!(
            "{name}: {}/{} cases match",
            self.checked - self.failures,
            self.checked
        );
        assert_eq!(self.failures, 0, "{name} recordings differ");
    }
}

#[test]
fn markdown_recordings() {
    let mut report = Report::default();
    let mut streams = HashMap::new();
    let mut direct = HashMap::new();
    let ordinary_theme = theme(false);
    let highlight_theme = theme(true);
    for case in recording(include_str!("../cases/markdown.jsonl")) {
        let source = text(&case, "text");
        let width = integer(&case, "width");
        let padding_x = integer(&case, "paddingX");
        let padding_y = integer(&case, "paddingY");
        let styled = flag(&case, "defaultStyle");
        let rendered = if let Some(stream) = case["stream"].as_str() {
            let component = streams.entry(stream.to_string()).or_insert_with(|| {
                StreamingMarkdown::new(
                    "",
                    padding_x,
                    ordinary_theme.clone(),
                    MarkdownOptions::default(),
                )
            });
            component.set_text(source);
            component.render(width)
        } else if let Some(group) = case["direct"].as_str() {
            let component = direct.entry(group.to_string()).or_insert_with(|| {
                Markdown::new(
                    "",
                    padding_x,
                    padding_y,
                    ordinary_theme.clone(),
                    None,
                    MarkdownOptions::default(),
                )
            });
            component.set_text(source);
            component.render(width)
        } else {
            let theme = if flag(&case, "highlighted") {
                &highlight_theme
            } else {
                &ordinary_theme
            };
            let options = MarkdownOptions {
                preserve_ordered_list_markers: flag(&case, "preserve"),
                preserve_backslash_escapes: flag(&case, "preserve"),
                hyperlinks: flag(&case, "hyperlinks"),
                render_latex: !flag(&case, "noLatex"),
                transform: flag(&case, "transformed").then(|| {
                    Rc::new(|text: &str, width: usize| {
                        text.replace("{{width}}", &width.to_string())
                    }) as felan_tui_markdown::MarkdownTransform
                }),
            };
            Markdown::new(
                source,
                padding_x,
                padding_y,
                theme.clone(),
                styled.then(default_style),
                options,
            )
            .render(width)
        };
        let expected = case["lines"].as_array().expect("Recorded lines");
        let actual: Vec<_> = rendered.iter().map(|line| line.as_ref()).collect();
        let json = felan_json::to_string(&serde_json::json!(actual));
        let expected_json = felan_json::to_string(&case["lines"]);
        report.compared(json == expected_json, || {
            let first = actual.iter().zip(expected).position(|(a, e)| Some(*a) != e.as_str()).unwrap_or_else(|| actual.len().min(expected.len()));
            format!("{} width {width}, padding {padding_x}/{padding_y}, styled {styled}: row {} of {}/{}\n  expected {:?}\n  actual   {:?}", text(&case, "id"), first + 1, expected.len(), actual.len(), expected.get(first).and_then(Value::as_str), actual.get(first))
        });
    }
    report.finish("Markdown");
}

#[test]
fn latex_recordings() {
    let mut report = Report::default();
    for case in recording(include_str!("../cases/latex.jsonl")) {
        let source = text(&case, "source");
        let display = flag(&case, "display");
        let actual = render_latex(source, display);
        let expected = case["result"].as_str();
        let json = felan_json::to_string(&serde_json::json!(actual));
        report.compared(json == felan_json::to_string(&case["result"]), || {
            format!(
                "{} display {display} source {source:?}: expected {expected:?}, got {actual:?}",
                text(&case, "id")
            )
        });
    }
    report.finish("LaTeX");
}

#[test]
fn lifecycle_recordings() {
    enum Widget {
        Markdown(Markdown),
        Stream(StreamingMarkdown),
    }
    let mut report = Report::default();
    let mut widgets = HashMap::new();
    for case in recording(include_str!("../cases/lifecycle.jsonl")) {
        let stream = flag(&case, "stream");
        let (widget, highlighted) = widgets.entry(stream).or_insert_with(|| {
            let calls = Rc::new(std::cell::Cell::new(0));
            let counter = calls.clone();
            let mut theme = theme(true).as_ref().clone();
            theme.code_block_indent = None;
            let highlight = theme
                .highlight_code
                .take()
                .expect("Fixture highlight callback");
            theme.highlight_code = Some(Rc::new(move |text, lang| {
                counter.set(counter.get() + 1);
                highlight(text, lang)
            }));
            let theme = Rc::new(theme);
            let source = text(&case, "initial");
            let options = MarkdownOptions::default();
            let widget = if stream {
                Widget::Stream(StreamingMarkdown::new(source, 0, theme, options))
            } else {
                Widget::Markdown(Markdown::new(source, 0, 0, theme, None, options))
            };
            (widget, calls)
        });
        let component: &mut dyn Component = match widget {
            Widget::Markdown(markdown) => {
                if let Some(source) = case["text"].as_str() {
                    markdown.set_text(source);
                }
                markdown
            }
            Widget::Stream(markdown) => {
                if let Some(source) = case["text"].as_str() {
                    markdown.set_text(source);
                }
                markdown
            }
        };
        if flag(&case, "invalidate") {
            component.invalidate();
        }
        let rendered = component.render(integer(&case, "width"));
        let json = felan_json::to_string(&serde_json::json!(
            rendered
                .iter()
                .map(|line| line.as_ref())
                .collect::<Vec<_>>()
        ));
        let expected = felan_json::to_string(&case["lines"]);
        let calls = integer(&case, "highlighted");
        report.compared(json == expected && highlighted.get() == calls, || {
            format!(
                "{}: expected {expected} and {calls} highlights, got {json} and {} highlights",
                text(&case, "id"),
                highlighted.get()
            )
        });
    }
    report.finish("Lifecycle");
}

#[test]
fn excessive_nesting_falls_back() {
    let text = format!("{} text", ">".repeat(240));
    let mut component = Markdown::new(
        text,
        0,
        0,
        Rc::new(MarkdownTheme::default()),
        None,
        MarkdownOptions::default(),
    );
    assert!(component.render(40).iter().any(|line| line.contains('>')));
    let math = format!("{}x{}", "{".repeat(240), "}".repeat(240));
    assert!(render_latex(&math, false).is_none());
}
