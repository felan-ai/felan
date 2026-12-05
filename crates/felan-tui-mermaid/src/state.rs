use crate::{
    Art,
    graph::{Dir, Edge, Graph, Group, Head, MAX_GROUP_DEPTH, MAX_GROUPS, Shape, render_graph},
    labels::{decode_html_entities, trim, whitespace, words},
    statements::{first_word, parse_class_assign, parse_class_def, split_colon, take_tags},
};

struct Composite {
    base: usize,
    region: Option<usize>,
}

pub(crate) fn render(statements: &[&str]) -> Option<Art> {
    let mut graph = Graph::default();
    let mut in_note = false;
    let mut assignments = Vec::new();
    let mut stack: Vec<Composite> = Vec::new();
    for &st in &statements[1..] {
        if in_note {
            if st.eq_ignore_ascii_case("end note") {
                in_note = false;
            }
            continue;
        }
        let first = first_word(st);
        let rest = &st[first.len()..];
        match first.to_ascii_lowercase().as_str() {
            "direction" => graph.dir = Dir::parse(words(rest).next().unwrap_or_default()),
            "note" => {
                if !st.contains(':') {
                    in_note = true;
                }
            }
            "state" => {
                let body = trim(rest);
                if let Some(body) = body.strip_suffix('{') {
                    let name = composite_name(trim(body));
                    if name.is_none() {
                        drop_statement(&mut graph, st);
                    }
                    let (id, label) = name
                        .unwrap_or_else(|| (format!("anon {}", graph.groups.len()), String::new()));
                    if let Some(i) = new_group(&mut graph, stack.len(), id, label) {
                        stack.push(Composite {
                            base: i,
                            region: None,
                        });
                        graph.cur_group = Some(i);
                    }
                } else if parse_decl(body, &mut graph).is_none() {
                    drop_statement(&mut graph, st);
                }
            }
            "}" => {
                stack.pop();
                graph.cur_group = stack.last().map(|p| p.region.unwrap_or(p.base));
            }
            "--" => {
                let depth = stack.len();
                if let Some(top) = stack.last_mut() {
                    if top.region.is_none()
                        && let Some(r1) = new_region(&mut graph, depth)
                    {
                        for group in &mut graph.node_group {
                            if *group == Some(top.base) {
                                *group = Some(r1);
                            }
                        }
                        for (i, group) in graph.groups.iter_mut().enumerate() {
                            if i != r1 && group.parent == Some(top.base) {
                                group.parent = Some(r1);
                            }
                        }
                    }
                    graph.cur_group = Some(top.base);
                    top.region = new_region(&mut graph, depth);
                    graph.cur_group = Some(top.region.unwrap_or(top.base));
                }
            }
            "classdef" => {
                if let Some((names, props)) = parse_class_def(rest) {
                    for name in names {
                        graph.class_defs.insert(name.into(), props.clone());
                    }
                }
            }
            "class" => assignments.extend(parse_class_assign(rest)),
            "hide" | "scale" => (),
            _ => {
                let parsed = if st.contains("-->") {
                    parse_transition(st, &mut graph)
                } else {
                    parse_desc(st, &mut graph)
                };
                if parsed.is_none() {
                    drop_statement(&mut graph, st);
                }
            }
        }
        if graph.truncated.is_some() {
            break;
        }
    }
    graph.apply_classes(assignments);
    render_graph(graph)
}

fn drop_statement(graph: &mut Graph, st: &str) {
    graph.warn(|| format!("dropped, unreadable statement: \"{st}\""));
}

fn new_group(graph: &mut Graph, depth: usize, id: String, label: String) -> Option<usize> {
    if graph.groups.len() >= MAX_GROUPS || depth >= MAX_GROUP_DEPTH {
        graph.truncated.get_or_insert_with(|| {
            format!("subgraph cap ({MAX_GROUPS} groups, depth {MAX_GROUP_DEPTH}) reached")
        });
        return None;
    }
    let i = graph.groups.len();
    graph.groups.push(Group {
        id,
        label,
        parent: graph.cur_group,
    });
    Some(i)
}

fn new_region(graph: &mut Graph, depth: usize) -> Option<usize> {
    new_group(
        graph,
        depth,
        format!("region {}", graph.groups.len()),
        String::new(),
    )
}

fn quoted_label(s: &str) -> Option<(&str, &str)> {
    let (label, after) = s.strip_prefix('"')?.split_once('"')?;
    Some((label, trim(after)))
}

fn composite_name(s: &str) -> Option<(String, String)> {
    if s.starts_with('"') {
        let (label, after) = quoted_label(s)?;
        let label = decode_html_entities(label);
        let (id, _) = take_tags(after.strip_prefix("as").map_or(&label, trim));
        return (!id.is_empty()).then(|| (id.into(), label.clone()));
    }
    let (id, _) = take_tags(trim(s.split("<<").next()?));
    valid_id(id).then(|| (id.into(), id.into()))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.contains(whitespace)
}

fn parse_decl(rest: &str, graph: &mut Graph) -> Option<()> {
    if rest.is_empty() {
        return Some(());
    }
    let (i, classes) = if rest.starts_with('"') {
        let (label, after) = quoted_label(rest)?;
        let (id, classes) = take_tags(after.strip_prefix("as").map_or(label, trim));
        (graph.node_label(id, decode_html_entities(label))?, classes)
    } else {
        let (token, stereo) = rest
            .split_once("<<")
            .map_or((rest, None), |(token, stereo)| {
                (
                    trim(token),
                    Some(trim(stereo.strip_suffix(">>").unwrap_or(stereo))),
                )
            });
        let shape = if stereo == Some("choice") {
            Shape::Diamond
        } else {
            Shape::Round
        };
        let (id, classes) = take_tags(token);
        if !valid_id(id) {
            return None;
        }
        (
            graph.node_index(id, stereo.map(|_| id.into()), shape)?,
            classes,
        )
    };
    for class in classes {
        graph.add_class(i, class);
    }
    Some(())
}

fn endpoint(graph: &mut Graph, id: &str, source: bool) -> Option<usize> {
    if id == "[*]" {
        let scope = graph
            .cur_group
            .map_or_else(String::new, |i| format!(" g{i}"));
        let side = if source { "start" } else { "end" };
        return graph.node_index(&format!("[*]{side}{scope}"), Some("●".into()), Shape::Round);
    }
    graph.node_index(id, None, Shape::Round)
}

fn parse_transition(mut rest: &str, graph: &mut Graph) -> Option<()> {
    let mut previous = None;
    while let Some((lhs, rhs)) = rest.split_once("-->") {
        let (id, tags) = take_tags(trim(lhs.trim_end_matches(whitespace).trim_end_matches('-')));
        let from = if let Some(prev) = previous {
            if !id.is_empty() {
                return None;
            }
            prev
        } else {
            if id.is_empty() {
                return None;
            }
            let f = endpoint(graph, id, true)?;
            for c in tags {
                graph.add_class(f, c);
            }
            f
        };
        let next = rhs.find("-->");
        let (target, label, tail) = if let Some((to, label)) =
            split_colon(rhs).filter(|(to, _)| next.is_none_or(|i| to.len() < i))
        {
            let text = decode_html_entities(trim(label));
            (to, (!text.is_empty()).then_some(text), "")
        } else if let Some(i) = next {
            (&rhs[..i], None, &rhs[i..])
        } else {
            (rhs, None, "")
        };
        let target = target
            .trim_start_matches(whitespace)
            .trim_start_matches('>')
            .trim_end_matches(whitespace)
            .trim_end_matches('-');
        let (id, tags) = take_tags(trim(target));
        if id.is_empty() {
            return None;
        }
        let to = endpoint(graph, id, false)?;
        for c in tags {
            graph.add_class(to, c);
        }
        if !graph.push_edge(Edge {
            from,
            to,
            label,
            head_to: Head::Arrow,
            ..Edge::default()
        }) {
            break;
        }
        previous = Some(to);
        rest = tail;
    }
    Some(())
}

fn parse_desc(st: &str, graph: &mut Graph) -> Option<()> {
    let (id, label) = split_colon(st).map_or((st, None), |(id, desc)| (id, Some(trim(desc))));
    let (id, tags) = take_tags(trim(id));
    if !valid_id(id) || label == Some("") {
        return None;
    }
    let i = if let Some(label) = label {
        let text = decode_html_entities(label);
        let label = graph
            .index
            .get(id)
            .map(|&i| &graph.nodes[i].label)
            .filter(|&before| before != id)
            .map_or_else(|| text.clone(), |before| format!("{before} {text}"));
        graph.node_label(id, label)?
    } else {
        graph.node_index(id, None, Shape::Round)?
    };
    for c in tags {
        graph.add_class(i, c);
    }
    Some(())
}
