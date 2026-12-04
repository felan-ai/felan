use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use crate::{
    Role,
    canvas::{Canvas, D, L, R, STY_DOT, STY_SOLID, STY_THICK, U},
    graph::{Dir, Edge, Graph, Head, LineKind, Node, Shape},
    labels::{MAX_LABEL, MAX_LINES, WRAP_WIDTH, fit_label, wrap_label},
    width::{measured, string_width},
};

pub(crate) const MAX_CANVAS_CELLS: usize = 1 << 21;

#[derive(Clone, Copy, Default)]
pub(crate) struct Placed {
    pub(crate) x: usize,
    pub(crate) y: usize,
    pub(crate) w: usize,
    pub(crate) h: usize,
    cx: usize,
    cy: usize,
}

impl Placed {
    pub(crate) fn new(x: usize, y: usize, w: usize, h: usize) -> Self {
        Self {
            x,
            y,
            w,
            h,
            cx: x + w / 2,
            cy: y + h / 2,
        }
    }
    fn right(self) -> usize {
        self.x + self.w - 1
    }
    fn bottom(self) -> usize {
        self.y + self.h - 1
    }
}

#[derive(Clone, Copy)]
struct Size {
    w: usize,
    h: usize,
    extra_h: usize,
    self_label_w: usize,
}

impl Size {
    fn layout_w(self) -> usize {
        self.w
            + if self.self_label_w > 0 {
                2 * (self.self_label_w + 3)
            } else {
                0
            }
    }
    fn layout_h(self) -> usize {
        self.h + self.extra_h
    }
}

fn compute_ranks(n: usize, edges: &[Edge]) -> Vec<usize> {
    fn visit(
        u: usize,
        children: &[Vec<usize>],
        color: &mut [u8],
        dag: &mut [Vec<usize>],
        order: &mut Vec<usize>,
    ) {
        color[u] = 1;
        for &v in &children[u] {
            if color[v] == 1 {
                continue;
            }
            dag[u].push(v);
            if color[v] == 0 {
                visit(v, children, color, dag, order);
            }
        }
        color[u] = 2;
        order.push(u);
    }

    let mut children = vec![Vec::new(); n];
    let mut indegree = vec![0; n];
    for e in edges.iter().filter(|e| e.from != e.to) {
        children[e.from].push(e.to);
        indegree[e.to] += 1;
    }
    let mut order = Vec::new();
    let mut color = vec![0; n];
    let mut dag = vec![Vec::new(); n];
    for start in (0..n).filter(|&i| indegree[i] == 0).chain(0..n) {
        if color[start] == 0 {
            visit(start, &children, &mut color, &mut dag, &mut order);
        }
    }
    let mut ranks = vec![0; n];
    for &u in order.iter().rev() {
        for &v in &dag[u] {
            ranks[v] = ranks[v].max(ranks[u] + 1);
        }
    }
    ranks
}

fn neighbors(ranks: &[usize], edges: &[Edge]) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
    let mut parents = vec![Vec::new(); ranks.len()];
    let mut children = vec![Vec::new(); ranks.len()];
    for e in edges.iter().filter(|e| ranks[e.to] > ranks[e.from]) {
        parents[e.to].push(e.from);
        children[e.from].push(e.to);
    }
    (parents, children)
}

fn mean<T: Copy + Into<f64>>(v: usize, neighbors: &[Vec<usize>], pos: &[T]) -> f64 {
    if neighbors[v].is_empty() {
        pos[v].into()
    } else {
        neighbors[v].iter().map(|&u| pos[u].into()).sum::<f64>() / neighbors[v].len() as f64
    }
}

fn order_ranks(by_rank: &mut [Vec<usize>], edges: &[Edge], ranks: &[usize]) {
    if by_rank.len() < 2 || ranks.len() < 3 {
        return;
    }
    let mut pos = vec![0u32; ranks.len()];
    fn reindex(row: &[usize], pos: &mut [u32]) {
        for (i, &v) in row.iter().enumerate() {
            pos[v] = i as u32;
        }
    }
    let adjacent: Vec<_> = edges
        .iter()
        .filter(|e| ranks[e.to] == ranks[e.from] + 1)
        .collect();
    let crossings = |pos: &[u32]| {
        let mut count = 0;
        for (i, a) in adjacent.iter().enumerate() {
            for b in &adjacent[i + 1..] {
                let from = pos[a.from].cmp(&pos[b.from]);
                let to = pos[a.to].cmp(&pos[b.to]);
                if ranks[a.from] == ranks[b.from] && from != to && !from.is_eq() && !to.is_eq() {
                    count += 1;
                }
            }
        }
        count
    };
    for row in by_rank.iter() {
        reindex(row, &mut pos);
    }
    let mut best_crossings = crossings(&pos);
    if best_crossings == 0 {
        return;
    }
    let mut best = by_rank.to_vec();
    let (parents, children) = neighbors(ranks, edges);
    let last = by_rank.len() - 1;
    for it in 0..8 {
        let rank_order: Box<dyn Iterator<Item = usize>> = if it % 2 == 0 {
            Box::new(1..=last)
        } else {
            Box::new((0..last).rev())
        };
        let neigh = if it % 2 == 0 { &parents } else { &children };
        for r in rank_order {
            by_rank[r].sort_by(|&a, &b| mean(a, neigh, &pos).total_cmp(&mean(b, neigh, &pos)));
            reindex(&by_rank[r], &mut pos);
        }
        let count = crossings(&pos);
        if count < best_crossings {
            best_crossings = count;
            best.clone_from_slice(by_rank);
        }
        if best_crossings == 0 {
            break;
        }
    }
    by_rank.clone_from_slice(&best);
}

fn assign_positions(
    by_rank: &[Vec<usize>],
    sizes: &[usize],
    sep: f64,
    edges: &[Edge],
    ranks: &[usize],
) -> Vec<usize> {
    let (parents, children) = neighbors(ranks, edges);
    let half = |v: usize| sizes[v] as f64 / 2.0;
    let mut pos = vec![0.0; ranks.len()];
    for row in by_rank {
        let mut x = 0.0;
        for &v in row {
            x += half(v);
            pos[v] = x;
            x += half(v) + sep;
        }
    }
    for it in 0..10 {
        let forward = it % 2 == 0;
        let neigh = if forward { &parents } else { &children };
        for r in 0..by_rank.len() {
            let row = &by_rank[if forward { r } else { by_rank.len() - 1 - r }];
            let desired: Vec<_> = row.iter().map(|&v| mean(v, neigh, &pos)).collect();
            let mut left = desired.clone();
            let mut right = desired;
            let next = |pos: f64, i: usize| pos + half(row[i - 1]) + sep + half(row[i]);
            for i in 1..row.len() {
                left[i] = left[i].max(next(left[i - 1], i));
            }
            for i in (1..row.len()).rev() {
                right[i - 1] = right[i - 1].min(right[i] - half(row[i]) - sep - half(row[i - 1]));
            }
            for (i, &v) in row.iter().enumerate() {
                pos[v] = (left[i] + right[i]) / 2.0;
            }
            for i in 1..row.len() {
                pos[row[i]] = pos[row[i]].max(next(pos[row[i - 1]], i));
            }
        }
    }
    let min_left = pos
        .iter()
        .enumerate()
        .map(|(i, x)| x - half(i))
        .reduce(f64::min)
        .unwrap_or_default();
    pos.into_iter()
        .map(|x| (x - min_left).round() as usize)
        .collect()
}

struct Track {
    span: (usize, usize),
    from: usize,
    to: usize,
    edge: usize,
    labeled: bool,
}

impl Track {
    fn new(index: usize, e: &Edge, a: usize, b: usize, labeled: bool) -> Self {
        Self {
            span: (a.min(b), a.max(b)),
            from: e.from,
            to: e.to,
            edge: index,
            labeled,
        }
    }
}

fn assign_tracks(
    mut spans: Vec<Track>,
    shortest_first: bool,
    slots: &mut [usize],
    base: usize,
) -> usize {
    spans.sort_by_key(|s| {
        (
            if shortest_first {
                s.span.1 - s.span.0
            } else {
                0
            },
            s.span,
            s.from,
            s.to,
            s.edge,
        )
    });
    let mut tracks: Vec<Vec<Track>> = Vec::new();
    for s in spans {
        let slot = tracks
            .iter()
            .position(|members| {
                members.iter().all(|m| {
                    m.span.1 + 2 <= s.span.0
                        || s.span.1 + 2 <= m.span.0
                        || ((m.from == s.from || m.to == s.to) && !m.labeled && !s.labeled)
                })
            })
            .unwrap_or(tracks.len());
        if slot == tracks.len() {
            tracks.push(Vec::new());
        }
        slots[s.edge] = base + slot;
        tracks[slot].push(s);
    }
    tracks.len()
}

fn adjacent_back(ranks: &[usize], e: &Edge) -> bool {
    ranks[e.from] == ranks[e.to] + 1
}
fn skip(ranks: &[usize], e: &Edge) -> bool {
    ranks[e.to] > ranks[e.from] + 1
}
fn adjacent(ranks: &[usize], e: &Edge) -> bool {
    ranks[e.to] == ranks[e.from] + 1
}

#[derive(Clone, Default)]
struct EdgePlan {
    entry: Option<usize>,
    straight: bool,
    label_left: bool,
}

struct Plan {
    w: usize,
    h: usize,
    placed: Vec<Placed>,
    band_end: Vec<usize>,
    buses: Vec<usize>,
    lanes: Vec<usize>,
    lane_base: usize,
    edge: Vec<EdgePlan>,
    approach: Vec<usize>,
}

fn bus_spans(
    edges: &[Edge],
    ranks: &[usize],
    centers: &[usize],
    rank: usize,
    vertical: bool,
) -> Vec<Track> {
    edges
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let (a, b) = (centers[e.from], centers[e.to]);
            let (f, t) = (ranks[e.from], ranks[e.to]);
            let cross = if vertical {
                f.abs_diff(t) == 1 && a.abs_diff(b) > 1
            } else {
                t == f + 1 && a != b
            };
            (cross && f.min(t) == rank).then(|| Track::new(i, e, a, b, false))
        })
        .collect()
}

fn lane_spans(
    edges: &[Edge],
    ranks: &[usize],
    placed: &[Placed],
    edge_plan: &[EdgePlan],
    vertical: bool,
) -> Vec<Track> {
    edges
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            if e.from == e.to
                || adjacent(ranks, e)
                || (vertical && adjacent_back(ranks, e))
                || edge_plan[i].straight
            {
                return None;
            }
            let axis = |j: usize| if vertical { placed[j].cy } else { placed[j].cx };
            Some(Track::new(
                i,
                e,
                axis(e.from),
                axis(e.to),
                e.label.is_some() || e.has_cards(),
            ))
        })
        .collect()
}

fn edge_label_width(e: &Edge) -> Option<usize> {
    [e.label.as_deref(), e.card_to.as_deref()]
        .into_iter()
        .flatten()
        .map(|s| string_width(s).min(MAX_LABEL))
        .max()
}

fn top_entries(
    edges: &[Edge],
    ranks: &[usize],
    sizes: &[Size],
    centers: &[usize],
) -> Vec<EdgePlan> {
    let mut plans = vec![EdgePlan::default(); edges.len()];
    let left = |j: usize| centers[j].saturating_sub(sizes[j].w / 2);
    let right = |j| left(j) + sizes[j].w - 1;
    let mut skips_into = vec![Vec::new(); ranks.len()];
    let mut forwards_into = vec![Vec::new(); ranks.len()];
    for (i, e) in edges.iter().enumerate() {
        if skip(ranks, e) {
            skips_into[e.to].push(i);
        } else if adjacent(ranks, e) {
            forwards_into[e.to].push(i);
        }
    }
    for (t, skips) in skips_into.iter().enumerate().filter(|(_, s)| !s.is_empty()) {
        let fwds = &forwards_into[t];
        let (cx, left, right) = (centers[t], left(t), right(t));
        let has_fwd = !fwds.is_empty();
        let aligned = fwds
            .iter()
            .any(|&i| centers[edges[i].from].abs_diff(cx) <= 1);
        let spread_l = if aligned { cx } else { left };
        let slots = skips.len() + usize::from(has_fwd && !aligned);
        let slot = |i| spread_l + ((right - spread_l) * (i + 1) + slots.div_ceil(2)) / (slots + 1);
        let mut items = Vec::new();
        if has_fwd {
            items.push((
                if aligned { cx } else { slot(0) },
                fwds.iter()
                    .filter_map(|&i| edge_label_width(&edges[i]))
                    .max(),
                None,
            ));
        }
        for (j, &i) in skips.iter().enumerate() {
            items.push((
                slot(j + usize::from(has_fwd && !aligned)),
                edge_label_width(&edges[i]),
                Some(i),
            ));
        }
        let mut cursor = left;
        let mut positions = Vec::new();
        for (i, &(slot, width, _)) in items.iter().enumerate() {
            let x = slot.max(cursor);
            if x >= right {
                break;
            }
            let next = items.get(i + 1).map_or(usize::MAX, |item| item.0);
            let label_left = width.is_some_and(|w| x + w + 2 > next && x - cursor >= w);
            cursor = x
                + 2
                + if label_left {
                    0
                } else {
                    width.unwrap_or_default()
                };
            positions.push((x, label_left));
        }
        if positions.len() == items.len() {
            for ((_, _, si), (x, label_left)) in items.into_iter().zip(positions) {
                for &i in si
                    .as_slice()
                    .iter()
                    .chain(fwds.iter().filter(|_| si.is_none()))
                {
                    plans[i].entry = Some(x);
                    plans[i].label_left = label_left;
                }
            }
        } else {
            let reach = fwds
                .iter()
                .filter_map(|&i| edge_label_width(&edges[i]))
                .map(|w| cx + 1 + w)
                .max()
                .unwrap_or(cx);
            for &i in skips {
                let capped = (reach + 2).min(right - 1);
                if capped > reach {
                    plans[i].entry = Some(capped);
                } else {
                    plans[i].entry = Some((left + 1).max(cx.saturating_sub(2)));
                    plans[i].label_left = true;
                }
            }
        }
    }
    for (i, e) in edges.iter().enumerate().filter(|(_, e)| skip(ranks, e)) {
        if let Some(x) = plans[i].entry {
            plans[i].straight = (0..ranks.len()).all(|j| {
                ranks[j] <= ranks[e.from] || ranks[j] >= ranks[e.to] || x < left(j) || x > right(j)
            });
        }
    }
    plans
}

fn place_td(edges: &[Edge], ranks: &[usize], by_rank: &[Vec<usize>], sizes: &[Size]) -> Plan {
    let centers = assign_positions(
        by_rank,
        &sizes.iter().map(|s| s.layout_w()).collect::<Vec<_>>(),
        3.0,
        edges,
        ranks,
    );
    let edge = top_entries(edges, ranks, sizes, &centers);
    let mut buses = vec![0; edges.len()];
    let mut bus_tracks = vec![0; by_rank.len()];
    let last = by_rank.len() - 1;
    for (r, tracks) in bus_tracks.iter_mut().enumerate().take(last) {
        let mut spans = bus_spans(edges, ranks, &centers, r, true);
        for (i, e) in edges
            .iter()
            .enumerate()
            .filter(|(_, e)| skip(ranks, e) && ranks[e.from] == r)
        {
            let end = if edge[i].straight {
                edge[i].entry.unwrap_or_default()
            } else {
                1 << 29
            };
            spans.push(Track::new(i, e, centers[e.from], end, false));
        }
        if spans.is_empty() {
            continue;
        }
        let (back, fwd): (Vec<_>, Vec<_>) = spans
            .into_iter()
            .partition(|s| adjacent_back(ranks, &edges[s.edge]));
        let base = usize::from(
            edges
                .iter()
                .any(|e| adjacent_back(ranks, e) && ranks[e.to] == r),
        );
        let back = assign_tracks(back, false, &mut buses, base);
        let fwd = assign_tracks(fwd, false, &mut buses, base + back);
        *tracks = base + back + fwd;
    }
    let mut enters = vec![false; by_rank.len()];
    for (i, e) in edges.iter().enumerate().filter(|(_, e)| skip(ranks, e)) {
        if !edge[i].straight {
            enters[ranks[e.to]] = true;
        }
    }
    let rank_h: Vec<_> = by_rank
        .iter()
        .map(|row| row.iter().map(|&i| sizes[i].layout_h()).max().unwrap_or(3))
        .collect();
    let min_gap = if edges.iter().any(Edge::has_cards) {
        3
    } else {
        2
    };
    let mut rank_y = vec![0; by_rank.len()];
    for r in 1..=last {
        rank_y[r] = rank_y[r - 1]
            + rank_h[r - 1]
            + (bus_tracks[r - 1] + 1 + usize::from(enters[r])).max(min_gap);
    }
    let h = rank_y[last] + rank_h[last];
    let mut placed = vec![Placed::default(); ranks.len()];
    let mut diagram_w = 1;
    for (i, &r) in ranks.iter().enumerate() {
        let s = sizes[i];
        let x = centers[i].saturating_sub(s.w / 2);
        let y = rank_y[r] + (rank_h[r] - s.layout_h()) / 2;
        placed[i] = Placed {
            cx: centers[i],
            ..Placed::new(x, y, s.w, s.h)
        };
        diagram_w = diagram_w.max(
            x + s.w
                + if s.extra_h > 0 && s.self_label_w > 0 {
                    2 + s.self_label_w
                } else {
                    0
                },
        );
    }
    let mut w = diagram_w;
    for e in edges.iter().filter(|e| e.from != e.to) {
        if adjacent(ranks, e) {
            if let Some(lw) = edge_label_width(e) {
                w = w.max(placed[e.to].cx + 2 + lw);
            }
            if let Some(card) = &e.card_from {
                w = w.max(placed[e.from].cx + 2 + string_width(card));
            }
        } else if let Some(text) = e.text() {
            let lw = string_width(&text).min(MAX_LABEL);
            w = w.max(if adjacent_back(ranks, e) {
                placed[e.to].cx + 2 + lw
            } else {
                diagram_w + lw + 1
            });
        }
    }
    let mut lanes = vec![0; edges.len()];
    let lane_base = w + 1;
    let count = assign_tracks(
        lane_spans(edges, ranks, &placed, &edge, true),
        true,
        &mut lanes,
        0,
    );
    if count > 0 {
        w += 1 + count;
    }
    let band_end = rank_y.iter().zip(rank_h).map(|(y, h)| y + h).collect();
    let approach = rank_y.into_iter().map(|y| y.saturating_sub(2)).collect();
    Plan {
        w,
        h,
        placed,
        band_end,
        buses,
        lanes,
        lane_base,
        edge,
        approach,
    }
}

fn place_lr(edges: &[Edge], ranks: &[usize], by_rank: &[Vec<usize>], sizes: &[Size]) -> Plan {
    let col_w: Vec<_> = by_rank
        .iter()
        .map(|row| row.iter().map(|&i| sizes[i].w).max().unwrap_or_default())
        .collect();
    let centers = assign_positions(
        by_rank,
        &sizes.iter().map(|s| s.layout_h()).collect::<Vec<_>>(),
        1.0,
        edges,
        ranks,
    );
    let mut stub_rows = HashSet::new();
    for e in edges.iter().filter(|e| ranks[e.from] > ranks[e.to]) {
        let t = e.to;
        stub_rows.insert(centers[t].saturating_sub(sizes[t].layout_h() / 2) + sizes[t].h);
    }
    let mut edge = vec![EdgePlan::default(); edges.len()];
    let mut band_label = vec![0; by_rank.len()];
    for (i, e) in edges.iter().enumerate() {
        let row = centers[e.to];
        if skip(ranks, e) {
            edge[i].straight = !stub_rows.contains(&row)
                && ranks.iter().enumerate().all(|(j, &rank)| {
                    rank <= ranks[e.from]
                        || rank >= ranks[e.to]
                        || centers[j].abs_diff(row) > sizes[j].layout_h() / 2
                });
        }
        if edge[i].straight || adjacent(ranks, e) {
            let verb = e
                .label
                .as_deref()
                .map_or(0, |s| string_width(s).min(MAX_LABEL));
            let cards: usize = [e.card_from.as_deref(), e.card_to.as_deref()]
                .into_iter()
                .flatten()
                .map(|s| string_width(s) + 1)
                .sum();
            band_label[ranks[e.from]] = band_label[ranks[e.from]].max(verb + cards);
        }
    }
    let last = by_rank.len() - 1;
    let mut buses = vec![0; edges.len()];
    let mut rank_x = vec![0; by_rank.len()];
    for r in 0..last {
        let mut spans = bus_spans(edges, ranks, &centers, r, false);
        for (i, e) in edges
            .iter()
            .enumerate()
            .filter(|(i, e)| edge[*i].straight && ranks[e.from] == r)
        {
            spans.push(Track::new(i, e, centers[e.from], centers[e.to], false));
        }
        let tracks = assign_tracks(spans, false, &mut buses, 0);
        rank_x[r + 1] = rank_x[r] + col_w[r] + 4.max(band_label[r] + 3).max(tracks + 1);
    }
    let tail = by_rank[last]
        .iter()
        .filter_map(|&i| (sizes[i].self_label_w > 0).then_some(2 + sizes[i].self_label_w))
        .max()
        .unwrap_or_default();
    let w = rank_x[last] + col_w[last] + tail;
    let mut placed = vec![Placed::default(); ranks.len()];
    let mut h = 1;
    for (i, &r) in ranks.iter().enumerate() {
        let s = sizes[i];
        let y = centers[i].saturating_sub(s.layout_h() / 2);
        placed[i] = Placed::new(rank_x[r], y, s.w, s.h);
        h = h.max(y + s.layout_h());
    }
    let mut lanes = vec![0; edges.len()];
    let lane_base = h + 1;
    let count = assign_tracks(
        lane_spans(edges, ranks, &placed, &edge, false),
        true,
        &mut lanes,
        0,
    );
    if count > 0 {
        h += 1 + count;
    }
    let band_end = rank_x.iter().zip(col_w).map(|(x, w)| x + w).collect();
    Plan {
        w,
        h,
        placed,
        band_end,
        buses,
        lanes,
        lane_base,
        edge,
        approach: Vec::new(),
    }
}

fn consolidate_edge_labels(edges: &mut [Edge]) {
    let mut first: HashMap<(usize, usize), usize> = HashMap::new();
    for i in 0..edges.len() {
        let e = &edges[i];
        if e.from == e.to {
            continue;
        }
        let first = *first.entry((e.from, e.to)).or_insert(i);
        if first != i
            && let Some(label) = edges[i].label.take()
        {
            if let Some(head) = &mut edges[first].label {
                head.push_str(" / ");
                head.push_str(&label);
            } else {
                edges[first].label = Some(label);
            }
        }
    }
}

fn layout_canvas(
    nodes: &[Node],
    edges: &mut [Edge],
    dir: Dir,
    frames: &[Option<Canvas>],
) -> Option<Canvas> {
    if nodes.is_empty() {
        return None;
    }
    consolidate_edge_labels(edges);
    let ranks = compute_ranks(nodes.len(), edges);
    let mut by_rank = vec![Vec::new(); 1 + ranks.iter().copied().max()?];
    for (i, &r) in ranks.iter().enumerate() {
        by_rank[r].push(i);
    }
    order_ranks(&mut by_rank, edges, &ranks);
    let vertical = matches!(dir, Dir::Down | Dir::Up);
    let mut in_lane = vec![false; nodes.len()];
    for e in edges.iter().filter(|e| {
        e.from != e.to && !adjacent(&ranks, e) && !(vertical && adjacent_back(&ranks, e))
    }) {
        in_lane[e.from] = true;
        in_lane[e.to] = true;
    }
    for row in &mut by_rank {
        row.sort_by_key(|&i| in_lane[i]);
    }
    let wrapped: Vec<_> = nodes
        .iter()
        .map(|node| wrap_label(&node.label, WRAP_WIDTH, MAX_LINES))
        .collect();
    let mut sizes: Vec<_> = wrapped
        .iter()
        .enumerate()
        .map(|(i, lines)| {
            let (w, h) = match frames.get(i).and_then(Option::as_ref) {
                Some(frame) => (
                    (frame.w + 2).max(string_width(&fit_label(&nodes[i].label, WRAP_WIDTH)) + 4),
                    frame.h + 2,
                ),
                None if !nodes[i].sections.is_empty() => {
                    let sections = &nodes[i].sections;
                    let width = sections
                        .iter()
                        .flatten()
                        .map(|s| string_width(s))
                        .max()
                        .unwrap_or(1)
                        .max(1)
                        + 4;
                    let height = sections.iter().map(Vec::len).sum::<usize>()
                        + sections
                            .iter()
                            .filter(|s| !s.is_empty())
                            .count()
                            .saturating_sub(1)
                        + 2;
                    (width, height)
                }
                None => (
                    lines
                        .iter()
                        .map(|s| string_width(s))
                        .max()
                        .unwrap_or(1)
                        .max(1)
                        + 4,
                    lines.len() + 2,
                ),
            };
            Size {
                w,
                h,
                extra_h: 0,
                self_label_w: 0,
            }
        })
        .collect();
    for e in edges.iter().filter(|e| e.from == e.to) {
        let s = &mut sizes[e.from];
        s.extra_h = 2;
        s.w = s.w.max(7);
        s.self_label_w = s
            .self_label_w
            .max(e.text().map_or(0, |s| string_width(&s).min(MAX_LABEL)));
    }
    let plan = if vertical {
        place_td(edges, &ranks, &by_rank, &sizes)
    } else {
        place_lr(edges, &ranks, &by_rank, &sizes)
    };
    if plan.w * plan.h > MAX_CANVAS_CELLS {
        return None;
    }
    let mut canvas = Canvas::new(plan.w, plan.h);
    for (i, node) in nodes.iter().enumerate() {
        canvas.cur_tag = (!node.classes.is_empty()).then(|| Rc::from(node.classes.join(" ")));
        canvas.cur_href = node.href.as_deref().map(Rc::from);
        let p = plan.placed[i];
        let mirrored = dir == Dir::Up;
        if let Some(sub) = frames.get(i).and_then(Option::as_ref) {
            draw_box(&mut canvas, p, &[], Shape::Rect, false);
            if !node.label.is_empty() {
                let title = fit_label(&node.label, p.w.saturating_sub(4));
                canvas.text_over_edges(
                    &format!(" {title} "),
                    p.x + 1,
                    if mirrored { p.bottom() } else { p.y },
                    Role::Text,
                );
            }
            canvas.blit(
                sub,
                p.x + 1 + (p.w - 2 - sub.w) / 2,
                p.y + 1 + (p.h - 2 - sub.h) / 2,
            );
        } else if !node.sections.is_empty() {
            draw_compartments(&mut canvas, p, &node.sections, mirrored);
        } else {
            draw_box(&mut canvas, p, &wrapped[i], node.shape, mirrored);
        }
    }
    canvas.cur_tag = None;
    canvas.cur_href = None;
    draw_edges(&mut canvas, edges, &ranks, &plan, vertical);
    canvas.finalize_mask();
    Some(canvas)
}

pub(crate) fn draw_box(
    canvas: &mut Canvas,
    p: Placed,
    lines: &[String],
    shape: Shape,
    mirrored: bool,
) {
    let (rt, bot) = (p.right(), p.bottom());
    let [tl, tr, bl, br] = match shape {
        Shape::Rect => ['┌', '┐', '└', '┘'],
        Shape::Round => ['╭', '╮', '╰', '╯'],
        Shape::Diamond => ['╔', '╗', '╚', '╝'],
    };
    for (x, y, glyph) in [(p.x, p.y, tl), (rt, p.y, tr), (p.x, bot, bl), (rt, bot, br)] {
        canvas.set(x, y, glyph, Role::Border);
    }
    for x in p.x + 1..rt {
        for y in [p.y, bot] {
            if matches!(shape, Shape::Diamond) {
                canvas.set(x, y, '═', Role::Border);
            } else {
                canvas.add_role_bits(x, y, L | R, Role::Border);
            }
        }
    }
    for y in p.y + 1..bot {
        for x in [p.x, rt] {
            if matches!(shape, Shape::Diamond) {
                canvas.set(x, y, '║', Role::Border);
            } else {
                canvas.add_role_bits(x, y, U | D, Role::Border);
            }
        }
    }
    canvas.fill_occupied(p.x, p.y, p.w, p.h);
    let inner = p.w.saturating_sub(4).max(1);
    for (i, _) in lines.iter().enumerate() {
        let line = &lines[if mirrored { lines.len() - 1 - i } else { i }];
        let txt = fit_label(line, inner);
        let x = p.x + 2 + inner.saturating_sub(string_width(&txt)) / 2;
        canvas.text(&txt, x, p.y + 1 + i, Role::Text);
    }
}

fn draw_compartments(canvas: &mut Canvas, p: Placed, sections: &[Vec<String>], mirrored: bool) {
    draw_box(canvas, p, &[], Shape::Rect, false);
    let inner = p.w.saturating_sub(4).max(1);
    let mut rows = Vec::new();
    for (i, section) in sections.iter().enumerate().filter(|(_, s)| !s.is_empty()) {
        if !rows.is_empty() {
            rows.push(None);
        }
        rows.extend(
            section
                .iter()
                .map(|line| Some((fit_label(line, inner), i == 0))),
        );
    }
    if mirrored {
        rows.reverse();
    }
    for (row, item) in rows.into_iter().enumerate() {
        let y = p.y + 1 + row;
        if let Some((text, centered)) = item {
            let x = p.x
                + 2
                + if centered {
                    inner.saturating_sub(string_width(&text)) / 2
                } else {
                    0
                };
            canvas.text_over_edges(&text, x, y, Role::Text);
        } else {
            canvas.set(p.x, y, '├', Role::Border);
            for x in p.x + 1..p.right() {
                canvas.set(x, y, '─', Role::Border);
            }
            canvas.set(p.right(), y, '┤', Role::Border);
        }
    }
}

fn head_glyph(head: Head, arrow: char) -> char {
    match head {
        Head::Circle => 'o',
        Head::Cross => '×',
        Head::DiamondFill => '◆',
        Head::DiamondOpen => '◇',
        Head::Triangle => match arrow {
            '▼' => '▽',
            '▲' => '△',
            '◄' => '◁',
            '▶' => '▷',
            _ => arrow,
        },
        _ => arrow,
    }
}

fn head(canvas: &mut Canvas, x: usize, y: usize, head: Head, arrow: char, bits: u8) {
    if head == Head::None {
        canvas.add_bits(x, y, bits);
    } else {
        canvas.set(x, y, head_glyph(head, arrow), Role::Edge);
    }
}

fn tail(canvas: &mut Canvas, x: usize, y: usize, head: Head, arrow: char) {
    if head != Head::None {
        canvas.set(x, y, head_glyph(head, arrow), Role::Edge);
    }
}

fn route_self(canvas: &mut Canvas, p: Placed, edge: &Edge) {
    let bottom = p.bottom();
    let exit_x = p.cx + 1;
    let ret_x = p.right() - 1;
    if ret_x <= exit_x || bottom + 2 >= canvas.h {
        return;
    }
    let [v, h, bl, br] = match edge.line {
        LineKind::Dotted => ['╎', '╌', '╰', '╯'],
        LineKind::Thick => ['┃', '━', '┗', '┛'],
        LineKind::Solid => ['│', '─', '╰', '╯'],
    };
    canvas.junction(exit_x, bottom, D);
    canvas.set(exit_x, bottom + 1, v, Role::Edge);
    canvas.set(exit_x, bottom + 2, bl, Role::Edge);
    for x in exit_x + 1..ret_x {
        canvas.set(x, bottom + 2, h, Role::Edge);
    }
    canvas.set(ret_x, bottom + 2, br, Role::Edge);
    canvas.set(ret_x, bottom + 1, head_glyph(edge.head_to, '▲'), Role::Edge);
    if let Some(label) = edge.text() {
        place_label(canvas, &label, bottom + 1, p.x + p.w + 1);
    }
}

fn route_td_forward(
    canvas: &mut Canvas,
    from: Placed,
    to: Placed,
    e: &Edge,
    bus: usize,
    plan: &EdgePlan,
) {
    let tx = plan.entry.unwrap_or(to.cx);
    let bx = if from.cx.abs_diff(tx) <= 1 {
        tx
    } else {
        from.cx
    };
    let (by, hy) = (from.bottom(), to.y - 1);
    canvas.junction(bx, by, D);
    canvas.seg_v(bx, by, bus);
    if bx != tx {
        canvas.seg_h(bus, bx, tx);
    }
    canvas.seg_v(tx, bus, hy);
    head(canvas, tx, hy, e.head_to, '▼', U);
    tail(canvas, bx, by, e.head_from, '▲');
    if !e.has_cards() {
        if let Some(label) = &e.label {
            let x = if plan.label_left {
                tx.saturating_sub(string_width(label).min(MAX_LABEL))
            } else {
                tx + 1
            };
            place_label(canvas, label, hy, x);
        }
        return;
    }
    let src_row = by + 1;
    if let Some(card) = &e.card_from {
        place_label(canvas, card, src_row, bx + 1);
    }
    if let Some(card) = &e.card_to {
        place_label(canvas, card, hy, tx + 1);
    }
    if let Some(label) = &e.label {
        let mid = hy - 1;
        if mid > src_row {
            place_label(canvas, label, mid, if mid > bus { tx + 1 } else { bx + 1 });
        } else {
            place_label(
                canvas,
                label,
                hy,
                tx + 1 + e.card_to.as_deref().map_or(0, |s| string_width(s) + 1),
            );
        }
    }
}

fn route_td_back_adjacent(canvas: &mut Canvas, from: Placed, to: Placed, e: &Edge, bus: usize) {
    let tx = (to.right() - 1).min(to.cx + 2);
    let bx0 = (from.right() - 1).min(from.cx + 2);
    let bx = if bx0.abs_diff(tx) <= 1 { tx } else { bx0 };
    let hy = to.y + to.h;
    canvas.junction(bx, from.y, U);
    if bx == tx {
        canvas.seg_v(bx, hy, from.y);
    } else {
        canvas.seg_v(bx, bus, from.y);
        canvas.seg_h(bus, bx, tx);
        canvas.seg_v(tx, hy, bus);
    }
    head(canvas, tx, hy, e.head_to, '▲', D);
    tail(canvas, bx, from.y, e.head_from, '▼');
    if let Some(label) = e.text() {
        place_label(canvas, &label, hy, tx + 1);
    }
}

fn route_td_skip(
    canvas: &mut Canvas,
    from: Placed,
    to: Placed,
    e: &Edge,
    route: &EdgePlan,
    at: [usize; 3],
) {
    let [bus, lane, approach] = at;
    let bx = from.cx;
    let bottom = from.bottom();
    let entry = route.entry.unwrap_or(to.cx);
    canvas.junction(bx, bottom, D);
    canvas.seg_v(bx, bottom, bus);
    if route.straight {
        canvas.seg_h(bus, bx, entry);
        canvas.seg_v(entry, bus, to.y - 1);
    } else {
        canvas.seg_h(bus, bx, lane);
        canvas.seg_v(lane, bus, approach);
        canvas.seg_h(approach, entry, lane);
        canvas.seg_v(entry, approach, to.y - 1);
    }
    head(canvas, entry, to.y - 1, e.head_to, '▼', D);
    tail(canvas, bx, bottom, e.head_from, '▲');
    if let Some(label) = e.text() {
        let x = if route.label_left {
            entry.saturating_sub(string_width(&label).min(MAX_LABEL))
        } else {
            entry + 1
        };
        place_label(canvas, &label, to.y - 1, x);
    }
}

fn route_td_back(canvas: &mut Canvas, from: Placed, to: Placed, e: &Edge, lane: usize) {
    let (sx, sy) = (from.right(), from.cy);
    let (tx, ty) = (to.right() + 1, to.cy);
    canvas.junction(sx, sy, R);
    canvas.seg_h(sy, sx, lane);
    tail(canvas, sx, sy, e.head_from, '◄');
    canvas.seg_v(lane, sy, ty);
    canvas.seg_h(ty, tx, lane);
    head(canvas, tx, ty, e.head_to, '◄', R);
    if let Some(label) = e.text() {
        place_label(
            canvas,
            &label,
            ty.saturating_sub(1),
            lane.saturating_sub(string_width(&label) + 1),
        );
    }
}

fn route_lr_forward(
    canvas: &mut Canvas,
    from: Placed,
    to: Placed,
    e: &Edge,
    bus: usize,
    skip: bool,
) {
    let (rx, ry, ly, hx) = (from.right(), from.cy, to.cy, to.x - 1);
    canvas.junction(rx, ry, R);
    canvas.seg_h(ry, rx, bus);
    if ry != ly {
        canvas.seg_v(bus, ry, ly);
    }
    canvas.seg_h(ly, bus, hx);
    head(canvas, hx, ly, e.head_to, '▶', R);
    tail(canvas, rx, ry, e.head_from, '◄');
    if skip {
        if let Some(label) = e.text() {
            place_label(canvas, &label, ly.saturating_sub(1), bus + 1);
        }
    } else {
        if let Some(label) = &e.label {
            place_label(canvas, label, ly.saturating_sub(1), bus + 1);
        }
        if let Some(card) = &e.card_from {
            place_label(canvas, card, ry.saturating_sub(1), rx + 1);
        }
        if let Some(card) = &e.card_to {
            place_label(
                canvas,
                card,
                ly.saturating_sub(1),
                hx.saturating_sub(string_width(card)),
            );
        }
    }
}

struct LaneLabel {
    text: String,
    y: usize,
    lo: usize,
    hi: usize,
}

fn route_lr_back(
    canvas: &mut Canvas,
    from: Placed,
    to: Placed,
    e: &Edge,
    lane: usize,
) -> Option<LaneLabel> {
    let (sx, sy, tx, ty) = (from.cx, from.bottom(), to.cx, to.bottom());
    canvas.junction(sx, sy, D);
    canvas.seg_v(sx, sy, lane);
    canvas.seg_h(lane, sx, tx);
    canvas.seg_v(tx, lane, ty + 1);
    head(canvas, tx, ty + 1, e.head_to, '▲', D);
    tail(canvas, sx, sy, e.head_from, '▲');
    e.text().map(|label| LaneLabel {
        text: format!(" {} ", fit_label(&label, MAX_LABEL)),
        y: lane,
        lo: sx.min(tx),
        hi: sx.max(tx),
    })
}

fn place_lane_labels(canvas: &mut Canvas, labels: Vec<LaneLabel>) {
    for LaneLabel { text, y, lo, hi } in labels {
        let width = string_width(&text);
        let Some(last) = hi.checked_sub(1 + width).filter(|&x| x > lo) else {
            continue;
        };
        if y >= canvas.h {
            continue;
        }
        let mid = ((lo + hi) / 2)
            .saturating_sub(width / 2)
            .clamp(lo + 1, last);
        let free = |x| (x..x + width).all(|x| !canvas.blocked(x, y, U | D));
        let at = (0..=(last - mid).max(mid - lo - 1))
            .find_map(|delta| {
                let left = mid.saturating_sub(delta);
                let right = mid + delta;
                if left > lo && free(left) {
                    Some(left)
                } else if right <= last && free(right) {
                    Some(right)
                } else {
                    None
                }
            })
            .unwrap_or(mid);
        canvas.text_over_edges(&text, at, y, Role::EdgeLabel);
    }
}

fn place_label(canvas: &mut Canvas, label: &str, y: usize, mut x: usize) {
    if y >= canvas.h {
        return;
    }
    let text = fit_label(label, MAX_LABEL);
    for (cluster, cw) in measured(&text) {
        if cw == 0 {
            continue;
        }
        if (x..x + cw).any(|x| canvas.blocked(x, y, u8::MAX)) {
            break;
        }
        canvas.text(cluster, x, y, Role::EdgeLabel);
        x += cw;
    }
}

fn draw_edges(canvas: &mut Canvas, edges: &[Edge], ranks: &[usize], plan: &Plan, vertical: bool) {
    let mut lane_labels = Vec::new();
    for (i, e) in edges.iter().enumerate() {
        canvas.cur_style = match e.line {
            LineKind::Solid => STY_SOLID,
            LineKind::Dotted => STY_DOT,
            LineKind::Thick => STY_THICK,
        };
        let (from, to) = (plan.placed[e.from], plan.placed[e.to]);
        if e.from == e.to {
            route_self(canvas, from, e);
            continue;
        }
        let bus = plan.band_end[if adjacent_back(ranks, e) {
            ranks[e.to]
        } else {
            ranks[e.from]
        }] + plan.buses[i];
        let lane = plan.lane_base + plan.lanes[i];
        if vertical {
            if adjacent(ranks, e) {
                route_td_forward(canvas, from, to, e, bus, &plan.edge[i]);
            } else if adjacent_back(ranks, e) {
                route_td_back_adjacent(canvas, from, to, e, bus);
            } else if skip(ranks, e) {
                route_td_skip(
                    canvas,
                    from,
                    to,
                    e,
                    &plan.edge[i],
                    [bus, lane, plan.approach[ranks[e.to]]],
                );
            } else {
                route_td_back(canvas, from, to, e, lane);
            }
        } else if adjacent(ranks, e) || plan.edge[i].straight {
            route_lr_forward(canvas, from, to, e, bus, plan.edge[i].straight);
        } else {
            lane_labels.extend(route_lr_back(canvas, from, to, e, lane));
        }
    }
    place_lane_labels(canvas, lane_labels);
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Item {
    Node(usize),
    Group(usize),
}

type Scope = Option<usize>;
type ScopedEdges = HashMap<Scope, Vec<(Item, Item, usize)>>;

pub(crate) fn layout_grouped(graph: &mut Graph) -> Option<Canvas> {
    let mut canvas = if graph.groups.is_empty() {
        layout_canvas(&graph.nodes, &mut graph.edges, graph.dir, &[])?
    } else {
        let proxy: HashMap<_, _> = graph
            .groups
            .iter()
            .enumerate()
            .filter_map(|(gi, g)| graph.index.get(&g.id).map(|&ni| (ni, gi)))
            .collect();
        let endpoint = |node| {
            let (item, mut parent) = if let Some(&gi) = proxy.get(&node) {
                (Item::Group(gi), graph.groups[gi].parent)
            } else {
                (Item::Node(node), graph.node_group[node])
            };
            let mut chain = Vec::new();
            while let Some(group) = parent {
                chain.push(group);
                parent = graph.groups[group].parent;
            }
            chain.reverse();
            (item, chain)
        };
        let mut scope_edges = ScopedEdges::new();
        let mut keep = vec![false; graph.groups.len()];
        for (i, e) in graph.edges.iter().enumerate() {
            let (from, f_chain) = endpoint(e.from);
            let (to, t_chain) = endpoint(e.to);
            let k = f_chain
                .iter()
                .zip(&t_chain)
                .take_while(|(a, b)| a == b)
                .count();
            let scope = k.checked_sub(1).map(|j| f_chain[j]);
            let f = f_chain.get(k).copied().map_or(from, Item::Group);
            let t = t_chain.get(k).copied().map_or(to, Item::Group);
            for item in [f, t] {
                if let Item::Group(i) = item {
                    keep[i] = true;
                }
            }
            scope_edges.entry(scope).or_default().push((f, t, i));
        }
        let mut direct = HashMap::<Scope, Vec<usize>>::new();
        for (ni, &scope) in graph.node_group.iter().enumerate() {
            if !proxy.contains_key(&ni) {
                direct.entry(scope).or_default().push(ni);
                if let Some(gi) = scope {
                    keep[gi] = true;
                }
            }
        }
        for gi in 0..graph.groups.len() {
            if !keep[gi] {
                continue;
            }
            let mut up = graph.groups[gi].parent;
            while let Some(parent) = up {
                keep[parent] = true;
                up = graph.groups[parent].parent;
            }
        }
        build_scope(graph, None, &scope_edges, &direct, &keep)?
    };
    match graph.dir {
        Dir::Up => canvas.flip_vertical(),
        Dir::Left => canvas.flip_horizontal(),
        _ => (),
    }
    Some(canvas)
}

fn build_scope(
    graph: &Graph,
    scope: Scope,
    edges: &ScopedEdges,
    direct: &HashMap<Scope, Vec<usize>>,
    keep: &[bool],
) -> Option<Canvas> {
    let items = direct
        .get(&scope)
        .into_iter()
        .flatten()
        .copied()
        .map(Item::Node)
        .chain(
            graph
                .groups
                .iter()
                .enumerate()
                .filter(|(i, g)| keep[*i] && g.parent == scope)
                .map(|(i, _)| Item::Group(i)),
        );
    let mut places = HashMap::new();
    let mut nodes = Vec::new();
    let mut frames = Vec::new();
    for item in items {
        places.insert(item, nodes.len());
        match item {
            Item::Node(i) => {
                nodes.push(graph.nodes[i].clone());
                frames.push(None);
            }
            Item::Group(i) => {
                nodes.push(Node {
                    label: graph.groups[i].label.clone(),
                    ..Node::default()
                });
                frames.push(Some(build_scope(graph, Some(i), edges, direct, keep)?));
            }
        }
    }
    if nodes.is_empty() {
        return Some(Canvas::new(1, 1));
    }
    let mut local = edges
        .get(&scope)
        .into_iter()
        .flatten()
        .filter_map(|(f, t, i)| {
            Some(Edge {
                from: *places.get(f)?,
                to: *places.get(t)?,
                ..graph.edges[*i].clone()
            })
        })
        .collect::<Vec<_>>();
    layout_canvas(&nodes, &mut local, graph.dir, &frames)
}
