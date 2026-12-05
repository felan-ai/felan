use std::rc::Rc;

use felan_tui_core::{
    CURSOR_MARKER, FAKE_CURSOR_END, FAKE_CURSOR_START, Lines,
    terminal_image::is_image_line,
    utils::{normalize_terminal_output, slice_by_column, visible_width},
};

use crate::overlay::SEGMENT_RESET;

#[derive(Default)]
pub(crate) struct FrameCache {
    base: LineTransform<bool>,
    output: LineTransform<(Option<usize>, Option<usize>)>,
    cursor: Option<(Lines, usize, Option<Cursor>)>,
}

type Cursor = (usize, usize);

struct LineTransform<K> {
    previous: Option<(Lines, K, Lines)>,
}

impl<K> Default for LineTransform<K> {
    fn default() -> Self {
        Self { previous: None }
    }
}

impl<K: Copy + PartialEq> LineTransform<K> {
    fn apply(
        &mut self,
        input: Lines,
        key: K,
        transform: impl Fn(usize, &Rc<str>) -> Rc<str>,
    ) -> Lines {
        let previous = self
            .previous
            .as_ref()
            .filter(|(_, old_key, _)| *old_key == key);
        if let Some((old_input, _, old_output)) = previous
            && Rc::ptr_eq(old_input, &input)
        {
            return old_output.clone();
        }
        let output = input
            .iter()
            .enumerate()
            .map(|(index, line)| {
                if let Some((old_input, _, old_output)) = previous
                    && old_input
                        .get(index)
                        .is_some_and(|old| Rc::ptr_eq(old, line) || old == line)
                {
                    return old_output[index].clone();
                }
                transform(index, line)
            })
            .collect::<Lines>();
        self.previous = Some((input, key, output.clone()));
        output
    }
}

impl FrameCache {
    pub fn prepare_base(&mut self, raw: Lines, hardware: bool) -> Lines {
        self.base.apply(raw, hardware, |_, line| {
            let stripped = strip_zone_prefix(line);
            if let Some(resolved) = resolve_fake_cursor(stripped, hardware) {
                Rc::from(resolved)
            } else if stripped.len() == line.len() {
                line.clone()
            } else {
                Rc::from(stripped)
            }
        })
    }

    pub fn finish(&mut self, raw: Lines, height: usize) -> (Lines, Option<Cursor>) {
        self.finish_width(raw, height, None)
    }

    pub fn finish_width(
        &mut self,
        raw: Lines,
        height: usize,
        width: Option<usize>,
    ) -> (Lines, Option<Cursor>) {
        let cache_hit = self
            .cursor
            .as_ref()
            .filter(|(old, old_height, _)| *old_height == height && Rc::ptr_eq(old, &raw));
        let cursor = if let Some((_, _, cursor)) = cache_hit {
            *cursor
        } else {
            let cursor = raw
                .iter()
                .enumerate()
                .rev()
                .take(height)
                .find_map(|(row, line)| {
                    let (prefix, _) = line.split_once(CURSOR_MARKER)?;
                    Some((row, visible_width(prefix)))
                });
            self.cursor = Some((raw.clone(), height, cursor));
            cursor
        };
        let image_cursor_row = cursor
            .map(|(row, _)| row)
            .filter(|row| is_image_line(&raw[*row]));
        let output = self
            .output
            .apply(raw, (image_cursor_row, width), |index, line| {
                if is_image_line(line) {
                    return if Some(index) == image_cursor_row {
                        Rc::from(line.replace(CURSOR_MARKER, ""))
                    } else {
                        line.clone()
                    };
                }
                let stripped;
                let text = if line.contains(CURSOR_MARKER) {
                    stripped = line.replace(CURSOR_MARKER, "");
                    &stripped
                } else {
                    line.as_ref()
                };
                let line = format!("{}{SEGMENT_RESET}", normalize_terminal_output(text));
                if let Some(width) = width.filter(|width| visible_width(&line) > *width) {
                    return Rc::from(slice_by_column(&line, 0, width, true));
                }
                Rc::from(line)
            });
        (output, cursor)
    }
}

fn strip_zone_prefix(mut line: &str) -> &str {
    while let Some(zone) = line.strip_prefix("\x1b]133;") {
        let rest = match zone.as_bytes().first() {
            Some(b'A' | b'B' | b'C') => &zone[1..],
            _ => break,
        };
        if let Some(after) = rest
            .strip_prefix('\x07')
            .or_else(|| rest.strip_prefix("\x1b\\"))
        {
            line = after;
        } else {
            break;
        }
    }
    line
}

fn resolve_fake_cursor(line: &str, hardware: bool) -> Option<String> {
    if !line.contains(FAKE_CURSOR_START) {
        return None;
    }
    let mut resolved;
    let line = if hardware
        && let Some((before, after)) = line.split_once(concat!("\x1b_pi:c\x07", "\x1b_pi:fc\x07"))
    {
        let (fake, rest) = after.split_once(FAKE_CURSOR_END).unwrap_or((after, ""));
        resolved = String::with_capacity(line.len());
        resolved.push_str(before);
        resolved.push_str(CURSOR_MARKER);
        resolved.push_str(fake);
        resolved.push_str(rest);
        resolved.as_str()
    } else {
        line
    };
    Some(
        line.replace(FAKE_CURSOR_START, "\x1b[7m")
            .replace(FAKE_CURSOR_END, "\x1b[27m"),
    )
}

pub(crate) fn resolve_overlay_cursors(lines: Lines, hardware: bool) -> Lines {
    if lines.iter().any(|line| line.contains(FAKE_CURSOR_START)) {
        lines
            .iter()
            .map(|line| resolve_fake_cursor(line, hardware).map_or_else(|| line.clone(), Rc::from))
            .collect()
    } else {
        lines
    }
}
