use std::{
    collections::BTreeMap,
    ops::Range,
    rc::{Rc, Weak},
    sync::LazyLock,
};

use felan_tui_core::{
    utils::{cjk_break, grapheme_indices, is_whitespace_char, slice_by_column, visible_width},
    word_navigation::{WordSegment, get_word_segmenter},
};
use regex::Regex;

use crate::{
    EditorLines,
    text::{grapheme_after, grapheme_before, units},
};

pub(crate) type Pastes = BTreeMap<usize, Rc<String>>;

pub(crate) static MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[paste #([0-9]+)( (?:\+[0-9]+ lines|[0-9]+ chars))?\]")
        .expect("valid marker pattern")
});

pub(crate) fn marker_id(s: &str) -> Option<usize> {
    if !(s.starts_with("[paste #") && s.ends_with(']')) {
        return None;
    }
    let found = MARKER.captures(s)?;
    (found.get(0)?.as_str() == s)
        .then(|| found.get(1)?.as_str().parse().ok())
        .flatten()
}

fn markers(s: &str, pastes: &Pastes) -> Vec<Range<usize>> {
    if pastes.is_empty() || !s.contains("[paste #") {
        return Vec::new();
    }
    MARKER
        .captures_iter(s)
        .filter_map(|m| {
            let id = m.get(1)?.as_str().parse().ok()?;
            pastes
                .contains_key(&id)
                .then(|| m.get(0).map(|m| m.range()))
                .flatten()
        })
        .collect()
}

pub(crate) fn merge<'a>(
    s: &'a str,
    pastes: &Pastes,
    segments: impl Iterator<Item = (usize, WordSegment<'a>)>,
) -> Vec<(usize, WordSegment<'a>)> {
    let spans = markers(s, pastes);
    let mut spans = spans.into_iter().peekable();
    let mut result = Vec::new();
    for (pos, seg) in segments {
        while spans.peek().is_some_and(|span| span.end <= pos) {
            spans.next();
        }
        if let Some(span) = spans.peek().filter(|span| span.contains(&pos)) {
            if span.start == pos {
                result.push((
                    pos,
                    WordSegment {
                        segment: &s[span.clone()],
                        is_word_like: false,
                    },
                ));
            }
        } else {
            result.push((pos, seg));
        }
    }
    result
}

pub(crate) fn word_segments<'a>(s: &'a str, pastes: &Pastes) -> Vec<WordSegment<'a>> {
    let mut pos = 0;
    let words = get_word_segmenter(s).map(|seg| {
        let at = pos;
        pos += seg.segment.len();
        (at, seg)
    });
    merge(s, pastes, words)
        .into_iter()
        .map(|(_, seg)| seg)
        .collect()
}

pub(crate) fn segments<'a>(s: &'a str, pastes: &Pastes) -> Vec<(usize, &'a str)> {
    if pastes.is_empty() || !s.contains("[paste #") {
        return grapheme_indices(s).collect();
    }
    let graphemes = grapheme_indices(s).map(|(pos, segment)| {
        (
            pos,
            WordSegment {
                segment,
                is_word_like: false,
            },
        )
    });
    merge(s, pastes, graphemes)
        .into_iter()
        .map(|(pos, seg)| (pos, seg.segment))
        .collect()
}

pub(crate) fn first<'a>(s: &'a str, pastes: &Pastes) -> &'a str {
    if !pastes.is_empty()
        && s.starts_with("[paste #")
        && let Some(end) = s.find(']')
    {
        let candidate = &s[..=end];
        if marker_id(candidate).is_some_and(|id| pastes.contains_key(&id)) {
            return candidate;
        }
    }
    grapheme_after(s)
}

pub(crate) fn last<'a>(s: &'a str, pastes: &Pastes) -> &'a str {
    if !pastes.is_empty()
        && s.ends_with(']')
        && let Some(start) = s.rfind('[')
    {
        let candidate = &s[start..];
        if marker_id(candidate).is_some_and(|id| pastes.contains_key(&id)) {
            return candidate;
        }
    }
    grapheme_before(s)
}

pub struct WrappedChunk<'a> {
    pub text: &'a str,
    pub start_index: usize,
    pub end_index: usize,
}

pub fn word_wrap_line(line: &str, width: usize) -> Vec<WrappedChunk<'_>> {
    let mut start = 0;
    wrap(line, width, &Pastes::new())
        .into_iter()
        .map(|range| {
            let text = &line[range];
            let end = start + units(text);
            let chunk = WrappedChunk {
                text,
                start_index: start,
                end_index: end,
            };
            start = end;
            chunk
        })
        .collect()
}

fn wrap(line: &str, width: usize, pastes: &Pastes) -> Vec<Range<usize>> {
    if width == 0 {
        return std::iter::once(0..0).collect();
    }
    if visible_width(line) <= width {
        return std::iter::once(0..line.len()).collect();
    }
    let mut result = Vec::new();
    let segs = segments(line, pastes);
    let mut used = 0;
    let mut start = 0;
    let mut opportunity = None;
    for (i, &(pos, g)) in segs.iter().enumerate() {
        let gw = visible_width(g);
        let atomic = marker_id(g).is_some();
        let ws = !atomic && is_whitespace_char(g);
        if used + gw > width {
            if let Some((at, before)) = opportunity.filter(|&(_, w)| used - w + gw <= width) {
                result.push(start..at);
                start = at;
                used -= before;
            } else if start < pos {
                result.push(start..pos);
                start = pos;
                used = 0;
            }
            opportunity = None;
        }
        if gw > width && atomic {
            let mut chunks = wrap(g, width, &Pastes::new());
            if let Some(last) = chunks.pop() {
                result.extend(
                    chunks
                        .into_iter()
                        .map(|sub| (pos + sub.start)..(pos + sub.end)),
                );
                start = pos + last.start;
                used = visible_width(&g[last]);
            }
            opportunity = None;
            continue;
        }
        used += gw;
        if let Some(&(next_pos, next)) = segs.get(i + 1) {
            let next_atomic = marker_id(next).is_some();
            if if ws {
                next_atomic || !is_whitespace_char(next)
            } else {
                !is_whitespace_char(next)
                    && ((!atomic && cjk_break(g)) || (!next_atomic && cjk_break(next)))
            } {
                opportunity = Some((next_pos, used));
            }
        }
    }
    result.push(start..line.len());
    result
}

#[derive(Clone, Copy)]
pub(crate) struct VisualLine {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub last: bool,
}

#[derive(Default)]
pub(crate) struct LayoutCache {
    width: usize,
    lines: Vec<(Weak<String>, Vec<Range<usize>>)>,
}

impl LayoutCache {
    pub(crate) fn clear(&mut self) {
        self.lines.clear();
    }

    pub(crate) fn visual(
        &mut self,
        width: usize,
        lines: &EditorLines,
        pastes: &Pastes,
    ) -> Vec<VisualLine> {
        if self.width != width {
            self.width = width;
            self.clear();
        }
        self.lines.resize_with(lines.len(), Default::default);
        let mut visual = Vec::new();
        for (i, (cached, text)) in self.lines.iter_mut().zip(lines).enumerate() {
            let ptr = Rc::downgrade(text);
            if !cached.0.ptr_eq(&ptr) {
                *cached = (ptr, wrap(text, width, pastes));
            }
            visual.extend(cached.1.iter().enumerate().map(|(j, chunk)| VisualLine {
                line: i,
                start: chunk.start,
                end: chunk.end,
                last: j + 1 == cached.1.len(),
            }));
        }
        visual
    }
}

pub(crate) fn find_visual(visual: &[VisualLine], line: usize, col: usize) -> usize {
    visual
        .iter()
        .position(|v| v.line == line && v.start <= col && (col < v.end || v.last && col == v.end))
        .unwrap_or(visual.len().saturating_sub(1))
}

pub(crate) fn scroll_border(width: usize, dir: char, hidden: usize) -> String {
    if hidden == 0 {
        return "─".repeat(width);
    }
    let label = format!(" {dir} {hidden} more ");
    let lw = visible_width(&label);
    if lw + 2 <= width {
        let left = (width - lw) / 2;
        return format!(
            "{}{label}{}",
            "─".repeat(left),
            "─".repeat(width - lw - left)
        );
    }
    let indicator = format!("───{label}");
    let used = visible_width(&indicator);
    if width >= used {
        return indicator + &"─".repeat(width - used);
    }
    let ellipsis = &"..."[..width.min(3)];
    slice_by_column(&indicator, 0, width - ellipsis.len(), true) + ellipsis
}
