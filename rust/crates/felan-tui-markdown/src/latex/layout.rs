use std::sync::LazyLock;

use felan_tui_core::utils::visible_width;
use regex::Regex;

use crate::lexer::whitespace;

pub(super) const START: char = '\u{f0000}';
const END: char = '\u{f0001}';
pub(super) const PROTECTED: char = '\u{f0002}';

static MARKERS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x{f0000}([0-9]+)\x{f0001}").expect("Valid layout marker"));

pub(super) enum Node {
    Fraction {
        numerator: String,
        denominator: String,
    },
    Operator {
        operator: String,
        lower: Option<String>,
        upper: Option<String>,
    },
    Script {
        lower: Option<String>,
        upper: Option<String>,
    },
    Matrix {
        lines: Vec<String>,
        baseline: usize,
    },
}

pub(super) struct Layout {
    pub(super) lines: Vec<String>,
    pub(super) width: usize,
    pub(super) baseline: usize,
}

pub(super) fn marker(index: usize) -> String {
    format!("{START}{index}{END}")
}

pub(super) fn trailing_marker(text: &str) -> Option<usize> {
    let before = text.strip_suffix(END)?;
    let (_, digits) = before.rsplit_once(START)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

pub(super) fn render_layout(source: &str, nodes: &[Node], depth: usize) -> Option<Layout> {
    if depth >= 128 {
        return None;
    }
    let mut output = Vec::new();
    let mut first_baseline = 0;
    for source_line in source.split('\n') {
        let mut layouts = Vec::new();
        let mut position = 0;
        let mut previous_node: Option<&Node> = None;
        for m in MARKERS.captures_iter(source_line) {
            let Some(node) = m[1].parse::<usize>().ok().and_then(|i| nodes.get(i)) else {
                continue;
            };
            let span = m.get(0).expect("Match has a whole range");
            if span.start() > position {
                let sliced = &source_line[position..span.start()];
                let trimmed = if previous_node.is_some() {
                    sliced.trim_start_matches(whitespace)
                } else {
                    sliced
                }
                .trim_end_matches(whitespace);
                let leading = matches!(previous_node, Some(Node::Matrix { .. }))
                    && sliced.starts_with(whitespace);
                let trailing = matches!(node, Node::Matrix { .. }) && sliced.ends_with(whitespace);
                let text = if trimmed.is_empty() {
                    if leading || trailing {
                        " ".into()
                    } else {
                        String::new()
                    }
                } else {
                    format!(
                        "{}{trimmed}{}",
                        if leading { " " } else { "" },
                        if trailing { " " } else { "" }
                    )
                };
                layouts.push(single(text));
            }
            layouts.push(node_layout(node, nodes, depth + 1)?);
            position = span.end();
            previous_node = Some(node);
        }
        if position < source_line.len() {
            let sliced = &source_line[position..];
            let trimmed = if previous_node.is_some() {
                sliced.trim_start_matches(whitespace)
            } else {
                sliced
            };
            let text = if matches!(previous_node, Some(Node::Matrix { .. }))
                && sliced.starts_with(whitespace)
            {
                format!(" {trimmed}")
            } else {
                trimmed.to_string()
            };
            layouts.push(single(text));
        }
        let joined = join(&layouts);
        if output.is_empty() {
            first_baseline = joined.baseline;
        }
        output.extend(joined.lines);
    }
    Some(Layout {
        width: widest(&output),
        lines: output,
        baseline: first_baseline,
    })
}

fn node_layout(node: &Node, nodes: &[Node], depth: usize) -> Option<Layout> {
    Some(match node {
        Node::Fraction {
            numerator,
            denominator,
        } => {
            let num = render_layout(numerator, nodes, depth)?;
            let den = render_layout(denominator, nodes, depth)?;
            let w = num.width.max(den.width).max(1);
            let width = w + 2;
            let baseline = num.lines.len();
            let mut lines: Vec<_> = num.lines.iter().map(|l| pad(l, width, true)).collect();
            lines.push(format!(" {} ", "─".repeat(w)));
            lines.extend(den.lines.iter().map(|l| pad(l, width, true)));
            Layout {
                lines,
                width,
                baseline,
            }
        }
        Node::Operator {
            operator,
            lower,
            upper,
        } => {
            let width = [Some(operator), lower.as_ref(), upper.as_ref()]
                .into_iter()
                .flatten()
                .map(|s| visible_width(s))
                .max()
                .unwrap_or_default();
            let baseline = usize::from(upper.is_some());
            let lines = [upper.as_ref(), Some(operator), lower.as_ref()]
                .into_iter()
                .flatten()
                .map(|s| format!("{} ", pad(s, width, true)))
                .collect();
            Layout {
                lines,
                width: width + 1,
                baseline,
            }
        }
        Node::Script { lower, upper } => {
            let upper = if let Some(s) = upper {
                Some(render_layout(s, nodes, depth)?)
            } else {
                None
            };
            let lower = if let Some(s) = lower {
                Some(render_layout(s, nodes, depth)?)
            } else {
                None
            };
            let width = upper
                .as_ref()
                .map_or(0, |l| l.width)
                .max(lower.as_ref().map_or(0, |l| l.width));
            let mut lines: Vec<_> = upper
                .into_iter()
                .flat_map(|l| l.lines)
                .map(|s| pad(&s, width, false))
                .collect();
            let baseline = lines.len();
            lines.push(" ".repeat(width));
            lines.extend(
                lower
                    .into_iter()
                    .flat_map(|l| l.lines)
                    .map(|s| pad(&s, width, false)),
            );
            Layout {
                lines,
                width,
                baseline,
            }
        }
        Node::Matrix { lines, baseline } => {
            let width = widest(lines);
            Layout {
                lines: lines.iter().map(|l| pad(l, width, false)).collect(),
                width,
                baseline: *baseline,
            }
        }
    })
}

fn single(text: String) -> Layout {
    Layout {
        width: visible_width(&text),
        lines: vec![text],
        baseline: 0,
    }
}

fn widest(lines: &[String]) -> usize {
    lines
        .iter()
        .map(|s| visible_width(s))
        .max()
        .unwrap_or_default()
}

fn pad(line: &str, width: usize, centered: bool) -> String {
    let padding = width.saturating_sub(visible_width(line));
    let left = if centered { padding / 2 } else { 0 };
    format!("{}{line}{}", " ".repeat(left), " ".repeat(padding - left))
}

fn join(layouts: &[Layout]) -> Layout {
    let baseline = layouts.iter().map(|l| l.baseline).max().unwrap_or_default();
    let below = layouts
        .iter()
        .map(|l| l.lines.len() - l.baseline - 1)
        .max()
        .unwrap_or_default();
    let width = layouts.iter().map(|l| l.width).sum();
    let lines = (0..=baseline + below)
        .map(|row| {
            let mut line = String::with_capacity(width);
            for layout in layouts {
                if let Some(s) = (row + layout.baseline)
                    .checked_sub(baseline)
                    .and_then(|r| layout.lines.get(r))
                {
                    line.push_str(s);
                    line.extend(std::iter::repeat_n(
                        ' ',
                        layout.width.saturating_sub(visible_width(s)),
                    ));
                } else {
                    line.extend(std::iter::repeat_n(' ', layout.width));
                }
            }
            line.truncate(line.trim_end_matches(whitespace).len());
            line
        })
        .collect();
    Layout {
        lines,
        width,
        baseline,
    }
}
