use crate::{
    Art, Role,
    canvas::Canvas,
    graph::MAX_NODES,
    labels::{WRAP_WIDTH, clean_label, fit_label, src_lines, trim, whitespace},
    statements::frontmatter_end,
    string_width,
};

const SHAPES: [(&str, &str); 6] = [
    ("((", "))"),
    ("))", "(("),
    ("(-", "-)"),
    ("{{", "}}"),
    ("[", "]"),
    ("(", ")"),
];

#[derive(Default)]
struct Node {
    text: String,
    children: Vec<usize>,
}

pub(crate) fn render(src: &str) -> Option<Art> {
    let lines: Vec<_> = src_lines(src).collect();
    let mut lines = lines[frontmatter_end(&lines)..]
        .iter()
        .copied()
        .skip_while(|line| trim(line).is_empty());
    if trim(lines.next()?).to_lowercase() != "mindmap" {
        return None;
    }
    let mut nodes: Vec<Node> = Vec::new();
    let mut roots = Vec::new();
    let mut warnings = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for raw in lines {
        let raw = raw.split_once("%%").map_or(raw, |(before, _)| before);
        let body = trim(raw);
        if body.is_empty() || body.starts_with("::icon") || body.starts_with(":::") {
            continue;
        }
        let indent = raw.len() - raw.trim_start_matches(whitespace).len();
        let indent = raw[..indent].encode_utf16().count();
        let text = node_text(body);
        if text.is_empty() {
            warnings.push(format!("dropped, unreadable statement: \"{body}\""));
            continue;
        }
        let i = nodes.len();
        if i >= MAX_NODES {
            warnings.push(format!("diagram truncated: node cap ({MAX_NODES}) reached"));
            break;
        }
        let text = fit_label(&text, WRAP_WIDTH).into_owned();
        while stack.last().is_some_and(|&(level, _)| level >= indent) {
            stack.pop();
        }
        if let Some(&(_, parent)) = stack.last() {
            nodes[parent].children.push(i);
        } else {
            roots.push(i);
        }
        nodes.push(Node {
            text,
            children: Vec::new(),
        });
        stack.push((indent, i));
    }
    let mut rows = Vec::new();
    for i in roots {
        walk(&nodes, i, String::new(), "", &mut rows);
    }
    let w = rows
        .iter()
        .map(|(prefix, text)| string_width(prefix) + string_width(text))
        .max()?;
    let mut canvas = Canvas::new(w, rows.len());
    for (y, (prefix, text)) in rows.into_iter().enumerate() {
        canvas.text(&prefix, 0, y, Role::Edge);
        canvas.text(text, string_width(&prefix), y, Role::Text);
    }
    let mut art = canvas.into_art();
    art.warnings = warnings;
    Some(art)
}

fn node_text(body: &str) -> String {
    for (open, close) in SHAPES {
        if let Some((_, tail)) = body.split_once(open)
            && let Some(label) = tail.strip_suffix(close)
        {
            return clean_label(label);
        }
    }
    clean_label(body)
}

fn walk<'a>(
    nodes: &'a [Node],
    i: usize,
    prefix: String,
    child_prefix: &str,
    rows: &mut Vec<(String, &'a str)>,
) {
    let node = &nodes[i];
    rows.push((prefix, &node.text));
    for (j, &child) in node.children.iter().enumerate() {
        let last = j + 1 == node.children.len();
        let prefix = format!("{child_prefix}{}", if last { "└── " } else { "├── " });
        let child_prefix = format!("{child_prefix}{}", if last { "    " } else { "│   " });
        walk(nodes, child, prefix, &child_prefix, rows);
    }
}
