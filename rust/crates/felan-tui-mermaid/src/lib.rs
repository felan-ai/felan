//! Unicode Mermaid diagrams for the Felan TUI.

mod ansi;
mod canvas;
mod class;
mod css_colors;
mod er;
mod flowchart;
mod gitgraph;
mod graph;
mod labels;
mod layout;
mod markdown;
mod mindmap;
mod pie;
mod sequence;
mod source_box;
mod state;
mod statements;
mod timeline;
mod width;
mod width_data;

pub use ansi::{AnsiTheme, DEFAULT_THEME, to_ansi};
pub use markdown::{Context, MarkdownTheme, MarkdownToken, MessageType, Mode, Transformer};
pub use source_box::source_box;
pub use width::string_width;

use indexmap::IndexMap;
use serde::Serialize;

pub type Properties = IndexMap<String, String>;
pub type ClassDefs = IndexMap<String, Properties>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Border,
    Text,
    Edge,
    EdgeLabel,
    Title,
    #[default]
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Span {
    pub text: String,
    pub role: Role,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub classes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

impl Span {
    fn new(text: impl Into<String>, role: Role) -> Self {
        Self {
            text: text.into(),
            role,
            classes: None,
            href: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Art {
    pub plain: Vec<String>,
    pub styled: Vec<Vec<Span>>,
    pub width: usize,
    pub class_defs: ClassDefs,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramKind {
    Flowchart,
    Sequence,
    Class,
    State,
    Er,
    Gitgraph,
    Pie,
    Mindmap,
    Timeline,
}

pub fn diagram_kind(source: &str) -> Option<DiagramKind> {
    let source = labels::strip_controls(source);
    let statements = statements::statements_of(&source);
    header_kind(&statements)
}

fn header_kind(statements: &[&str]) -> Option<DiagramKind> {
    Some(
        match statements::first_word(statements.first()?)
            .to_ascii_lowercase()
            .as_str()
        {
            "graph" | "flowchart" => DiagramKind::Flowchart,
            "sequencediagram" => DiagramKind::Sequence,
            "classdiagram" | "classdiagram-v2" => DiagramKind::Class,
            "statediagram" | "statediagram-v2" => DiagramKind::State,
            "erdiagram" => DiagramKind::Er,
            "gitgraph" | "gitgraph:" => DiagramKind::Gitgraph,
            "pie" => DiagramKind::Pie,
            "mindmap" => DiagramKind::Mindmap,
            "timeline" => DiagramKind::Timeline,
            _ => return None,
        },
    )
}

/// Renders a supported diagram. Unknown, unsupported and unreadable diagrams return `None`.
pub fn render(source: &str) -> Option<Art> {
    let source = labels::strip_controls(source);
    let statements = statements::statements_of(&source);
    let mut art = match header_kind(&statements)? {
        DiagramKind::Flowchart => flowchart::render(&statements)?,
        DiagramKind::Sequence => sequence::render(&statements)?,
        DiagramKind::Class => class::render(&statements)?,
        DiagramKind::State => state::render(&statements)?,
        DiagramKind::Er => er::render(&statements)?,
        DiagramKind::Gitgraph => gitgraph::render(&statements)?,
        DiagramKind::Pie => pie::render(&statements)?,
        DiagramKind::Mindmap => mindmap::render(&source)?,
        DiagramKind::Timeline => timeline::render(&statements)?,
    };
    if let Some(title) = statements::frontmatter_title(&source) {
        let width = string_width(title);
        art.width = art.width.max(width);
        let pad = " ".repeat((art.width - width) / 2);
        let mut spans = Vec::new();
        if !pad.is_empty() {
            spans.push(Span::new(&pad, Role::None));
        }
        spans.push(Span::new(title, Role::Title));
        art.plain
            .splice(0..0, [format!("{pad}{title}"), String::new()]);
        art.styled.splice(0..0, [spans, Vec::new()]);
    }
    Some(art)
}
