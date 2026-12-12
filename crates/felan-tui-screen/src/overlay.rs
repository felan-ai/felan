use std::rc::Rc;

use felan_tui_core::{
    ComponentHandle, Lines,
    terminal_image::{TerminalImages, is_image_line, strip_image_sequences},
    utils::{extract_segments, slice_by_column, slice_with_width, visible_width},
};

pub(crate) const SEGMENT_RESET: &str = "\x1b[0m\x1b]8;;\x07";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlayAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    LeftCenter,
    #[default]
    Center,
    RightCenter,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SizeValue {
    Cells(isize),
    Percent(f64),
}

impl SizeValue {
    pub fn parse_percent(value: &str) -> Option<Self> {
        let number = value.strip_suffix('%')?;
        let (whole, fraction) = number.split_once('.').unwrap_or((number, "0"));
        let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if digits(whole) && digits(fraction) {
            number.parse().ok().map(Self::Percent)
        } else {
            None
        }
    }

    fn resolve(self, reference: isize) -> isize {
        match self {
            Self::Cells(value) => value,
            Self::Percent(percent) => (reference as f64 * percent / 100.0).floor() as isize,
        }
    }

    fn position(self, available: isize, margin: isize) -> isize {
        match self {
            Self::Cells(value) => value,
            Self::Percent(percent) => margin
                .saturating_add((available.max(0) as f64 * (percent / 100.0)).floor() as isize),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OverlayMargin {
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
    pub left: usize,
}

impl OverlayMargin {
    pub fn all(cells: usize) -> Self {
        Self {
            top: cells,
            right: cells,
            bottom: cells,
            left: cells,
        }
    }
}

#[derive(Default)]
pub struct OverlayOptions {
    pub width: Option<SizeValue>,
    pub min_width: Option<usize>,
    pub max_height: Option<SizeValue>,
    pub anchor: OverlayAnchor,
    pub offset_x: isize,
    pub offset_y: isize,
    pub row: Option<SizeValue>,
    pub col: Option<SizeValue>,
    pub margin: OverlayMargin,
    pub visible: Option<Rc<dyn Fn(usize, usize) -> bool>>,
    pub non_capturing: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OverlayBounds {
    pub row: usize,
    pub col: usize,
    pub width: usize,
    pub height: usize,
}

impl OverlayOptions {
    pub fn layout(
        &self,
        overlay_height: usize,
        columns: usize,
        rows: usize,
    ) -> (OverlayBounds, Option<usize>) {
        use OverlayAnchor::*;

        let OverlayMargin {
            top,
            right,
            bottom,
            left,
        } = self.margin;
        let (left, top, right, bottom) =
            (left as isize, top as isize, right as isize, bottom as isize);
        let (columns, rows) = (columns as isize, rows as isize);
        let avail_width = (columns - left - right).max(1);
        let avail_height = (rows - top - bottom).max(1);
        let width = self
            .width
            .map_or(avail_width.min(80), |width| width.resolve(columns))
            .max(self.min_width.unwrap_or(0) as isize)
            .clamp(1, avail_width);
        let max_height = self
            .max_height
            .map(|height| height.resolve(rows).clamp(1, avail_height) as usize);
        let height = max_height.map_or(overlay_height, |max| overlay_height.min(max)) as isize;
        let remaining_x = avail_width - width;
        let remaining_y = avail_height - height;
        let col = self.col.map_or_else(
            || {
                left + match self.anchor {
                    TopLeft | LeftCenter | BottomLeft => 0,
                    TopRight | RightCenter | BottomRight => remaining_x,
                    TopCenter | Center | BottomCenter => remaining_x.div_euclid(2),
                }
            },
            |col| col.position(remaining_x, left),
        );
        let row = self.row.map_or_else(
            || {
                top + match self.anchor {
                    TopLeft | TopCenter | TopRight => 0,
                    BottomLeft | BottomCenter | BottomRight => remaining_y,
                    LeftCenter | Center | RightCenter => remaining_y.div_euclid(2),
                }
            },
            |row| row.position(remaining_y, top),
        );
        (
            OverlayBounds {
                row: row
                    .saturating_add(self.offset_y)
                    .min(rows - bottom - height)
                    .max(top) as usize,
                col: col
                    .saturating_add(self.offset_x)
                    .min(columns - right - width)
                    .max(left) as usize,
                width: width as usize,
                height: height as usize,
            },
            max_height,
        )
    }
}

pub fn composite_tui_line(
    base: &str,
    overlay: &str,
    start: usize,
    width: usize,
    total: usize,
) -> Rc<str> {
    if is_image_line(base) {
        return Rc::from(base);
    }
    let after_start = start.saturating_add(width);
    let base = extract_segments(
        base,
        start,
        after_start,
        total.saturating_sub(after_start),
        true,
    );
    let overlay = slice_with_width(overlay, 0, width, true);
    let before_pad = start.saturating_sub(base.before_width);
    let overlay_pad = width.saturating_sub(overlay.width);
    let after_pad = total
        .saturating_sub(start.max(base.before_width))
        .saturating_sub(width.max(overlay.width))
        .saturating_sub(base.after_width);
    let result = format!(
        "{}{:before_pad$}{SEGMENT_RESET}{}{:overlay_pad$}{SEGMENT_RESET}{}{:after_pad$}",
        base.before, "", overlay.text, "", base.after, ""
    );
    if visible_width(&result) > total {
        Rc::from(slice_by_column(&result, 0, total, true))
    } else {
        Rc::from(result)
    }
}

pub(crate) struct OverlayDraw {
    pub component: ComponentHandle,
    pub bounds: OverlayBounds,
    pub lines: Lines,
}

impl OverlayDraw {
    pub fn same_pixels(&self, other: &Self) -> bool {
        self.bounds == other.bounds
            && (Rc::ptr_eq(&self.lines, &other.lines)
                || self.lines[..self.bounds.height] == other.lines[..other.bounds.height])
    }
}

pub(crate) fn composite_overlays(
    lines: &Lines,
    draws: &[OverlayDraw],
    columns: usize,
    rows: usize,
    images: &TerminalImages,
) -> Lines {
    let mut result = lines.to_vec();
    composite_overlays_into(&mut result, draws, columns, rows, images);
    result.into()
}

pub(crate) fn composite_overlays_into(
    result: &mut Vec<Rc<str>>,
    draws: &[OverlayDraw],
    columns: usize,
    rows: usize,
    images: &TerminalImages,
) -> Option<usize> {
    let working_height = draws
        .iter()
        .map(|d| d.bounds.row.saturating_add(d.bounds.height))
        .max()
        .unwrap_or(0)
        .max(result.len())
        .max(rows);
    result.resize(working_height, Rc::from(""));
    let viewport_start = working_height - rows;
    let mut first_hidden = None;
    for draw in draws {
        let OverlayBounds {
            row,
            col,
            width,
            height,
        } = draw.bounds;
        if height == 0 {
            continue;
        }
        let start = viewport_start.saturating_sub(images.get_max_kitty_image_rows());
        for (index, line) in result.iter_mut().enumerate().skip(start) {
            if let Some(extent) = images.get_image_line_extent(line) {
                let viewport_row = index as isize - viewport_start as isize;
                if viewport_row + extent.first_row < row.saturating_add(height) as isize
                    && viewport_row + extent.last_row >= row as isize
                    && extent.start_col < col.saturating_add(width)
                    && extent.end_col.is_none_or(|end_col| end_col > col)
                    && let std::borrow::Cow::Owned(text) = strip_image_sequences(line)
                {
                    *line = Rc::from(text);
                    if index < viewport_start {
                        first_hidden =
                            Some(first_hidden.map_or(index, |old: usize| old.min(index)));
                    }
                }
            }
        }
        for (index, overlay) in draw.lines.iter().take(height).enumerate() {
            if let Some(base) =
                result.get_mut(viewport_start.saturating_add(row).saturating_add(index))
                && !is_image_line(base)
            {
                // The first slice can add resets that a subsequent slice retains.
                *base = if visible_width(overlay) > width {
                    let truncated = slice_by_column(overlay, 0, width, true);
                    composite_tui_line(base, &truncated, col, width, columns)
                } else {
                    composite_tui_line(base, overlay, col, width, columns)
                };
            }
        }
    }
    first_hidden
}
