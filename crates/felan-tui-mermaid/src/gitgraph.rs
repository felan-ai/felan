use std::sync::LazyLock;

use regex::Regex;

use crate::{
    Art, Role,
    canvas::{Canvas, D, U},
    graph::MAX_EDGES,
    labels::{MAX_LABEL, clean_label, fit_label, trim},
    layout::MAX_CANVAS_CELLS,
    statements::first_word,
    string_width,
};

struct Commit {
    lane: usize,
    id: String,
    tag: Option<String>,
    merged: Option<usize>,
}

struct Branch<'a> {
    name: &'a str,
    fork: Option<usize>,
    head: Option<usize>,
}

enum Row {
    Commit(usize),
    Connector {
        parent: usize,
        lane: usize,
        open: bool,
    },
}

pub(crate) fn render(statements: &[&str]) -> Option<Art> {
    let mut branches = vec![Branch {
        name: "main",
        fork: None,
        head: None,
    }];
    let mut commits = Vec::new();
    let mut warnings = Vec::new();
    let mut current = 0;
    let mut next = 0;
    let mut auto_id = || {
        let id = format!("c{next}");
        next += 1;
        id
    };
    for &st in &statements[1..] {
        if commits.len() >= MAX_EDGES {
            warnings.push(format!(
                "diagram truncated: commit cap ({MAX_EDGES}) reached"
            ));
            break;
        }
        let first = first_word(st);
        let rest = trim(&st[first.len()..]);
        let mut commit = |id, tag, merged| {
            branches[current].head = Some(commits.len());
            commits.push(Commit {
                lane: current,
                id,
                tag,
                merged,
            });
        };
        match first.to_lowercase().as_str() {
            "commit" => {
                let (id, tag) = commit_attrs(rest);
                commit(id.unwrap_or_else(&mut auto_id), tag, None);
            }
            "cherry-pick" => {
                let (id, tag) = commit_attrs(rest);
                commit(
                    id.map_or_else(&mut auto_id, |id| format!("⟲ {id}")),
                    tag,
                    None,
                );
            }
            "merge" => {
                let (name, after) = name_token(rest);
                if let Some(lane) = branches
                    .iter()
                    .position(|b| Some(b.name) == name)
                    .filter(|&lane| lane != current)
                {
                    let (id, tag) = commit_attrs(after);
                    branches[current].head = Some(commits.len());
                    commits.push(Commit {
                        lane: current,
                        id: id.unwrap_or_default(),
                        tag,
                        merged: Some(lane),
                    });
                } else {
                    drop_statement(&mut warnings, st);
                }
            }
            "branch" => {
                let base = &branches[current];
                let (name, _) = name_token(rest);
                if let (Some(name), Some(fork)) = (name, base.head.or(base.fork))
                    && !branches.iter().any(|b| b.name == name)
                {
                    branches.push(Branch {
                        name,
                        fork: Some(fork),
                        head: None,
                    });
                    current = branches.len() - 1;
                } else {
                    drop_statement(&mut warnings, st);
                }
            }
            "checkout" | "switch" => {
                let (name, _) = name_token(rest);
                if let Some(lane) = branches.iter().position(|b| Some(b.name) == name) {
                    current = lane;
                } else {
                    drop_statement(&mut warnings, st);
                }
            }
            _ => drop_statement(&mut warnings, st),
        }
    }
    if commits.is_empty() {
        return None;
    }
    let mut art = layout(&branches, &commits)?.into_art();
    art.warnings = warnings;
    Some(art)
}

fn drop_statement(warnings: &mut Vec<String>, st: &str) {
    warnings.push(format!("dropped, unreadable statement: \"{st}\""));
}

fn name_token(body: &str) -> (Option<&str>, &str) {
    if let Some((name, after)) = body.strip_prefix('"').and_then(|s| s.split_once('"')) {
        return (Some(name), after);
    }
    let word = first_word(body);
    ((!word.is_empty()).then_some(word), &body[word.len()..])
}

fn commit_attrs(s: &str) -> (Option<String>, Option<String>) {
    static ATTR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i-u:(id|tag))[\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]*:[\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]*"([^"]*)""#).expect("valid attribute pattern")
    });
    let mut result = (None, None);
    for capture in ATTR.captures_iter(s) {
        let value = fit_label(&clean_label(&capture[2]), MAX_LABEL).into_owned();
        if capture[1].eq_ignore_ascii_case("id") {
            result.0 = Some(value);
        } else {
            result.1 = Some(value);
        }
    }
    result
}

fn layout(branches: &[Branch<'_>], commits: &[Commit]) -> Option<Canvas> {
    let mut used = vec![false; branches.len()];
    used[0] = true;
    for c in commits {
        used[c.lane] = true;
        if let Some(lane) = c.merged {
            used[lane] = true;
        }
    }
    let mut forks = vec![Vec::new(); commits.len()];
    for (lane, b) in branches.iter().enumerate().skip(1).rev() {
        if used[lane]
            && let Some(fork) = b.fork
        {
            forks[fork].push(lane);
        }
    }
    let mut rows = Vec::new();
    for (i, c) in commits.iter().enumerate().rev() {
        rows.push(Row::Commit(i));
        if let Some(lane) = c.merged {
            rows.push(Row::Connector {
                parent: c.lane,
                lane,
                open: true,
            });
        }
        if let Some(fork) = i.checked_sub(1) {
            for &lane in &forks[fork] {
                rows.push(Row::Connector {
                    parent: commits[fork].lane,
                    lane,
                    open: false,
                });
            }
        }
    }
    let graph_w = branches.len() * 2;
    let labels: Vec<Vec<_>> = commits
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let mut parts = Vec::new();
            let branch = &branches[c.lane];
            if !c.id.is_empty() {
                parts.push((c.id.clone(), Role::Text));
            }
            if branch.head == Some(i) {
                parts.push((format!("({})", branch.name), Role::EdgeLabel));
            }
            if let Some(tag) = &c.tag {
                parts.push((format!("[{tag}]"), Role::EdgeLabel));
            }
            if let Some(lane) = c.merged {
                parts.push((format!("⇐ {}", branches[lane].name), Role::EdgeLabel));
            }
            parts
        })
        .collect();
    let label_w = labels
        .iter()
        .map(|parts| {
            parts
                .iter()
                .map(|(s, _)| string_width(s) + 1)
                .sum::<usize>()
                .saturating_sub(1)
        })
        .max()
        .unwrap_or_default()
        .max(1);
    let w = graph_w + label_w;
    if w.saturating_mul(rows.len()) > MAX_CANVAS_CELLS {
        return None;
    }
    let mut canvas = Canvas::new(w, rows.len());
    let mut live = vec![false; branches.len()];
    for (y, row) in rows.into_iter().enumerate() {
        match row {
            Row::Commit(i) => {
                let lane = commits[i].lane;
                live[lane] = true;
                for (j, &active) in live.iter().enumerate() {
                    if active && j != lane {
                        canvas.add_bits(j * 2, y, U | D);
                    }
                }
                canvas.set(lane * 2, y, '●', Role::Edge);
                let mut x = graph_w;
                for (text, role) in &labels[i] {
                    canvas.text(text, x, y, *role);
                    x += string_width(text) + 1;
                }
            }
            Row::Connector { parent, lane, open } => {
                let rejoins = open && live[lane];
                if open {
                    live[lane] = true;
                }
                for (other, &active) in live.iter().enumerate() {
                    if active && other != parent && other != lane {
                        canvas.add_bits(other * 2, y, U | D);
                    }
                }
                canvas.add_bits(parent * 2, y, D | if open || live[parent] { U } else { 0 });
                live[parent] = true;
                canvas.seg_h(y, parent * 2, lane * 2);
                canvas.add_bits(
                    lane * 2,
                    y,
                    (if open { D } else { U }) | (if rejoins { U } else { 0 }),
                );
                if !open {
                    live[lane] = false;
                }
            }
        }
    }
    canvas.finalize_mask();
    Some(canvas)
}
