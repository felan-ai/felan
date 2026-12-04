use std::collections::HashMap;

use crate::{ClassDefs, labels::trim};

pub(crate) const MAX_NODES: usize = 128;
pub(crate) const MAX_EDGES: usize = 512;
pub(crate) const MAX_MEMBERS: usize = 8;
pub(crate) const MAX_GROUPS: usize = 24;
pub(crate) const MAX_GROUP_DEPTH: usize = 6;

#[derive(Clone, Copy, Default)]
pub(crate) enum Shape {
    #[default]
    Rect,
    Round,
    Diamond,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Head {
    #[default]
    None,
    Arrow,
    Circle,
    Cross,
    Triangle,
    DiamondFill,
    DiamondOpen,
}

#[derive(Clone, Copy, Default)]
pub(crate) enum LineKind {
    #[default]
    Solid,
    Dotted,
    Thick,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Dir {
    #[default]
    Down,
    Up,
    Right,
    Left,
}

impl Dir {
    pub(crate) fn parse(s: &str) -> Self {
        match s.to_ascii_uppercase().as_str() {
            "LR" => Self::Right,
            "RL" => Self::Left,
            "BT" => Self::Up,
            _ => Self::Down,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Node {
    pub(crate) label: String,
    pub(crate) shape: Shape,
    pub(crate) classes: Vec<String>,
    pub(crate) href: Option<String>,
    pub(crate) sections: Vec<Vec<String>>,
}

#[derive(Clone, Default)]
pub(crate) struct Edge {
    pub(crate) from: usize,
    pub(crate) to: usize,
    pub(crate) label: Option<String>,
    pub(crate) card_from: Option<String>,
    pub(crate) card_to: Option<String>,
    pub(crate) head_from: Head,
    pub(crate) head_to: Head,
    pub(crate) line: LineKind,
}

pub(crate) struct Group {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) parent: Option<usize>,
}

pub(crate) type ClassAssignment<'a> = (Vec<&'a str>, Vec<&'a str>);

#[derive(Default)]
pub(crate) struct Graph {
    pub(crate) nodes: Vec<Node>,
    pub(crate) edges: Vec<Edge>,
    pub(crate) index: HashMap<String, usize>,
    pub(crate) groups: Vec<Group>,
    pub(crate) node_group: Vec<Option<usize>>,
    pub(crate) cur_group: Option<usize>,
    pub(crate) truncated: Option<String>,
    pub(crate) warnings: Vec<String>,
    pub(crate) class_defs: ClassDefs,
    pub(crate) dir: Dir,
}

impl Graph {
    pub(crate) fn new(dir: Dir) -> Self {
        Self {
            dir,
            ..Self::default()
        }
    }

    pub(crate) fn node_index(
        &mut self,
        id: &str,
        label: Option<String>,
        shape: Shape,
    ) -> Option<usize> {
        if let Some(&i) = self.index.get(id) {
            if let Some(label) = label {
                self.nodes[i].label = label;
                self.nodes[i].shape = shape;
            }
            return Some(i);
        }
        if self.nodes.len() >= MAX_NODES {
            self.truncated
                .get_or_insert_with(|| format!("node cap ({MAX_NODES}) reached"));
            return None;
        }
        let i = self.nodes.len();
        self.index.insert(id.to_owned(), i);
        self.nodes.push(Node {
            label: label.unwrap_or_else(|| id.to_owned()),
            shape,
            ..Node::default()
        });
        self.node_group.push(self.cur_group);
        Some(i)
    }

    pub(crate) fn node_label(&mut self, id: &str, label: String) -> Option<usize> {
        if let Some(&i) = self.index.get(id) {
            self.nodes[i].label = label;
            Some(i)
        } else {
            self.node_index(id, Some(label), Shape::Round)
        }
    }

    pub(crate) fn add_class(&mut self, idx: usize, class: &str) {
        let classes = &mut self.nodes[idx].classes;
        if !classes.iter().any(|c| c == class) {
            classes.push(class.to_owned());
        }
    }

    pub(crate) fn apply_classes(&mut self, assignments: Vec<ClassAssignment<'_>>) {
        for (ids, classes) in assignments {
            for id in ids {
                if let Some(&i) = self.index.get(trim(id)) {
                    for class in classes
                        .iter()
                        .map(|name| trim(name))
                        .filter(|name| !name.is_empty())
                    {
                        self.add_class(i, class);
                    }
                }
            }
        }
    }

    pub(crate) fn apply_hrefs(&mut self, links: Vec<(&str, &str)>) {
        for (id, url) in links {
            if let Some(&i) = self.index.get(trim(id)) {
                self.nodes[i].href = Some(url.to_owned());
            }
        }
    }

    pub(crate) fn warn(&mut self, warning: impl FnOnce() -> String) {
        if self.truncated.is_none() {
            self.warnings.push(warning());
        }
    }

    pub(crate) fn push_edge(&mut self, edge: Edge) -> bool {
        if self.edges.len() >= MAX_EDGES {
            self.truncated
                .get_or_insert_with(|| format!("edge cap ({MAX_EDGES}) reached"));
            return false;
        }
        self.edges.push(edge);
        true
    }
}

impl Edge {
    pub(crate) fn has_cards(&self) -> bool {
        self.card_from.is_some() || self.card_to.is_some()
    }

    pub(crate) fn text(&self) -> Option<std::borrow::Cow<'_, str>> {
        if !self.has_cards() {
            return self.label.as_deref().map(Into::into);
        }
        Some(
            [
                self.card_from.as_deref(),
                self.label.as_deref(),
                self.card_to.as_deref(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
            .into(),
        )
    }
}

pub(crate) fn render_graph(mut graph: Graph) -> Option<crate::Art> {
    if graph.nodes.is_empty() {
        return None;
    }
    if let Some(reason) = graph.truncated.take() {
        graph.warnings.push(format!("diagram truncated: {reason}"));
    }
    let mut art = crate::layout::layout_grouped(&mut graph)?.into_art();
    art.class_defs = graph.class_defs;
    art.warnings = graph.warnings;
    Some(art)
}

pub(crate) fn push_member(list: &mut Vec<String>, member: String) {
    if list.len() < MAX_MEMBERS {
        list.push(member);
    } else if list.len() == MAX_MEMBERS {
        list.push("…".into());
    }
}
