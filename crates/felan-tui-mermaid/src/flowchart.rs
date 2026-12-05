use crate::{
    Art,
    graph::{
        Dir, Edge, Graph, Group, Head, LineKind, MAX_GROUP_DEPTH, MAX_GROUPS, Shape, render_graph,
    },
    labels::{clean_label, decode_html_entities, is_id_char, trim, words},
    statements::{first_word, parse_class_assign, parse_class_def, parse_href, split_top},
};

pub(crate) fn render(statements: &[&str]) -> Option<Art> {
    render_graph(parse_graph(statements)?)
}

fn parse_graph(statements: &[&str]) -> Option<Graph> {
    let mut graph = Graph::new(Dir::parse(
        words(statements.first()?).nth(1).unwrap_or_default(),
    ));
    let mut stack = Vec::new();
    let mut assignments = Vec::new();
    let mut links = Vec::new();
    for &statement in &statements[1..] {
        let word = first_word(statement);
        let rest = &statement[word.len()..];
        match word.to_ascii_lowercase().as_str() {
            "subgraph" => {
                if graph.groups.len() >= MAX_GROUPS || stack.len() >= MAX_GROUP_DEPTH {
                    graph.truncated = Some(format!(
                        "subgraph cap ({MAX_GROUPS} groups, depth {MAX_GROUP_DEPTH}) reached"
                    ));
                } else {
                    let (id, label) = subgraph_decl(trim(rest));
                    let i = graph.groups.len();
                    graph.groups.push(Group {
                        id: id.into(),
                        label,
                        parent: stack.last().copied(),
                    });
                    stack.push(i);
                    graph.cur_group = Some(i);
                    continue;
                }
            }
            "end" => {
                stack.pop();
                graph.cur_group = stack.last().copied();
                continue;
            }
            "classdef" => {
                if let Some((names, props)) = parse_class_def(rest) {
                    for name in names {
                        graph.class_defs.insert(name.into(), props.clone());
                    }
                }
                continue;
            }
            "class" => {
                assignments.extend(parse_class_assign(rest));
                continue;
            }
            "click" => {
                links.extend(parse_href(rest));
                continue;
            }
            "style" | "linkstyle" | "direction" => continue,
            _ => (),
        }
        if graph.truncated.is_none() {
            parse_statement(statement, &mut graph);
        }
        if graph.truncated.is_some() {
            break;
        }
    }
    graph.apply_classes(assignments);
    graph.apply_hrefs(links);
    (!graph.nodes.is_empty()).then_some(graph)
}

fn subgraph_decl(rest: &str) -> (&str, String) {
    if let Some((label, _)) = rest.strip_prefix('"').and_then(|s| s.split_once('"')) {
        return (label, decode_html_entities(label));
    }
    if let Some((id, label)) = rest.split_once('[') {
        let id = trim(id);
        let label = clean_label(label.trim_end_matches(']'));
        if !id.is_empty() && !label.is_empty() {
            return (id, label);
        }
    }
    (rest, rest.into())
}

fn parse_statement(statement: &str, graph: &mut Graph) {
    let Some((mut prev, mut rest)) = parse_group(statement, graph) else {
        graph.warn(|| format!("dropped, does not start with a node: \"{statement}\""));
        return;
    };
    while !skip_spaces(rest).is_empty() {
        let Some((link, tail)) = parse_link(rest) else {
            graph.warn(|| format!("dropped, expected a link: \"{}\"", skip_spaces(rest)));
            break;
        };
        let Some((target, tail)) = parse_group(tail, graph) else {
            graph.warn(|| format!("dropped, link has no target: \"{statement}\""));
            break;
        };
        let reversed = link.left == Head::Arrow && link.right != Head::Arrow;
        for &f in &prev {
            for &t in &target {
                let (from, to, head_from, head_to) = if reversed {
                    (t, f, link.right, Head::Arrow)
                } else {
                    (f, t, link.left, link.right)
                };
                if !graph.push_edge(Edge {
                    from,
                    to,
                    label: link.label.clone(),
                    head_from,
                    head_to,
                    line: link.line,
                    ..Edge::default()
                }) {
                    return;
                }
            }
        }
        prev = target;
        rest = tail;
    }
}

fn skip_spaces(s: &str) -> &str {
    s.trim_start_matches([' ', '\t'])
}

fn parse_group<'a>(s: &'a str, graph: &mut Graph) -> Option<(Vec<usize>, &'a str)> {
    let (first, mut rest) = parse_node(s, graph)?;
    let mut group = vec![first];
    while let Some(tail) = skip_spaces(rest).strip_prefix('&') {
        let (node, tail) = parse_node(tail, graph)?;
        group.push(node);
        rest = tail;
    }
    Some((group, rest))
}

fn parse_node<'a>(s: &'a str, graph: &mut Graph) -> Option<(usize, &'a str)> {
    let s = skip_spaces(s);
    let mut chars = s.char_indices().peekable();
    let mut end = 0;
    while let Some((i, c)) = chars.next() {
        if !is_id_char(c) && !(c == '-' && chars.peek().is_some_and(|&(_, c)| is_id_char(c))) {
            break;
        }
        end = i + c.len_utf8();
    }
    if end == 0 {
        return None;
    }
    let (id, rest) = s.split_at(end);
    let (shape, label, closer, rest) = shape_at(rest);
    if let Some(closer) = closer {
        graph.warnings.push(format!(
            "node \"{id}\": label is missing its closing `{closer}`"
        ));
    }
    let index = graph.node_index(id, label, shape)?;
    if let Some(tags) = rest.strip_prefix(":::") {
        let end = tags
            .find(|c| !is_id_char(c) && c != '-')
            .unwrap_or(tags.len());
        let tag = tags[..end].trim_end_matches('-');
        if !tag.is_empty() {
            graph.add_class(index, tag);
            return Some((index, &tags[tag.len()..]));
        }
    }
    Some((index, rest))
}

type ShapeAt<'a> = (Shape, Option<String>, Option<&'static str>, &'a str);

fn shape_at(s: &str) -> ShapeAt<'_> {
    if let Some(body) = s.strip_prefix("@{") {
        return at_shape(body);
    }
    for (open, close, shape) in [
        ("[[", "]]", Shape::Rect),
        ("[(", ")]", Shape::Round),
        ("[", "]", Shape::Rect),
        ("((", "))", Shape::Round),
        ("([", "])", Shape::Round),
        ("(", ")", Shape::Round),
        ("{{", "}}", Shape::Diamond),
        ("{", "}", Shape::Diamond),
        (">", "]", Shape::Rect),
    ] {
        if let Some(body) = s.strip_prefix(open) {
            let end = outside_quote(body, close, skip_spaces(body).starts_with('"'));
            return match end {
                Some(i) => (
                    shape,
                    Some(clean_label(&body[..i])),
                    None,
                    &body[i + close.len()..],
                ),
                None => (shape, Some(clean_label(body)), Some(close), ""),
            };
        }
    }
    (Shape::Rect, None, None, s)
}

fn outside_quote(s: &str, close: &str, allow_quote: bool) -> Option<usize> {
    let mut quoted = false;
    for (i, c) in s.char_indices() {
        if c == '"' && allow_quote {
            quoted = !quoted;
        } else if !quoted && s[i..].starts_with(close) {
            return Some(i);
        }
    }
    None
}

fn at_shape(s: &str) -> ShapeAt<'_> {
    let mut quoted = false;
    let mut depth = 0;
    let mut end = None;
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        }
        if quoted {
            continue;
        }
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => {
                end = Some(i);
                break;
            }
            '}' => depth -= 1,
            _ => (),
        }
    }
    let mut shape = Shape::Rect;
    let mut label = None;
    for pair in split_top(&s[..end.unwrap_or(s.len())], |c| c == ',') {
        if let Some((key, value)) = pair.split_once(':') {
            match trim(key).to_ascii_lowercase().as_str() {
                "label" => label = non_empty(clean_label(value)),
                "shape" => {
                    shape = match trim(value).to_ascii_lowercase().as_str() {
                        "rounded" | "stadium" | "pill" | "terminal" | "cyl" | "cylinder"
                        | "database" | "db" | "circle" | "circ" | "sm-circ" | "small-circle"
                        | "dbl-circ" | "double-circle" | "fr-circ" | "framed-circle" | "start"
                        | "stop" | "event" | "delay" | "cloud" | "bang" => Shape::Round,
                        "diam" | "diamond" | "decision" | "question" | "hex" | "hexagon"
                        | "prepare" => Shape::Diamond,
                        _ => Shape::Rect,
                    }
                }
                _ => (),
            }
        }
    }
    (
        shape,
        label,
        end.is_none().then_some("}"),
        end.map_or("", |i| &s[i + 1..]),
    )
}

fn non_empty(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

#[derive(Default)]
struct Link {
    left: Head,
    right: Head,
    line: LineKind,
    label: Option<String>,
}

fn is_link_char(c: char) -> bool {
    matches!(c, '-' | '.' | '=' | '<' | '>')
}

fn parse_link(s: &str) -> Option<(Link, &str)> {
    let mut s = skip_spaces(s);
    let mut link = Link::default();
    if let Some(c) = s.chars().next()
        && matches!(c, 'o' | 'x')
        && s[1..].starts_with(['-', '.', '='])
    {
        link.left = if c == 'o' { Head::Circle } else { Head::Cross };
        s = &s[1..];
    }
    let (op, mut rest) = s.split_at(s.find(|c| !is_link_char(c)).unwrap_or(s.len()));
    if op.is_empty() {
        return None;
    }
    if link.left == Head::None && op.starts_with('<') {
        link.left = Head::Arrow;
    }
    link.line = line_kind(op);
    (link.right, rest) = right_head(op, rest);
    if let Some(pipe) = rest.strip_prefix('|') {
        let (body, tail) =
            outside_quote(pipe, "|", true).map_or((pipe, ""), |i| (&pipe[..i], &pipe[i + 1..]));
        link.label = non_empty(clean_label(body));
        return Some((link, tail));
    }
    if link.right == Head::None {
        let label = skip_spaces(rest);
        let mut quoted = false;
        for (i, c) in label.char_indices() {
            if c == '"' {
                quoted = !quoted;
            }
            if !quoted && is_link_char(c) && label[i + 1..].starts_with(is_link_char) {
                if i > 0 && c != '<' {
                    let op2 = &label[i..];
                    let (op2, tail) =
                        op2.split_at(op2.find(|c| !is_link_char(c)).unwrap_or(op2.len()));
                    (link.right, rest) = right_head(op2, tail);
                    if matches!(link.line, LineKind::Solid) {
                        link.line = line_kind(op2);
                    }
                    link.label = non_empty(clean_label(&label[..i]));
                }
                break;
            }
        }
    }
    Some((link, rest))
}

fn line_kind(op: &str) -> LineKind {
    if op.contains('=') {
        LineKind::Thick
    } else if op.contains('.') {
        LineKind::Dotted
    } else {
        LineKind::Solid
    }
}

fn right_head<'a>(op: &str, rest: &'a str) -> (Head, &'a str) {
    if op.contains('>') {
        return (Head::Arrow, rest);
    }
    if let Some(c) = rest.chars().next()
        && matches!(c, 'o' | 'x')
    {
        let tail = &rest[1..];
        if tail.is_empty() || tail.starts_with([' ', '\t', '|', '&', ';']) {
            return (if c == 'o' { Head::Circle } else { Head::Cross }, tail);
        }
    }
    (Head::None, rest)
}
