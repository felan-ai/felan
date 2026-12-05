use crate::{
    Art, Role,
    canvas::Canvas,
    graph::MAX_EDGES,
    labels::{MAX_LABEL, decode_html_entities, fit_label, trim},
    layout::MAX_CANVAS_CELLS,
    statements::first_word,
    string_width,
};

#[derive(Default)]
struct Row {
    period: String,
    event: String,
    section: bool,
}

pub(crate) fn render(statements: &[&str]) -> Option<Art> {
    let mut title = None;
    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    let mut last_period = false;
    for &st in &statements[1..] {
        if rows.len() >= MAX_EDGES {
            warnings.push(format!(
                "diagram truncated: event cap ({MAX_EDGES}) reached"
            ));
            break;
        }
        let first = first_word(st);
        let rest = trim(&st[first.len()..]);
        match first.to_lowercase().as_str() {
            "title" => title = (!rest.is_empty()).then_some(rest),
            "section" => {
                rows.push(Row {
                    event: clean(rest),
                    section: true,
                    ..Row::default()
                });
                last_period = false;
            }
            _ => {
                let mut parts = st.split(':').map(clean);
                let period = parts.next().unwrap_or_default();
                let events: Vec<_> = parts.collect();
                if period.is_empty() && !events.is_empty() && last_period {
                    rows.extend(events.into_iter().map(|event| Row {
                        event,
                        ..Row::default()
                    }));
                } else if period.is_empty() || events.iter().any(String::is_empty) {
                    warnings.push(format!("dropped, unreadable statement: \"{st}\""));
                } else {
                    let mut events = events.into_iter();
                    rows.push(Row {
                        period,
                        event: events.next().unwrap_or_default(),
                        section: false,
                    });
                    rows.extend(events.map(|event| Row {
                        event,
                        ..Row::default()
                    }));
                    last_period = true;
                }
            }
        }
    }
    let period_w = rows.iter().map(|r| string_width(&r.period)).max()?;
    let top = usize::from(title.is_some());
    let w = rows
        .iter()
        .map(|r| string_width(&r.event) + if r.section { 0 } else { period_w + 3 })
        .max()?
        .max(title.map_or(0, |t| string_width(t) + 6));
    let h = top + rows.len();
    if w.saturating_mul(h) > MAX_CANVAS_CELLS {
        return None;
    }
    let mut canvas = Canvas::new(w, h);
    if let Some(title) = title {
        let text = format!(" {title} ");
        let tw = string_width(&text);
        let x = w.saturating_sub(tw + 4) / 2;
        canvas.text("──", x, 0, Role::Edge);
        canvas.text(&text, x + 2, 0, Role::Title);
        canvas.text("──", x + 2 + tw, 0, Role::Edge);
    }
    for (i, row) in rows.into_iter().enumerate() {
        let y = top + i;
        if row.section {
            canvas.text(&row.event, 0, y, Role::Title);
        } else {
            canvas.text(&row.period, 0, y, Role::Text);
            if !row.event.is_empty() {
                canvas.text("─", period_w + 1, y, Role::Edge);
                canvas.text(&row.event, period_w + 3, y, Role::EdgeLabel);
            }
        }
    }
    let mut art = canvas.into_art();
    art.warnings = warnings;
    Some(art)
}

fn clean(s: &str) -> String {
    fit_label(&decode_html_entities(trim(s)), MAX_LABEL).into_owned()
}
