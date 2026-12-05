use crate::{
    Art,
    graph::{Edge, Graph, LineKind, Shape, push_member, render_graph},
    labels::{clean_label, decode_html_entities, display_generics, trim, whitespace, words},
};

pub(crate) fn render(statements: &[&str]) -> Option<Art> {
    let mut graph = Graph::default();
    let mut body: Option<Option<usize>> = None;
    for &st in &statements[1..] {
        if let Some(i) = body {
            if st == "}" {
                body = None;
            } else if let Some(i) = i {
                let parts: Vec<_> = words(st).take_while(|tok| !tok.starts_with('"')).collect();
                if !parts.is_empty() {
                    push_member(
                        &mut graph.nodes[i].sections[1],
                        decode_html_entities(&parts.join(" ")),
                    );
                }
            }
            continue;
        }
        let (relation, label) = st
            .split_once(':')
            .map_or((st, None), |(rel, label)| (rel, Some(label)));
        let tokens = entity_tokens(relation);
        if tokens.iter().any(|token| parse_op(token).is_some()) {
            if let [a, op, b] = tokens.as_slice()
                && let Some((line, left, right)) = parse_op(op)
                && let Some(from) = entity(&mut graph, a)
                && let Some(to) = entity(&mut graph, b)
            {
                let label = label.map(clean_label).filter(|s| !s.is_empty());
                graph.push_edge(Edge {
                    from,
                    to,
                    label,
                    card_from: Some(left.into()),
                    card_to: Some(right.into()),
                    line,
                    ..Edge::default()
                });
            } else {
                drop_statement(&mut graph, st);
            }
        } else {
            let open = st.ends_with('{');
            let decl = trim(st.strip_suffix('{').unwrap_or(st));
            if entity_tokens(decl).len() != 1 {
                drop_statement(&mut graph, st);
                if open {
                    body = Some(None);
                }
            } else {
                let i = entity(&mut graph, decl);
                if open {
                    body = Some(i);
                }
            }
        }
        if graph.truncated.is_some() {
            break;
        }
    }
    render_graph(graph)
}

fn drop_statement(graph: &mut Graph, st: &str) {
    graph.warn(|| format!("dropped, unreadable statement: \"{st}\""));
}

fn entity(graph: &mut Graph, token: &str) -> Option<usize> {
    let i = if token.starts_with('"') {
        let label = clean_label(token);
        if label.is_empty() {
            return None;
        }
        graph.node_index(token, Some(label), Shape::Rect)?
    } else if let Some((id, raw)) = token.split_once('[') {
        if !token.ends_with(']') {
            graph
                .warnings
                .push(format!("entity \"{id}\": alias is missing its closing `]`"));
        }
        let label = clean_label(raw.trim_end_matches(']'));
        if id.is_empty() || label.is_empty() {
            return None;
        }
        graph.node_label(id, label)?
    } else {
        graph.node_index(token, None, Shape::Rect)?
    };
    let node = &mut graph.nodes[i];
    if node.sections.is_empty() {
        node.sections = vec![Vec::new(), Vec::new()];
    }
    node.sections[0] = vec![display_generics(&node.label)];
    Some(i)
}

fn entity_tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted && whitespace(c) {
            if i > start {
                out.push(&s[start..i]);
            }
            start = i + c.len_utf8();
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

fn parse_op(token: &str) -> Option<(LineKind, &'static str, &'static str)> {
    if token.len() != 6 || !token.is_ascii() {
        return None;
    }
    let line = match &token[2..4] {
        "--" => LineKind::Solid,
        ".." => LineKind::Dotted,
        _ => return None,
    };
    Some((line, card(&token[..2])?, card(&token[4..])?))
}

fn card(token: &str) -> Option<&'static str> {
    Some(match token {
        "|o" | "o|" => "0..1",
        "||" => "1",
        "}o" | "o{" => "*",
        "}|" | "|{" => "1..*",
        _ => return None,
    })
}
