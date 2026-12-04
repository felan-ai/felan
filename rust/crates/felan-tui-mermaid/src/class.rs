use std::borrow::Cow;

use crate::{
    Art,
    graph::{Dir, Edge, Graph, Head, LineKind, Node, Shape, push_member, render_graph},
    labels::{
        clean_label, decode_html_entities, display_generics, is_id_char, trim, whitespace, words,
    },
    statements::{
        first_word, parse_class_assign, parse_class_def, parse_href, split_colon, take_tags,
    },
};
use Head::{Arrow, DiamondFill, DiamondOpen, None as NoHead, Triangle};
use LineKind::{Dotted, Solid};

const OPS: [(&str, Head, Head, LineKind); 14] = [
    ("<|--", Triangle, NoHead, Solid),
    ("--|>", NoHead, Triangle, Solid),
    ("<|..", Triangle, NoHead, Dotted),
    ("..|>", NoHead, Triangle, Dotted),
    ("*--", DiamondFill, NoHead, Solid),
    ("--*", NoHead, DiamondFill, Solid),
    ("o--", DiamondOpen, NoHead, Solid),
    ("--o", NoHead, DiamondOpen, Solid),
    ("<--", Arrow, NoHead, Solid),
    ("-->", NoHead, Arrow, Solid),
    ("<..", Arrow, NoHead, Dotted),
    ("..>", NoHead, Arrow, Dotted),
    ("--", NoHead, NoHead, Solid),
    ("..", NoHead, NoHead, Dotted),
];

pub(crate) fn render(statements: &[&str]) -> Option<Art> {
    let mut graph = Graph::default();
    let mut body = None;
    let mut assignments: Vec<Cow<'_, str>> = Vec::new();
    let mut links = Vec::new();
    for &st in &statements[1..] {
        if let Some(i) = body {
            if st == "}" {
                body = None;
            } else if let Some(i) = i {
                add_member(&mut graph.nodes[i], st);
            }
            continue;
        }
        let first = first_word(st);
        let rest = &st[first.len()..];
        match first.to_ascii_lowercase().as_str() {
            "direction" => graph.dir = Dir::parse(words(rest).next().unwrap_or_default()),
            "classdef" => {
                if let Some((names, props)) = parse_class_def(rest) {
                    for n in names {
                        graph.class_defs.insert(n.into(), props.clone());
                    }
                }
            }
            "note" | "callback" | "style" | "namespace" | "}" => (),
            "link" | "click" => links.extend(parse_href(rest)),
            "cssclass" => {
                let cleaned = rest.replace('"', "");
                if parse_class_assign(&cleaned).is_some() {
                    assignments.push(Cow::Owned(cleaned));
                } else {
                    drop_statement(&mut graph, st);
                }
            }
            "class" => {
                let rest = trim(rest);
                let open = rest.ends_with('{');
                let name = trim(rest.strip_suffix('{').unwrap_or(rest));
                let (name, label) = class_alias(name);
                if !open && name.contains(whitespace) {
                    if parse_class_assign(&name).is_some() {
                        assignments.push(name);
                    } else {
                        drop_statement(&mut graph, st);
                    }
                } else if !valid_id(&name) {
                    drop_statement(&mut graph, st);
                    if open {
                        body = Some(None);
                    }
                } else {
                    let i = declare(&name, &mut graph);
                    if let Some(i) = i
                        && let Some(label) = label
                    {
                        let node = &mut graph.nodes[i];
                        node.label.clone_from(&label);
                        if let Some(title) = node.sections[0].last_mut() {
                            *title = label;
                        }
                    }
                    if open {
                        body = Some(i);
                    }
                }
            }
            _ if st.starts_with("<<") => {
                if let Some((annotation, name)) = st[2..].split_once(">>")
                    && valid_id(trim(name))
                {
                    if let Some(i) = declare(trim(name), &mut graph) {
                        set_annotation(&mut graph.nodes[i], trim(annotation));
                    }
                } else {
                    drop_statement(&mut graph, st);
                }
            }
            _ => {
                if let Some((from, to, edge)) = relation(st) {
                    if let Some(f) = declare(from, &mut graph)
                        && let Some(t) = declare(to, &mut graph)
                    {
                        graph.push_edge(Edge {
                            from: f,
                            to: t,
                            ..edge
                        });
                    }
                } else if let Some((name, text)) =
                    split_colon(st).map(|(id, text)| (trim(id), trim(text)))
                    && valid_id(name)
                    && !text.is_empty()
                {
                    if let Some(i) = declare(name, &mut graph) {
                        add_member(&mut graph.nodes[i], text);
                    }
                } else {
                    drop_statement(&mut graph, st);
                }
            }
        }
        if graph.truncated.is_some() {
            break;
        }
    }
    graph.apply_classes(
        assignments
            .iter()
            .filter_map(|s| parse_class_assign(s))
            .collect(),
    );
    graph.apply_hrefs(links);
    render_graph(graph)
}

fn drop_statement(graph: &mut Graph, st: &str) {
    graph.warn(|| format!("dropped, unreadable statement: \"{st}\""));
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.contains(whitespace)
}

fn class_alias(name: &str) -> (Cow<'_, str>, Option<String>) {
    for (i, _) in name.match_indices('[').filter(|&(i, _)| i > 0) {
        let id = &name[..i];
        if !valid_id(id) {
            break;
        }
        if let Some((label, tags)) = name[i + 1..].rsplit_once(']')
            && !label.is_empty()
            && (tags.is_empty() || tags.strip_prefix(":::").is_some_and(valid_id))
        {
            let label = clean_label(label);
            let node = if tags.is_empty() {
                Cow::Borrowed(id)
            } else {
                Cow::Owned(format!("{id}{tags}"))
            };
            return (node, (!label.is_empty()).then_some(label));
        }
    }
    (name.into(), None)
}

fn declare(token: &str, graph: &mut Graph) -> Option<usize> {
    let (id, tags) = take_tags(token);
    let i = graph.node_index(id, None, Shape::Rect)?;
    if graph.nodes[i].sections.is_empty() {
        graph.nodes[i].sections = vec![vec![display_generics(id)], Vec::new(), Vec::new()];
    }
    for c in tags {
        graph.add_class(i, c);
    }
    Some(i)
}

fn set_annotation(node: &mut Node, annotation: &str) {
    node.sections[0] = vec![format!("«{annotation}»"), display_generics(&node.label)];
}

fn add_member(node: &mut Node, raw: &str) {
    if let Some(stereo) = raw.strip_prefix("<<") {
        if let Some((annotation, _)) = stereo.split_once(">>") {
            set_annotation(node, trim(annotation));
        }
        return;
    }
    let text = decode_html_entities(&display_generics(trim(raw)));
    let section = if text.contains('(') { 2 } else { 1 };
    push_member(&mut node.sections[section], text);
}

fn relation(st: &str) -> Option<(&str, &str, Edge)> {
    let mut quoted = false;
    let mut prev = None::<char>;
    let (pos, rhs, head_from, head_to, line) = st.char_indices().find_map(|(i, c)| {
        let prior = prev.replace(c);
        if c == '"' {
            quoted = !quoted;
            return None;
        }
        if quoted {
            return None;
        }
        OPS.iter().find_map(|&(op, h1, h2, line)| {
            let tail = st[i..].strip_prefix(op)?;
            if (op.starts_with('o') && prior.is_some_and(is_id_char))
                || (op.ends_with('o') && tail.chars().next().is_some_and(is_id_char))
            {
                return None;
            }
            Some((i, tail, h1, h2, line))
        })
    })?;
    let lhs = trim(&st[..pos]);
    let (lhs, card_from) = lhs
        .strip_suffix('"')
        .and_then(|s| s.rsplit_once('"'))
        .map_or((lhs, None), |(s, card)| {
            (
                s.trim_end_matches(whitespace),
                (!card.is_empty()).then(|| card.into()),
            )
        });
    let rhs = trim(rhs);
    let (rhs, card_to) = rhs
        .strip_prefix('"')
        .and_then(|s| s.split_once('"'))
        .map_or((rhs, None), |(card, s)| {
            (
                s.trim_start_matches(whitespace),
                (!card.is_empty()).then(|| card.into()),
            )
        });
    let (to, label) = split_colon(rhs).map_or((trim(rhs), None), |(id, label)| {
        let label = decode_html_entities(trim(label));
        (trim(id), (!label.is_empty()).then_some(label))
    });
    (valid_id(lhs) && valid_id(to)).then_some((
        lhs,
        to,
        Edge {
            label,
            card_from,
            card_to,
            head_from,
            head_to,
            line,
            ..Edge::default()
        },
    ))
}
