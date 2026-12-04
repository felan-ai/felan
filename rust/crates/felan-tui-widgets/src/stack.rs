use std::rc::Rc;

use felan_tui_core::{
    Component, ComponentHandle, Container, Lines, MouseEvent, MouseResponse, lines,
    terminal_image::is_image_line,
    utils::{extract_segments, slice_by_column, slice_with_width, visible_width},
};

use crate::{LayoutComponent, LayoutViewport};

pub(crate) const SEGMENT_RESET: &str = "\x1b[0m\x1b]8;;\x07";
const MAX_SAFE_INTEGER: usize = if usize::BITS > 53 {
    9_007_199_254_740_991_u64 as usize
} else {
    usize::MAX
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StackAlign {
    #[default]
    Stretch,
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StackOptions {
    pub gap: usize,
    pub align: StackAlign,
}

#[derive(Clone, Default)]
pub struct StackEntryOptions {
    pub basis: Option<usize>,
    pub grow: Option<usize>,
    pub shrink: Option<usize>,
    pub min_size: Option<usize>,
    pub max_size: Option<usize>,
    pub visible: Option<Rc<dyn Fn(LayoutViewport) -> bool>>,
}

#[derive(Clone)]
pub struct StackEntry {
    pub component: LayoutComponent,
    pub options: StackEntryOptions,
}

impl StackEntry {
    pub fn new(component: impl Into<LayoutComponent>, options: StackEntryOptions) -> Self {
        Self {
            component: component.into(),
            options,
        }
    }
}

pub struct Stack<const HORIZONTAL: bool> {
    pub(crate) entries: Rc<Vec<StackEntry>>,
    pub(crate) options: StackOptions,
    container: Container,
}

pub type VStack = Stack<false>;
pub type HStack = Stack<true>;

impl<const HORIZONTAL: bool> Default for Stack<HORIZONTAL> {
    fn default() -> Self {
        Self::new(Vec::new(), StackOptions::default())
    }
}

impl<const HORIZONTAL: bool> Stack<HORIZONTAL> {
    pub fn new(entries: Vec<StackEntry>, options: StackOptions) -> Self {
        let mut container = Container::default();
        container
            .children
            .extend(entries.iter().map(|entry| entry.component.component()));
        Self {
            entries: Rc::new(entries),
            options,
            container,
        }
    }

    pub fn add_child(&mut self, component: impl Into<LayoutComponent>, options: StackEntryOptions) {
        let entry = StackEntry::new(component, options);
        self.container.add_child(entry.component.component());
        Rc::make_mut(&mut self.entries).push(entry);
    }

    pub fn remove_child(&mut self, component: &ComponentHandle) {
        let Some(index) = self
            .container
            .children
            .iter()
            .position(|child| Rc::ptr_eq(child, component))
        else {
            return;
        };
        self.container.remove_child(component);
        Rc::make_mut(&mut self.entries).remove(index);
    }

    pub fn clear(&mut self) {
        self.container.clear();
        Rc::make_mut(&mut self.entries).clear();
    }
}

impl<const HORIZONTAL: bool> Component for Stack<HORIZONTAL> {
    fn invalidate(&mut self) {
        self.container.invalidate();
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        self.container.handle_mouse(event)
    }

    fn render(&mut self, width: usize) -> Lines {
        let width = width.max(1);
        let viewport = LayoutViewport {
            width,
            height: MAX_SAFE_INTEGER,
        };
        let entries = visible_stack_entries(&self.entries, viewport);
        let render = |entry: &StackEntry| entry.component.component().borrow_mut().render(width);
        if HORIZONTAL {
            let intrinsic: Vec<_> = entries.iter().map(|entry| widest(&render(entry))).collect();
            let widths = allocate_stack_sizes(&entries, &intrinsic, Some(width), self.options.gap);
            let rendered: Vec<Lines> = entries
                .iter()
                .zip(&widths)
                .map(|(entry, &size)| {
                    if size == 0 {
                        Lines::default()
                    } else {
                        entry.component.component().borrow_mut().render(size)
                    }
                })
                .collect();
            let height = rendered.iter().map(|part| part.len()).max().unwrap_or(0);
            let mut rows = vec![String::new(); height];
            let mut x = 0;
            for (part, size) in rendered.iter().zip(widths) {
                let offset = align_offset(self.options.align, height - part.len());
                for (line, row) in part.iter().zip(&mut rows[offset..]) {
                    if !is_image_line(row) {
                        *row = composite_tui_line(row, line, x, size, width);
                    }
                }
                x += size + self.options.gap;
            }
            lines(rows)
        } else {
            let rendered: Vec<_> = entries.iter().map(|entry| render(entry)).collect();
            let intrinsic: Vec<_> = rendered.iter().map(|part| part.len()).collect();
            let sizes = allocate_stack_sizes(&entries, &intrinsic, None, self.options.gap);
            let blank: Rc<str> = "".into();
            let mut rows = Vec::new();
            for (i, (part, size)) in rendered.iter().zip(sizes).enumerate() {
                if i > 0 {
                    rows.extend(std::iter::repeat_n(blank.clone(), self.options.gap));
                }
                rows.extend(part.iter().take(size).cloned());
                rows.extend(std::iter::repeat_n(
                    blank.clone(),
                    size.saturating_sub(part.len()),
                ));
            }
            lines(rows)
        }
    }
}

pub fn visible_stack_entries(entries: &[StackEntry], viewport: LayoutViewport) -> Vec<&StackEntry> {
    entries
        .iter()
        .filter(|entry| {
            entry
                .options
                .visible
                .as_ref()
                .is_none_or(|visible| visible(viewport))
        })
        .collect()
}

pub fn allocate_stack_sizes(
    entries: &[&StackEntry],
    intrinsic: &[usize],
    available: Option<usize>,
    gap: usize,
) -> Vec<usize> {
    let mut sizes: Vec<_> = entries
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let opts = &entry.options;
            let min = opts.min_size.unwrap_or(0);
            let max = opts.max_size.unwrap_or(MAX_SAFE_INTEGER).max(min);
            opts.basis
                .unwrap_or_else(|| intrinsic.get(i).copied().unwrap_or(0))
                .clamp(min, max)
        })
        .collect();
    if let Some(available) = available {
        let content = available.saturating_sub(entries.len().saturating_sub(1).saturating_mul(gap));
        let total = sizes.iter().copied().fold(0_usize, usize::saturating_add);
        if content != total {
            distribute(
                &mut sizes,
                entries,
                content.abs_diff(total),
                content > total,
            );
        }
    }
    sizes
}

fn distribute(sizes: &mut [usize], entries: &[&StackEntry], mut remaining: usize, grow: bool) {
    let mut candidates = Vec::with_capacity(entries.len());
    while remaining > 0 {
        candidates.clear();
        let mut total_weight = 0_u128;
        for (i, (entry, &size)) in entries.iter().zip(sizes.iter()).enumerate() {
            let (capacity, weight) = if grow {
                (
                    entry
                        .options
                        .max_size
                        .unwrap_or(MAX_SAFE_INTEGER)
                        .saturating_sub(size),
                    entry.options.grow.unwrap_or(0) as u128,
                )
            } else {
                (
                    size.saturating_sub(entry.options.min_size.unwrap_or(0)),
                    entry.options.shrink.unwrap_or(1) as u128 * size.max(1) as u128,
                )
            };
            if capacity > 0 && weight > 0 {
                total_weight = total_weight.saturating_add(weight);
                candidates.push((i, capacity, weight));
            }
        }
        if candidates.is_empty() {
            break;
        }
        for &(i, capacity, weight) in &candidates {
            if remaining == 0 {
                break;
            }
            let proposed = (remaining as u128).saturating_mul(weight) / total_weight;
            let delta = (proposed as usize).max(1).min(capacity).min(remaining);
            if grow {
                sizes[i] += delta;
            } else {
                sizes[i] -= delta;
            }
            remaining -= delta;
        }
    }
}

pub(crate) fn widest(lines: &Lines) -> usize {
    lines
        .iter()
        .map(|line| visible_width(line))
        .max()
        .unwrap_or(0)
}

pub(crate) fn align_offset(align: StackAlign, extra: usize) -> usize {
    match align {
        StackAlign::Center => extra / 2,
        StackAlign::End => extra,
        _ => 0,
    }
}

pub fn composite_tui_line(
    base_line: &str,
    overlay_line: &str,
    start_col: usize,
    overlay_width: usize,
    total_width: usize,
) -> String {
    if is_image_line(base_line) {
        return base_line.to_owned();
    }
    let after_start = start_col.saturating_add(overlay_width);
    let base = extract_segments(
        base_line,
        start_col,
        after_start,
        total_width.saturating_sub(after_start),
        true,
    );
    let overlay = slice_with_width(overlay_line, 0, overlay_width, true);
    let before_pad = start_col.saturating_sub(base.before_width);
    let overlay_pad = overlay_width.saturating_sub(overlay.width);
    let after_target = total_width
        .saturating_sub(start_col.max(base.before_width))
        .saturating_sub(overlay_width.max(overlay.width));
    let after_pad = after_target.saturating_sub(base.after_width);
    let mut result = base.before;
    result.extend(std::iter::repeat_n(' ', before_pad));
    result.push_str(SEGMENT_RESET);
    result.push_str(&overlay.text);
    result.extend(std::iter::repeat_n(' ', overlay_pad));
    result.push_str(SEGMENT_RESET);
    result.push_str(&base.after);
    result.extend(std::iter::repeat_n(' ', after_pad));
    if visible_width(&result) <= total_width {
        result
    } else {
        slice_by_column(&result, 0, total_width, true)
    }
}
