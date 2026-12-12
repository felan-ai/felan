use std::{borrow::Cow, io, rc::Rc};

use felan_tui_core::{
    CURSOR_MARKER, Lines,
    terminal_image::{delete_kitty_image, is_image_line},
    utils::visible_width,
};
use indexmap::IndexSet;

use crate::{
    Terminal,
    frame::{find_cursor, prepare_base_line, prepare_text_line},
    overlay::SEGMENT_RESET,
};

const BEGIN: &str = "\x1b[?2026h";
const END: &str = "\x1b[?2026l";
const CLEAR: &str = "\x1b[2J\x1b[H\x1b[3J";
const CLEAR_LINE: &str = "\x1b[2K";
const KITTY_PREFIX: &str = "\x1b_G";
const REDRAW_LINE: &str = "\x1b_pi:redraw\x07";
const WRITE_LIMIT: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default)]
pub struct MainScreenOptions {
    pub show_hardware_cursor: bool,
    pub clear_on_shrink: bool,
    pub has_overlay_entries: bool,
    pub termux: bool,
}

#[derive(Clone, Default)]
pub struct MainScreenState {
    pub previous_lines: Lines,
    pub previous_width: usize,
    pub previous_height: usize,
    pub cursor_row: usize,
    pub hardware_cursor_row: usize,
    pub max_lines_rendered: usize,
    pub previous_viewport_top: usize,
    pub needs_full_redraw: bool,
}

#[derive(Default)]
pub struct MainScreen {
    state: MainScreenState,
    previous_raw_lines: Lines,
    previous_pure_rows: usize,
    previous_kitty_rows: IndexSet<usize>,
    previous_image_ids: IndexSet<u32>,
    full_redraws: usize,
}

pub(crate) struct MainFrame {
    raw: Lines,
    lines: Lines,
    pure_rows: usize,
    kitty_rows: IndexSet<usize>,
}

type Cursor = (usize, usize);

impl MainScreen {
    pub fn capture_render_state(&self) -> MainScreenState {
        self.state.clone()
    }

    pub fn restore_render_state(&mut self, mut state: MainScreenState) {
        if state.previous_lines.iter().any(|line| is_image_line(line)) {
            let redraw = Rc::<str>::from(REDRAW_LINE);
            state.previous_lines = state
                .previous_lines
                .iter()
                .map(|line| {
                    if is_image_line(line) {
                        redraw.clone()
                    } else {
                        line.clone()
                    }
                })
                .collect();
        }
        self.state = state;
        self.clear_frame_reuse();
        self.previous_image_ids.clear();
    }

    pub fn reset_render_state(&mut self) {
        self.state = MainScreenState {
            needs_full_redraw: true,
            ..Default::default()
        };
        self.clear_frame_reuse();
    }

    fn clear_frame_reuse(&mut self) {
        self.previous_raw_lines = Lines::default();
        self.previous_kitty_rows.clear();
        self.invalidate_prepared_rows();
    }

    pub(crate) fn invalidate_prepared_rows(&mut self) {
        self.previous_pure_rows = 0;
    }

    pub(crate) fn prepare_frame(
        &self,
        raw: Lines,
        height: usize,
        hardware: bool,
        composite: impl FnOnce(&mut Vec<Rc<str>>) -> Option<usize>,
    ) -> (MainFrame, Option<Cursor>) {
        let mut pure_rows = raw.len().saturating_sub(height);
        let reuse_end = self.previous_pure_rows.min(pure_rows);
        let mut lines = Vec::with_capacity(raw.len());
        let mut kitty_rows = IndexSet::new();
        for (row, line) in raw.iter().enumerate() {
            if row < reuse_end
                && (Rc::ptr_eq(line, &self.previous_raw_lines[row])
                    || line == &self.previous_raw_lines[row])
            {
                lines.push(self.state.previous_lines[row].clone());
                if self.previous_kitty_rows.contains(&row) {
                    kitty_rows.insert(row);
                }
            } else {
                let mut line = prepare_base_line(line, hardware);
                if row < pure_rows {
                    prepare_line(&mut line, row, &mut kitty_rows);
                }
                lines.push(line);
            }
        }
        if let Some(hidden_image) = composite(&mut lines) {
            // A hidden image can reappear when the overlay moves, even if its raw row stays the same.
            pure_rows = pure_rows.min(hidden_image);
        }
        let cursor = find_cursor(&lines, height);
        if let Some((row, _)) = cursor
            && is_image_line(&lines[row])
        {
            lines[row] = Rc::from(lines[row].replace(CURSOR_MARKER, ""));
        }
        for (row, line) in lines.iter_mut().enumerate().skip(pure_rows) {
            prepare_line(line, row, &mut kitty_rows);
        }
        let frame = MainFrame {
            raw,
            lines: Lines::from(lines),
            pure_rows,
            kitty_rows,
        };
        (frame, cursor)
    }

    pub fn full_redraws(&self) -> usize {
        self.full_redraws
    }

    pub fn viewport_top(&self) -> usize {
        self.state.previous_viewport_top
    }

    pub fn before_terminal_stop(
        &self,
        terminal: &mut dyn Terminal,
        preserve_screen: bool,
    ) -> io::Result<()> {
        if !preserve_screen && !self.state.previous_lines.is_empty() {
            terminal.write(" ")?;
            let delta = difference(
                self.state.previous_lines.len(),
                self.state.hardware_cursor_row,
            );
            if let Some(movement) = move_rows(delta) {
                terminal.write(&movement)?;
            }
            terminal.write("\r\n")?;
        }
        Ok(())
    }

    /// Render prepared rows. The writer adds the final style and hyperlink resets to text rows.
    pub fn render(
        &mut self,
        terminal: &mut dyn Terminal,
        lines: Lines,
        cursor: Option<Cursor>,
        options: MainScreenOptions,
    ) -> io::Result<()> {
        let kitty_rows = lines
            .iter()
            .enumerate()
            .filter_map(|(row, line)| line.contains(KITTY_PREFIX).then_some(row))
            .collect();
        let frame = MainFrame {
            raw: Lines::default(),
            lines,
            pure_rows: 0,
            kitty_rows,
        };
        self.render_frame(terminal, frame, cursor, options)
    }

    pub(crate) fn render_frame(
        &mut self,
        terminal: &mut dyn Terminal,
        frame: MainFrame,
        cursor: Option<Cursor>,
        options: MainScreenOptions,
    ) -> io::Result<()> {
        let width = terminal.columns();
        let height = terminal.rows();
        let lines = &frame.lines;
        let state = &self.state;
        let width_changed =
            state.needs_full_redraw || (state.previous_width != 0 && state.previous_width != width);
        let height_changed = state.needs_full_redraw
            || (state.previous_height != 0 && state.previous_height != height);
        let previous_buffer_len = if state.previous_height > 0 {
            state.previous_viewport_top + state.previous_height
        } else {
            height
        };
        let mut viewport_top = if height_changed {
            previous_buffer_len.saturating_sub(height)
        } else {
            state.previous_viewport_top
        };
        let previous = &state.previous_lines;
        if previous.is_empty() && !width_changed && !height_changed {
            return self.full_render(terminal, frame, cursor, options, false);
        }
        if width_changed
            || (height_changed && !options.termux)
            || (options.clear_on_shrink
                && lines.len() < state.max_lines_rendered
                && !options.has_overlay_entries)
        {
            return self.full_render(terminal, frame, cursor, options, true);
        }
        let Some((mut first, mut last)) = change_range(previous, lines) else {
            self.position_cursor(terminal, cursor, lines.len(), options.show_hardware_cursor)?;
            self.commit_frame(frame);
            self.state.previous_viewport_top = viewport_top;
            self.state.previous_height = height;
            return Ok(());
        };
        let initial_range = (first, last);
        for (rows, candidates) in [
            (previous, &self.previous_kitty_rows),
            (lines, &frame.kitty_rows),
        ] {
            for &index in candidates {
                if image_ids(&rows[index]).next().is_none() {
                    continue;
                }
                let block_end = index + reserved_rows(rows, index, rows.len() - 1) - 1;
                if index >= initial_range.0
                    || (index <= initial_range.1 && block_end >= initial_range.0)
                {
                    first = first.min(index);
                    last = last.max(block_end);
                }
            }
        }
        let mut hardware_row = state.hardware_cursor_row;
        let target_row = lines.len().saturating_sub(1);
        let extra = previous.len().saturating_sub(lines.len());
        if first >= lines.len() {
            if extra > 0 {
                if target_row < viewport_top || extra > height {
                    return self.full_render(terminal, frame, cursor, options, true);
                }
                let mut out = Writer::new(terminal);
                out.append(BEGIN)?;
                out.delete_images(changed_image_ids(previous, first, last))?;
                out.move_by(difference(target_row, hardware_row))?;
                out.append("\r")?;
                let offset = usize::from(!lines.is_empty());
                out.move_by(offset as isize)?;
                for i in 0..extra {
                    out.append("\r\x1b[2K")?;
                    if i < extra - 1 {
                        out.append("\x1b[1B")?;
                    }
                }
                out.move_by(-((extra - 1 + offset) as isize))?;
                out.append(END)?;
                out.flush()?;
                self.state.cursor_row = target_row;
                self.state.hardware_cursor_row = target_row;
            }
            return self.finish(terminal, frame, cursor, options, viewport_top);
        }
        if first < viewport_top {
            return self.full_render(terminal, frame, cursor, options, true);
        }
        let append = lines.len() > previous.len() && first == previous.len() && first > 0;
        let render_end = last.min(lines.len() - 1);
        let mut index = first;
        while index <= render_end {
            let line = &lines[index];
            if is_image_line(line) {
                let reserved = reserved_rows(lines, index, render_end);
                if reserved > 1 && reserved > height {
                    return self.full_render(terminal, frame, cursor, options, true);
                }
                index += reserved;
            } else {
                let visible = visible_width(line);
                if visible > width {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "Rendered line {index} exceeds terminal width ({visible} > {width})."
                        ),
                    ));
                }
                index += 1;
            }
        }
        let mut out = Writer::new(terminal);
        out.append(BEGIN)?;
        out.delete_images(changed_image_ids(previous, first, last))?;
        let bottom = viewport_top + height.saturating_sub(1);
        let move_target = if append { first - 1 } else { first };
        if move_target > bottom {
            let current = hardware_row
                .saturating_sub(viewport_top)
                .min(height.saturating_sub(1));
            out.move_by(difference(height.saturating_sub(1), current))?;
            for _ in bottom..move_target {
                out.append("\r\n")?;
            }
            viewport_top += move_target - bottom;
            hardware_row = move_target;
        }
        out.move_by(difference(move_target, hardware_row))?;
        out.append(if append { "\r\n" } else { "\r" })?;
        index = first;
        while index <= render_end {
            if index > first {
                out.append("\r\n")?;
            }
            let line = &lines[index];
            let image = is_image_line(line);
            let reserved = if image {
                reserved_rows(lines, index, render_end)
            } else {
                1
            };
            out.append(CLEAR_LINE)?;
            if reserved > 1 {
                out.image(line, reserved, true)?;
            } else {
                out.line(line, image)?;
            }
            index += reserved;
        }
        let final_row = if extra > 0 {
            out.move_by(difference(target_row, render_end))?;
            for _ in 0..extra {
                out.append("\r\n\x1b[2K")?;
            }
            out.move_by(-(extra as isize))?;
            target_row
        } else {
            render_end
        };
        out.append(END)?;
        out.flush()?;
        self.state.cursor_row = target_row;
        self.state.hardware_cursor_row = final_row;
        self.state.max_lines_rendered = self.state.max_lines_rendered.max(lines.len());
        let viewport_top = viewport_top.max((final_row + 1).saturating_sub(height));
        self.finish(terminal, frame, cursor, options, viewport_top)
    }

    fn full_render(
        &mut self,
        terminal: &mut dyn Terminal,
        frame: MainFrame,
        cursor: Option<Cursor>,
        options: MainScreenOptions,
        clear: bool,
    ) -> io::Result<()> {
        self.full_redraws += 1;
        let lines = &frame.lines;
        let height = terminal.rows();
        let mut out = Writer::new(terminal);
        out.append(BEGIN)?;
        if clear {
            out.delete_images(self.previous_image_ids.iter().copied())?;
            out.append(CLEAR)?;
        }
        let mut index = 0;
        while index < lines.len() {
            if index > 0 {
                out.append("\r\n")?;
            }
            let line = &lines[index];
            let image = is_image_line(line);
            let reserved = if image {
                reserved_rows(lines, index, lines.len() - 1)
            } else {
                1
            };
            if reserved > 1 && reserved <= height {
                out.image(line, reserved, false)?;
                index += reserved;
            } else {
                out.line(line, image)?;
                index += 1;
            }
        }
        out.append(END)?;
        out.flush()?;
        self.state.cursor_row = lines.len().saturating_sub(1);
        self.state.hardware_cursor_row = self.state.cursor_row;
        self.state.max_lines_rendered = if clear {
            lines.len()
        } else {
            self.state.max_lines_rendered.max(lines.len())
        };
        let viewport_top = lines.len().saturating_sub(height);
        self.finish(terminal, frame, cursor, options, viewport_top)
    }

    fn finish(
        &mut self,
        terminal: &mut dyn Terminal,
        frame: MainFrame,
        cursor: Option<Cursor>,
        options: MainScreenOptions,
        viewport_top: usize,
    ) -> io::Result<()> {
        self.position_cursor(
            terminal,
            cursor,
            frame.lines.len(),
            options.show_hardware_cursor,
        )?;
        self.commit_frame(frame);
        self.state.previous_width = terminal.columns();
        self.state.previous_height = terminal.rows();
        self.state.previous_viewport_top = viewport_top;
        self.state.needs_full_redraw = false;
        Ok(())
    }

    fn commit_frame(&mut self, frame: MainFrame) {
        self.previous_image_ids.clear();
        self.previous_image_ids.extend(
            frame
                .kitty_rows
                .iter()
                .flat_map(|&row| image_ids(&frame.lines[row])),
        );
        self.state.previous_lines = frame.lines;
        self.previous_raw_lines = frame.raw;
        self.previous_pure_rows = frame.pure_rows;
        self.previous_kitty_rows = frame.kitty_rows;
    }

    fn position_cursor(
        &mut self,
        terminal: &mut dyn Terminal,
        cursor: Option<Cursor>,
        total: usize,
        show: bool,
    ) -> io::Result<()> {
        let Some((row, col)) = cursor.filter(|_| total > 0) else {
            return terminal.hide_cursor();
        };
        let row = row.min(total - 1);
        let mut data =
            move_rows(difference(row, self.state.hardware_cursor_row)).unwrap_or_default();
        use std::fmt::Write as _;
        let _ = write!(data, "\x1b[{}G", col + 1);
        terminal.write(&data)?;
        self.state.hardware_cursor_row = row;
        if show {
            terminal.show_cursor()
        } else {
            terminal.hide_cursor()
        }
    }
}

fn prepare_line(line: &mut Rc<str>, row: usize, kitty_rows: &mut IndexSet<usize>) {
    if is_image_line(line) {
        if line.contains(KITTY_PREFIX) {
            kitty_rows.insert(row);
        }
    } else {
        #[cfg(test)]
        crate::frame::tests::note_text_row(row);
        if let Cow::Owned(prepared) = prepare_text_line(line) {
            *line = Rc::from(prepared);
        }
    }
}

fn difference(a: usize, b: usize) -> isize {
    if a >= b {
        (a - b) as isize
    } else {
        -((b - a) as isize)
    }
}

fn move_rows(delta: isize) -> Option<String> {
    match delta.cmp(&0) {
        std::cmp::Ordering::Greater => Some(format!("\x1b[{delta}B")),
        std::cmp::Ordering::Less => Some(format!("\x1b[{}A", delta.unsigned_abs())),
        std::cmp::Ordering::Equal => None,
    }
}

fn change_range(old: &Lines, new: &Lines) -> Option<(usize, usize)> {
    if Rc::ptr_eq(old, new) {
        return None;
    }
    let mut changed = (0..old.len().max(new.len())).filter(|&i| match (old.get(i), new.get(i)) {
        (Some(a), Some(b)) => !Rc::ptr_eq(a, b) && a != b,
        (Some(_), None) | (None, Some(_)) => true,
        _ => false,
    });
    changed
        .next()
        .map(|first| (first, changed.next_back().unwrap_or(first)))
}

fn kitty_params(line: &str) -> impl Iterator<Item = (&str, u32)> {
    line.split_once(KITTY_PREFIX)
        .and_then(|(_, data)| data.split_once(';'))
        .into_iter()
        .flat_map(|(params, _)| params.split(','))
        .filter_map(|param| {
            let (key, value) = param.split_once('=')?;
            let value = value.split('=').next()?.trim();
            let number = match value.as_bytes() {
                [b'0', b'x' | b'X', ..] => u32::from_str_radix(&value[2..], 16).ok(),
                [b'0', b'o' | b'O', ..] => u32::from_str_radix(&value[2..], 8).ok(),
                [b'0', b'b' | b'B', ..] => u32::from_str_radix(&value[2..], 2).ok(),
                _ => None,
            }
            .or_else(|| number_param(value));
            number.filter(|n| *n > 0).map(|n| (key, n))
        })
}

fn number_param(value: &str) -> Option<u32> {
    let value = value.parse::<f64>().ok()?;
    (value > 0.0 && value <= f64::from(u32::MAX) && value.fract() == 0.0).then_some(value as u32)
}

fn image_ids(line: &str) -> impl Iterator<Item = u32> {
    kitty_params(line).filter_map(|(key, value)| (key == "i").then_some(value))
}

fn changed_image_ids(lines: &Lines, first: usize, last: usize) -> IndexSet<u32> {
    lines
        .iter()
        .take(last + 1)
        .skip(first)
        .flat_map(|line| image_ids(line))
        .collect()
}

fn reserved_rows(lines: &Lines, index: usize, last: usize) -> usize {
    let rows = kitty_params(&lines[index])
        .filter_map(|(key, value)| (key == "r").then_some(value))
        .last()
        .unwrap_or(1) as usize;
    let limit = rows.min(last - index + 1);
    1 + lines[index + 1..index + limit]
        .iter()
        .take_while(|line| !is_image_line(line) && visible_width(line) == 0)
        .count()
}

struct Writer<'a> {
    terminal: &'a mut dyn Terminal,
    buffer: String,
    units: usize,
}

impl<'a> Writer<'a> {
    fn new(terminal: &'a mut dyn Terminal) -> Self {
        Self {
            terminal,
            buffer: String::new(),
            units: 0,
        }
    }

    fn append(&mut self, value: &str) -> io::Result<()> {
        if value.len() < WRITE_LIMIT - self.units && value.is_ascii() {
            self.buffer.push_str(value);
            self.units += value.len();
            return Ok(());
        }
        let mut start = 0;
        for (index, ch) in value.char_indices() {
            let width = ch.len_utf16();
            if self.units + width > WRITE_LIMIT {
                self.buffer.push_str(&value[start..index]);
                self.flush()?;
                start = index;
            }
            self.units += width;
            if self.units == WRITE_LIMIT {
                let end = index + ch.len_utf8();
                self.buffer.push_str(&value[start..end]);
                self.flush()?;
                start = end;
            }
        }
        self.buffer.push_str(&value[start..]);
        Ok(())
    }

    fn line(&mut self, line: &str, image: bool) -> io::Result<()> {
        self.append(line)?;
        if !image {
            self.append(SEGMENT_RESET)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.buffer.is_empty() {
            self.terminal.write(&self.buffer)?;
            self.buffer.clear();
            self.units = 0;
        }
        Ok(())
    }

    fn move_by(&mut self, delta: isize) -> io::Result<()> {
        if let Some(sequence) = move_rows(delta) {
            self.append(&sequence)?;
        }
        Ok(())
    }

    fn delete_images(&mut self, ids: impl IntoIterator<Item = u32>) -> io::Result<()> {
        for id in ids {
            self.append(&delete_kitty_image(id))?;
        }
        Ok(())
    }

    fn image(&mut self, line: &str, height: usize, clear: bool) -> io::Result<()> {
        for _ in 1..height {
            self.append(if clear { "\r\n\x1b[2K" } else { "\r\n" })?;
        }
        let offset = (height - 1) as isize;
        self.move_by(-offset)?;
        self.append(line)?;
        self.move_by(offset)
    }
}

#[cfg(test)]
mod tests {
    use felan_tui_core::lines;

    use super::change_range;

    #[test]
    fn missing_rows_differ_from_empty_rows_in_both_directions() {
        let short = lines(["head"]);
        let long = lines(["head", "", ""]);
        let blank_tail = Some((short.len(), long.len() - 1));
        assert_eq!(change_range(&short, &long), blank_tail);
        assert_eq!(change_range(&long, &short), blank_tail);
    }
}
