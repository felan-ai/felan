use std::collections::HashMap;

use crate::{
    Art, Role,
    canvas::{Canvas, D, L, R, U},
    graph::{MAX_EDGES, MAX_NODES, Shape},
    labels::{WRAP_WIDTH, clean_label, decode_html_entities, fit_label, trim, whitespace},
    layout::{MAX_CANVAS_CELLS, Placed, draw_box},
    statements::first_word,
    string_width,
};

const OPS: [(&str, bool, bool); 8] = [
    ("-->>", true, false),
    ("->>", false, false),
    ("--x", true, true),
    ("-x", false, true),
    ("--)", true, false),
    ("-)", false, false),
    ("-->", true, false),
    ("->", false, false),
];

#[derive(Clone, Copy)]
enum Anchor {
    Over(usize, usize),
    Left(usize),
    Right(usize),
}

struct Message {
    from: usize,
    to: usize,
    text: Option<String>,
    dashed: bool,
    cross: bool,
}

enum Item {
    Message(Message),
    Note(Anchor, String),
    Divider(String),
}

impl Item {
    fn height(&self) -> usize {
        match self {
            Self::Note(..) => 4,
            Self::Divider(..) => 2,
            Self::Message(m) if m.from == m.to => 4,
            Self::Message(m) => 2 + usize::from(m.text.is_some()),
        }
    }

    fn arrow_offset(&self) -> usize {
        usize::from(matches!(self, Self::Message(m) if m.from != m.to && m.text.is_some()))
    }
}

struct Activation {
    at: usize,
    from: usize,
    to: Option<usize>,
}

#[derive(Default)]
struct Sequence<'a> {
    labels: Vec<String>,
    indices: HashMap<&'a str, usize>,
    items: Vec<Item>,
    activations: Vec<Activation>,
    truncated: Option<&'static str>,
    warnings: Vec<String>,
}

impl<'a> Sequence<'a> {
    fn participant(&mut self, id: &'a str, label: Option<String>) -> Option<usize> {
        if let Some(&i) = self.indices.get(id) {
            if let Some(label) = label {
                self.labels[i] = label;
            }
            return Some(i);
        }
        if self.labels.len() >= MAX_NODES {
            self.truncated = Some("participant cap");
            return None;
        }
        let i = self.labels.len();
        self.indices.insert(id, i);
        self.labels.push(label.unwrap_or_else(|| id.into()));
        Some(i)
    }

    fn push(&mut self, item: Item) -> bool {
        if self.items.len() >= MAX_EDGES {
            self.truncated = Some("item cap");
            return false;
        }
        self.items.push(item);
        true
    }

    fn drop_statement(&mut self, st: &str) {
        if self.truncated.is_none() {
            self.warnings
                .push(format!("dropped, unreadable statement: \"{st}\""));
        }
    }

    fn activation(&mut self, active: bool, at: usize, row: usize) {
        if active {
            self.activations.push(Activation {
                at,
                from: row,
                to: None,
            });
        } else if let Some(a) = self
            .activations
            .iter_mut()
            .rev()
            .find(|a| a.at == at && a.to.is_none())
        {
            a.to = Some(row);
        }
    }
}

pub(crate) fn render(statements: &[&str]) -> Option<Art> {
    let seq = parse(&statements[1..])?;
    let mut art = layout(&seq)?.into_art();
    art.warnings = seq.warnings;
    Some(art)
}

fn parse<'a>(statements: &[&'a str]) -> Option<Sequence<'a>> {
    let mut seq = Sequence::default();
    let mut autonumber = false;
    let mut count = 0;
    let mut blocks = Vec::new();
    for &st in statements {
        let first = first_word(st);
        let body = trim(&st[first.len()..]);
        let lower = first.to_ascii_lowercase();
        match lower.as_str() {
            "participant" | "actor" => {
                if body.is_empty() {
                    seq.drop_statement(st);
                } else {
                    let (id, label) =
                        body.split_once(" as ").map_or((body, None), |(id, label)| {
                            (trim(id), Some(clean_label(label)))
                        });
                    seq.participant(id, label);
                }
            }
            "autonumber" => autonumber = true,
            "activate" | "deactivate" => {
                if let Some(&i) = seq.indices.get(body)
                    && !seq.items.is_empty()
                {
                    seq.activation(lower == "activate", i, seq.items.len() - 1);
                }
            }
            "create" | "destroy" | "title" | "acctitle" | "accdescr" | "links" | "link"
            | "properties" => (),
            "note" => {
                if let Some(note) = parse_note(body, &mut seq) {
                    seq.push(note);
                } else {
                    seq.drop_statement(st);
                }
            }
            "loop" | "alt" | "opt" | "par" | "critical" | "break" => {
                blocks.push(true);
                seq.push(Item::Divider(decode_html_entities(st)));
            }
            "else" | "and" | "option" => {
                if blocks.last() == Some(&true) {
                    seq.push(Item::Divider(decode_html_entities(st)));
                }
            }
            "rect" | "box" => blocks.push(false),
            "end" => {
                if blocks.pop() == Some(true) {
                    seq.push(Item::Divider("end".into()));
                }
            }
            _ => {
                if let Some((mut m, marks)) = parse_message(st, &mut seq) {
                    if autonumber {
                        count += 1;
                        m.text = Some(match m.text {
                            Some(text) => format!("{count}. {text}"),
                            None => format!("{count}."),
                        });
                    }
                    let row = seq.items.len();
                    let (from, to) = (m.from, m.to);
                    if seq.push(Item::Message(m)) {
                        if marks.contains('+') {
                            seq.activation(true, to, row);
                        }
                        if marks.contains('-') {
                            seq.activation(false, from, row);
                        }
                    }
                } else {
                    seq.drop_statement(st);
                }
            }
        }
        if let Some(kind) = seq.truncated {
            let limit = if kind == "participant cap" {
                MAX_NODES
            } else {
                MAX_EDGES
            };
            seq.warnings
                .push(format!("diagram truncated: {kind} ({limit}) reached"));
            break;
        }
    }
    (!seq.labels.is_empty()).then_some(seq)
}

fn parse_note<'a>(body: &'a str, seq: &mut Sequence<'a>) -> Option<Item> {
    let lower = body.to_ascii_lowercase();
    let kind = ["over ", "left of ", "right of "]
        .into_iter()
        .find(|&prefix| lower.starts_with(prefix))?;
    let (ids, text) = body[kind.len()..].split_once(':')?;
    let mut ids = ids.split(',').map(trim).filter(|id| !id.is_empty());
    let a = seq.participant(ids.next()?, None)?;
    let anchor = match kind {
        "left of " => Anchor::Left(a),
        "right of " => Anchor::Right(a),
        _ => {
            let b = if let Some(id) = ids.next() {
                seq.participant(id, None)?
            } else {
                a
            };
            Anchor::Over(a.min(b), a.max(b))
        }
    };
    Some(Item::Note(anchor, decode_html_entities(trim(text))))
}

fn parse_message<'a>(st: &'a str, seq: &mut Sequence<'a>) -> Option<(Message, &'a str)> {
    let (pos, after, dashed, cross) = st.match_indices('-').find_map(|(pos, _)| {
        OPS.iter().find_map(|&(op, dashed, cross)| {
            let after = st[pos..].strip_prefix(op)?;
            if op.ends_with(['x', ')']) && after.starts_with(['-', '>']) {
                return None;
            }
            Some((pos, after, dashed, cross))
        })
    })?;
    let from = trim(&st[..pos]);
    if from.is_empty() {
        return None;
    }
    let after = after.trim_start_matches(whitespace);
    let rest = after.trim_start_matches(['+', '-']);
    let marks = &after[..after.len() - rest.len()];
    let (to, text) = rest.split_once(':').map_or((rest, None), |(to, text)| {
        let text = decode_html_entities(trim(text));
        (to, (!text.is_empty()).then_some(text))
    });
    let to = trim(to);
    if to.is_empty() {
        return None;
    }
    let from = seq.participant(from, None)?;
    let to = seq.participant(to, None)?;
    Some((
        Message {
            from,
            to,
            text,
            dashed,
            cross,
        },
        marks,
    ))
}

fn note_geometry(xs: &[usize], anchor: Anchor, text_w: usize) -> (usize, usize) {
    match anchor {
        Anchor::Over(from, to) => {
            let center = (xs[from] + xs[to]) / 2;
            let w = (xs[to] - xs[from] + 5).max(text_w + 4);
            (center.saturating_sub(w / 2), w)
        }
        Anchor::Left(at) => (xs[at].saturating_sub(text_w + 5), text_w + 4),
        Anchor::Right(at) => (xs[at] + 2, text_w + 4),
    }
}

fn item_text_width(text: Option<&str>) -> usize {
    text.map_or(0, string_width)
}

fn participant_positions(items: &[Item], box_w: &[usize]) -> Vec<usize> {
    let n = box_w.len();
    let mut gaps: Vec<_> = box_w
        .windows(2)
        .map(|w| 5.max(w[0].div_ceil(2) + w[1].div_ceil(2) + 1))
        .collect();
    let mut reqs = Vec::new();
    for item in items {
        match item {
            Item::Message(m) => {
                let tw = item_text_width(m.text.as_deref());
                if m.from != m.to {
                    reqs.push((m.from.min(m.to), m.from.max(m.to), (tw + 2).max(4)));
                } else if m.from + 1 < n {
                    reqs.push((m.from, m.from + 1, tw + 7));
                }
            }
            Item::Note(anchor, text) => {
                let tw = string_width(text);
                match *anchor {
                    Anchor::Over(a, b) if a < b => reqs.push((a, b, tw.saturating_sub(1))),
                    Anchor::Over(a, _) => {
                        let need = (tw + 4).div_ceil(2) + 2;
                        if a > 0 {
                            reqs.push((a - 1, a, need));
                        }
                        if a + 1 < n {
                            reqs.push((a, a + 1, need));
                        }
                    }
                    Anchor::Left(at) if at > 0 => reqs.push((at - 1, at, tw + 7)),
                    Anchor::Right(at) if at + 1 < n => reqs.push((at, at + 1, tw + 7)),
                    _ => (),
                }
            }
            Item::Divider(_) => (),
        }
    }
    reqs.sort_by_key(|&(l, r, _)| r - l);
    for (l, r, need) in reqs {
        let cur: usize = gaps[l..r].iter().sum();
        gaps[r - 1] += need.saturating_sub(cur);
    }
    let x = box_w[0] / 2;
    let left_pad = items
        .iter()
        .filter_map(|item| match item {
            Item::Note(Anchor::Left(0), text) => Some((string_width(text) + 5).saturating_sub(x)),
            _ => None,
        })
        .max()
        .unwrap_or_default();
    let x = x + left_pad;
    std::iter::once(x)
        .chain(gaps.into_iter().scan(x, |x, gap| {
            *x += gap;
            Some(*x)
        }))
        .collect()
}

fn layout(seq: &Sequence<'_>) -> Option<Canvas> {
    let n = seq.labels.len();
    let labels: Vec<_> = seq
        .labels
        .iter()
        .map(|l| fit_label(l, WRAP_WIDTH).into_owned())
        .collect();
    let box_w: Vec<_> = labels.iter().map(|l| string_width(l).max(1) + 4).collect();
    let xs = participant_positions(&seq.items, &box_w);
    let mut w = xs[n - 1] + box_w[n - 1].div_ceil(2) + 1;
    for item in &seq.items {
        let reach = match item {
            Item::Message(m) if m.from == m.to => {
                xs[m.from] + 6 + item_text_width(m.text.as_deref())
            }
            Item::Note(anchor, text) => {
                let (x, w) = note_geometry(&xs, *anchor, string_width(text));
                x + w + 1
            }
            Item::Divider(text) => string_width(text) + 4,
            _ => 0,
        };
        w = w.max(reach);
    }
    let mut bottom = 4;
    let rows: Vec<_> = seq
        .items
        .iter()
        .map(|item| {
            let at = bottom;
            bottom += item.height();
            at
        })
        .collect();
    let h = bottom + 3;
    if w.saturating_mul(h) > MAX_CANVAS_CELLS {
        return None;
    }
    let mut canvas = Canvas::new(w, h);
    for i in 0..n {
        for y in [0, bottom] {
            draw_box(
                &mut canvas,
                Placed::new(xs[i].saturating_sub(box_w[i] / 2), y, box_w[i], 3),
                std::slice::from_ref(&labels[i]),
                Shape::Rect,
                false,
            );
        }
    }
    for (item, &y) in seq.items.iter().zip(&rows) {
        if let Item::Note(anchor, text) = item {
            let (x, w) = note_geometry(&xs, *anchor, string_width(text));
            draw_box(
                &mut canvas,
                Placed::new(x, y, w, 3),
                std::slice::from_ref(text),
                Shape::Rect,
                false,
            );
        }
    }
    for &x in &xs {
        canvas.junction(x, 2, D);
        canvas.seg_v(x, 3, bottom - 1);
        canvas.junction(x, bottom, U);
    }
    for (item, &y) in seq.items.iter().zip(&rows) {
        match item {
            Item::Message(m) => draw_message(&mut canvas, m, &xs, y),
            Item::Divider(text) => {
                for x in 0..w {
                    canvas.set(x, y, '─', Role::Edge);
                }
                canvas.text_over_edges(
                    &format!(" {} ", fit_label(text, w.saturating_sub(4))),
                    2,
                    y,
                    Role::EdgeLabel,
                );
            }
            Item::Note(..) => (),
        }
    }
    for a in &seq.activations {
        let y0 = rows[a.from] + seq.items[a.from].arrow_offset();
        let y1 = a.to.map_or(bottom - 1, |k| {
            rows[k]
                + match &seq.items[k] {
                    Item::Message(m) if m.from == m.to => 2,
                    item => item.arrow_offset(),
                }
        });
        for y in y0..=y1 {
            canvas.double_lifeline(xs[a.at], y);
        }
    }
    canvas.finalize_mask();
    Some(canvas)
}

fn draw_message(canvas: &mut Canvas, m: &Message, xs: &[usize], row: usize) {
    let line = if m.dashed { '╌' } else { '─' };
    let x = xs[m.from];
    if m.from == m.to {
        canvas.junction(x, row, R);
        for (dx, dy, ch) in [
            (1, 0, line),
            (2, 0, line),
            (3, 0, '╮'),
            (3, 1, '│'),
            (1, 2, if m.cross { '×' } else { '◄' }),
            (2, 2, line),
            (3, 2, '╯'),
        ] {
            canvas.set(x + dx, row + dy, ch, Role::Edge);
        }
        if let Some(text) = &m.text {
            canvas.text_over_edges(text, x + 5, row + 1, Role::Text);
        }
        return;
    }
    let target = xs[m.to];
    let right = target > x;
    let arrow_y = row + usize::from(m.text.is_some());
    let (lo, hi) = (x.min(target), x.max(target));
    canvas.junction(x, arrow_y, if right { R } else { L });
    for p in lo + 1..hi {
        canvas.set(p, arrow_y, line, Role::Edge);
    }
    let head = if m.cross {
        '×'
    } else if right {
        '▶'
    } else {
        '◄'
    };
    canvas.set(
        if right { target - 1 } else { target + 1 },
        arrow_y,
        head,
        Role::Edge,
    );
    if let Some(text) = &m.text {
        let span = hi - lo - 1;
        let text = fit_label(text, span.max(1));
        canvas.text_over_edges(
            &text,
            lo + 1 + span.saturating_sub(string_width(&text)) / 2,
            row,
            Role::Text,
        );
    }
}
