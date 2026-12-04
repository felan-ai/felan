use crate::{
    Art, Role, Span,
    labels::{src_lines, strip_controls, whitespace, words},
    width::{measured, string_width},
};

pub fn source_box(source: &str, max_width: Option<usize>) -> Art {
    let src = strip_controls(source);
    let header = words(&src).next().unwrap_or("diagram");
    let title = format!(" mermaid: {header} ");
    let title_width = string_width(&title);
    let limit = max_width.map(|w| w.saturating_sub(4).max(8));
    let mut body = Vec::new();
    let mut content_width = title_width;
    for raw in src_lines(&src) {
        let line = expand_tabs(raw);
        let line = line.trim_end_matches(whitespace);
        if !line.is_empty() || !body.is_empty() {
            for (line, width) in chunks(line, limit) {
                content_width = content_width.max(width);
                body.push((line.to_owned(), width));
            }
        }
    }
    let inner = content_width + 2;
    let rule = "─".repeat(inner - title_width);
    let mut art = Art {
        width: inner + 2,
        ..Art::default()
    };
    art.plain.push(format!("╭{title}{rule}╮"));
    art.styled.push(vec![
        Span::new("╭", Role::Border),
        Span::new(title, Role::Title),
        Span::new(format!("{rule}╮"), Role::Border),
    ]);
    for (line, width) in body {
        let pad = " ".repeat(content_width - width);
        art.plain.push(format!("│ {line}{pad} │"));
        art.styled.push(vec![
            Span::new("│ ", Role::Border),
            Span::new(line, Role::Text),
            Span::new(format!("{pad} │"), Role::Border),
        ]);
    }
    let bottom = format!("╰{}╯", "─".repeat(inner));
    art.plain.push(bottom.clone());
    art.styled.push(vec![Span::new(bottom, Role::Border)]);
    art
}

fn expand_tabs(raw: &str) -> std::borrow::Cow<'_, str> {
    if !raw.contains('\t') {
        return raw.into();
    }
    let mut col = 0;
    let mut out = String::new();
    for (c, width) in measured(raw) {
        if c == "\t" {
            let pad = 4 - col % 4;
            out.extend(std::iter::repeat_n(' ', pad));
            col += pad;
        } else {
            out.push_str(c);
            col += width;
        }
    }
    out.into()
}

fn chunks(line: &str, limit: Option<usize>) -> Vec<(&str, usize)> {
    let w = string_width(line);
    let Some(limit) = limit.filter(|&limit| limit < w) else {
        return vec![(line, w)];
    };
    let mut out = Vec::new();
    let (mut start, mut end, mut used) = (0, 0, 0);
    for (cluster, width) in measured(line) {
        if used + width > limit && end != start {
            out.push((&line[start..end], used));
            start = end;
            used = 0;
        }
        end += cluster.len();
        used += width;
    }
    if end > start {
        out.push((&line[start..end], used));
    }
    out
}
