use std::{collections::HashMap, rc::Rc};

use felan_tui_core::{
    CURSOR_MARKER, ComponentHandle, Lines,
    terminal_image::{TerminalImages, TerminalImagesHandle, is_image_line},
    utils::{
        extract_ansi_code, get_active_background_ansi, get_grapheme_cell_range, slice_by_column,
        visible_width,
    },
};

use crate::{
    LayoutComponent, LayoutNode, LayoutViewport, ScrollViewHandle, ScrollViewScrollbar, StackAlign,
    StackEntry, StackOptions, allocate_stack_sizes, composite_tui_line, get_layout_node,
    stack::{SEGMENT_RESET, align_offset, widest},
    visible_stack_entries,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutRect {
    pub x: isize,
    pub y: isize,
    pub width: usize,
    pub height: usize,
}

impl LayoutRect {
    pub fn contains(&self, x: isize, y: isize) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    fn right(&self) -> isize {
        self.x + self.width as isize
    }
    fn bottom(&self) -> isize {
        self.y + self.height as isize
    }

    fn intersect(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self {
            x,
            y,
            width: self.right().min(other.right()).saturating_sub(x).max(0) as usize,
            height: self.bottom().min(other.bottom()).saturating_sub(y).max(0) as usize,
        }
    }
}

pub struct LayoutBox {
    pub component: ComponentHandle,
    pub rect: LayoutRect,
    pub clip: LayoutRect,
    pub children: Vec<LayoutBox>,
    pub lines: Option<Lines>,
    pub line_offset: usize,
    pub scroll_view: Option<ScrollViewHandle>,
    pub scroll_content_lines: Option<Lines>,
    pub layer: i32,
}

impl LayoutBox {
    fn new(component: ComponentHandle, rect: LayoutRect, clip: LayoutRect) -> Self {
        Self {
            component,
            rect,
            clip: clip.intersect(rect),
            children: Vec::new(),
            lines: None,
            line_offset: 0,
            scroll_view: None,
            scroll_content_lines: None,
            layer: 0,
        }
    }

    fn translate_y(&mut self, delta: isize) {
        self.rect.y += delta;
        for child in &mut self.children {
            child.translate_y(delta);
        }
    }

    fn update_clips(&mut self, parent_clip: LayoutRect) {
        self.clip = parent_clip.intersect(self.rect);
        for child in &mut self.children {
            child.update_clips(self.clip);
        }
    }
}

// Keep the handle alive so a new component cannot reuse its address across frames.
struct CachedComponent {
    _handle: ComponentHandle,
    widths: HashMap<usize, Lines>,
}

#[derive(Default)]
pub struct LayoutRenderCache(HashMap<*const (), CachedComponent>);

pub struct LayoutFrame {
    pub root: LayoutBox,
    pub width: usize,
    pub height: usize,
    pub lines: Lines,
    pub primary_scroll_view: Option<ScrollViewHandle>,
    pub render_cache: LayoutRenderCache,
}

impl LayoutFrame {
    pub fn parent_of(&self, child: &LayoutBox) -> Option<&LayoutBox> {
        fn find<'a>(parent: &'a LayoutBox, child: &LayoutBox) -> Option<&'a LayoutBox> {
            if parent.children.iter().any(|node| std::ptr::eq(node, child)) {
                Some(parent)
            } else {
                parent.children.iter().find_map(|node| find(node, child))
            }
        }
        find(&self.root, child)
    }
}

#[derive(Clone, Copy)]
struct Allocation {
    x: isize,
    y: isize,
    width: usize,
    height: Option<usize>,
    clip: LayoutRect,
}

impl Allocation {
    fn rect(self, height: usize) -> LayoutRect {
        LayoutRect {
            x: self.x,
            y: self.y,
            width: self.width,
            height,
        }
    }
}

struct LayoutContext<'a> {
    viewport: LayoutViewport,
    request_render: Rc<dyn Fn()>,
    reusable_output: Option<&'a LayoutRenderCache>,
    render_cache: LayoutRenderCache,
    primary_scroll_view: Option<ScrollViewHandle>,
}

impl LayoutContext<'_> {
    fn render_cached(&mut self, component: &ComponentHandle, width: usize) -> Lines {
        let width = width.max(1);
        let key = Rc::as_ptr(component).cast::<()>();
        let widths = &mut self
            .render_cache
            .0
            .entry(key)
            .or_insert_with(|| CachedComponent {
                _handle: component.clone(),
                widths: HashMap::new(),
            })
            .widths;
        widths
            .entry(width)
            .or_insert_with(|| {
                self.reusable_output
                    .and_then(|cache| cache.0.get(&key)?.widths.get(&width))
                    .map_or_else(|| component.borrow_mut().render(width), Clone::clone)
            })
            .clone()
    }

    fn layout(&mut self, node: &LayoutComponent, mut allocation: Allocation) -> LayoutBox {
        allocation.width = allocation.width.max(1);
        let component = node.component();
        match get_layout_node(node) {
            None => {
                let lines = self.render_cached(&component, allocation.width);
                let height = allocation.height.unwrap_or(lines.len());
                let mut leaf = LayoutBox::new(component, allocation.rect(height), allocation.clip);
                if height > 0 && lines.len() > height {
                    leaf.line_offset = lines
                        .iter()
                        .position(|line| line.contains(CURSOR_MARKER))
                        .map_or(0, |row| (row + 1).saturating_sub(height));
                }
                leaf.lines = Some(lines);
                leaf
            }
            Some(LayoutNode::Scroll { child, state }) => {
                let (old_top, content_width) = {
                    let scroll = state.borrow();
                    (
                        scroll.scroll_top() as isize,
                        scroll.get_content_width(allocation.width),
                    )
                };
                let mut child_box = self.layout(
                    &child,
                    Allocation {
                        y: allocation.y - old_top,
                        width: content_width,
                        height: None,
                        ..allocation
                    },
                );
                let height = allocation.height.unwrap_or(child_box.rect.height);
                let mut result =
                    LayoutBox::new(component, allocation.rect(height), allocation.clip);
                {
                    let mut scroll = state.borrow_mut();
                    scroll.update_layout(
                        child_box.rect.height,
                        height,
                        self.request_render.clone(),
                    );
                    child_box.translate_y(old_top - scroll.scroll_top() as isize);
                    if scroll.primary() || self.primary_scroll_view.is_none() {
                        self.primary_scroll_view = Some(state.clone());
                    }
                }
                child_box.update_clips(result.clip);
                result.children.push(child_box);
                result.scroll_view = Some(state);
                result.scroll_content_lines =
                    Some(self.render_cached(&child.component(), content_width));
                result
            }
            Some(LayoutNode::Stack {
                horizontal,
                entries,
                options,
            }) => self.layout_stack(horizontal, component, &entries, options, allocation),
        }
    }

    fn layout_stack(
        &mut self,
        horizontal: bool,
        component: ComponentHandle,
        entries: &[StackEntry],
        options: StackOptions,
        allocation: Allocation,
    ) -> LayoutBox {
        let entries = visible_stack_entries(entries, self.viewport);
        let intrinsic: Vec<_> = entries
            .iter()
            .map(|entry| {
                entry.options.basis.unwrap_or_else(|| {
                    let lines = self.render_cached(&entry.component.component(), allocation.width);
                    if horizontal {
                        widest(&lines)
                    } else {
                        lines.len()
                    }
                })
            })
            .collect();
        let available = if horizontal {
            Some(allocation.width)
        } else {
            allocation.height
        };
        let sizes = allocate_stack_sizes(&entries, &intrinsic, available, options.gap);
        let intrinsic_heights: Vec<_> = if horizontal {
            entries
                .iter()
                .zip(&sizes)
                .map(|(entry, size)| {
                    self.render_cached(&entry.component.component(), *size)
                        .len()
                })
                .collect()
        } else {
            Vec::new()
        };
        let height = allocation.height.unwrap_or_else(|| {
            if horizontal {
                intrinsic_heights.iter().copied().max().unwrap_or(0)
            } else {
                sizes.iter().sum::<usize>() + entries.len().saturating_sub(1) * options.gap
            }
        });
        let mut result = LayoutBox::new(component, allocation.rect(height), allocation.clip);
        let mut along = if horizontal {
            result.rect.x
        } else {
            result.rect.y
        };
        for (i, (entry, size)) in entries.iter().zip(sizes).enumerate() {
            let child = if horizontal {
                let child_height = if options.align == StackAlign::Stretch {
                    height
                } else {
                    height.min(intrinsic_heights[i])
                };
                let y = result.rect.y + align_offset(options.align, height - child_height) as isize;
                if size == 0 {
                    let rect = LayoutRect {
                        x: along,
                        y,
                        width: 0,
                        height: child_height,
                    };
                    LayoutBox::new(
                        entry.component.component(),
                        rect,
                        LayoutRect { height: 0, ..rect },
                    )
                } else {
                    self.layout(
                        &entry.component,
                        Allocation {
                            x: along,
                            y,
                            width: size,
                            height: Some(child_height),
                            clip: result.clip,
                        },
                    )
                }
            } else {
                self.layout(
                    &entry.component,
                    Allocation {
                        y: along,
                        height: Some(size),
                        clip: result.clip,
                        ..allocation
                    },
                )
            };
            result.children.push(child);
            along += (size + options.gap) as isize;
        }
        result
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollbarGeometry {
    pub column: usize,
    pub track_top: isize,
    pub track_height: usize,
    pub thumb_top: isize,
    pub thumb_height: usize,
    pub max_scroll_top: usize,
}

pub fn get_scrollbar_geometry(
    layout_box: &LayoutBox,
    include_hidden_auto: bool,
) -> Option<ScrollbarGeometry> {
    let scroll = layout_box.scroll_view.as_ref()?.borrow();
    let rect = layout_box.rect;
    if rect.width == 0 || rect.height == 0 {
        return None;
    }
    let content_height = layout_box.children.first().map_or_else(
        || {
            layout_box
                .scroll_content_lines
                .as_ref()
                .map_or(0, |lines| lines.len())
        },
        |child| child.rect.height,
    );
    let track_height = rect.height;
    let can_reveal = include_hidden_auto
        && scroll.scrollbar() == ScrollViewScrollbar::Auto
        && content_height > track_height;
    if !scroll.is_scrollbar_visible() && !can_reveal {
        return None;
    }
    let ratio = (track_height as f64 * track_height as f64) / content_height as f64;
    let thumb_height = (ratio.round() as usize).clamp(track_height.min(2), track_height);
    let max_scroll_top = content_height.saturating_sub(track_height);
    let thumb_offset = if max_scroll_top == 0 {
        0
    } else {
        (scroll.scroll_top() as f64 / max_scroll_top as f64 * (track_height - thumb_height) as f64)
            .round() as isize
    };
    let column = rect.right() - 1;
    if column < layout_box.clip.x || column >= layout_box.clip.right() {
        return None;
    }
    Some(ScrollbarGeometry {
        column: column as usize,
        track_top: rect.y,
        track_height,
        thumb_top: rect.y + thumb_offset,
        thumb_height,
        max_scroll_top,
    })
}

fn replace_scrollbar_cell(
    line: &str,
    column: usize,
    total_width: usize,
    replacement: &str,
    preserve_background: bool,
) -> String {
    let range = get_grapheme_cell_range(line, column).unwrap_or(column..column + 1);
    let before = slice_by_column(line, 0, range.start, true);
    let after = slice_by_column(line, range.end, total_width.saturating_sub(range.end), true);
    let background = if preserve_background {
        let target = slice_by_column(line, range.start, range.len(), true);
        let mut offset = 0;
        let mut bytes = 0;
        while let Some(ansi) = extract_ansi_code(&target, offset) {
            bytes += ansi.code.len();
            offset += ansi.length;
        }
        get_active_background_ansi(&target[..bytes])
    } else {
        String::new()
    };
    let before_padding = " ".repeat(range.start.saturating_sub(visible_width(&before)));
    let cell_before = " ".repeat(column - range.start);
    let cell_after = " ".repeat(range.end - column - 1);
    format!(
        "{before}{before_padding}{SEGMENT_RESET}{background}{cell_before}{replacement}{cell_after}{after}"
    )
}

fn paint_scrollbar(layout_box: &LayoutBox, screen: &mut [Rc<str>], width: usize) {
    let Some(geometry) = get_scrollbar_geometry(layout_box, false) else {
        return;
    };
    let Some(scroll) = &layout_box.scroll_view else {
        return;
    };
    let scroll = scroll.borrow();
    let first = geometry.track_top.max(layout_box.clip.y).max(0);
    let last = (geometry.track_top + geometry.track_height as isize)
        .min(layout_box.clip.bottom())
        .min(screen.len() as isize);
    for row in first..last {
        let is_thumb = (geometry.thumb_top..geometry.thumb_top + geometry.thumb_height as isize)
            .contains(&row);
        let replacement = if is_thumb {
            (scroll.options.scrollbar_thumb_style)(if scroll.is_scrollbar_active() {
                "█"
            } else {
                "┃"
            })
        } else {
            (scroll.options.scrollbar_track_style)("│")
        };
        let line = &mut screen[row as usize];
        if !is_image_line(line) {
            *line = replace_scrollbar_cell(
                line,
                geometry.column,
                width,
                &replacement,
                scroll.scrollbar() != ScrollViewScrollbar::Always,
            )
            .into();
        }
    }
}

fn strip_zone_prefix(mut line: &str) -> &str {
    while let Some(rest) = line.strip_prefix("\x1b]133;") {
        let Some(rest) = rest.strip_prefix(['A', 'B', 'C']) else {
            break;
        };
        let Some(rest) = rest
            .strip_prefix('\x07')
            .or_else(|| rest.strip_prefix("\x1b\\"))
        else {
            break;
        };
        line = rest;
    }
    line
}

fn paint_box(
    layout_box: &LayoutBox,
    screen: &mut [Rc<str>],
    width: usize,
    images: &TerminalImages,
) {
    let LayoutBox { rect, clip, .. } = layout_box;
    if let Some(lines) = &layout_box.lines {
        let first = rect.y.max(clip.y).max(0);
        let last = rect.bottom().min(clip.bottom()).min(screen.len() as isize);
        for row in first..last {
            let Some(source) = lines.get(layout_box.line_offset + (row - rect.y) as usize) else {
                continue;
            };
            let line = strip_zone_prefix(source);
            let cropped = images.get_kitty_image_metadata(line).and_then(|metadata| {
                let visible_rows = metadata
                    .rows
                    .min((clip.bottom().min(screen.len() as isize) - row) as usize);
                (visible_rows < metadata.rows)
                    .then(|| images.crop_kitty_image_line(line, 0, visible_rows as isize))
            });
            let line = cropped.as_deref().unwrap_or(line);
            let target = &mut screen[row as usize];
            if rect.x == 0 && rect.width >= width && (is_image_line(line) || target.is_empty()) {
                *target = if line.len() == source.len() && cropped.is_none() {
                    source.clone()
                } else {
                    line.into()
                };
            } else if !is_image_line(target) {
                *target =
                    composite_tui_line(target, line, rect.x as usize, rect.width, width).into();
            }
        }
    }
    for child in &layout_box.children {
        paint_box(child, screen, width, images);
    }
    if let (Some(scroll), Some(content)) =
        (&layout_box.scroll_view, &layout_box.scroll_content_lines)
        && rect.height > 0
        && rect.x == 0
        && rect.width >= width
        && let Some(target) = screen.get_mut(rect.y as usize)
    {
        let scroll_top = scroll.borrow().scroll_top();
        let first = scroll_top.saturating_sub(images.get_max_kitty_image_rows());
        for row in (first..scroll_top).rev() {
            let Some(image_line) = content.get(row).filter(|line| is_image_line(line)) else {
                continue;
            };
            let Some(metadata) = images.get_kitty_image_metadata(image_line) else {
                continue;
            };
            let hidden_rows = scroll_top - row;
            if hidden_rows < metadata.rows {
                let visible_rows = rect.height.min(metadata.rows - hidden_rows);
                *target = images
                    .crop_kitty_image_line(image_line, hidden_rows as isize, visible_rows as isize)
                    .as_ref()
                    .into();
            }
            break;
        }
    }
    paint_scrollbar(layout_box, screen, width);
}

pub fn render_layout_frame(
    root: &LayoutComponent,
    width: usize,
    height: usize,
    request_render: Rc<dyn Fn()>,
    images: &TerminalImagesHandle,
    reusable_output: Option<&LayoutRenderCache>,
) -> LayoutFrame {
    let viewport = LayoutViewport {
        width: width.max(1),
        height: height.max(1),
    };
    let LayoutViewport { width, height } = viewport;
    let mut context = LayoutContext {
        viewport,
        request_render,
        reusable_output,
        render_cache: LayoutRenderCache::default(),
        primary_scroll_view: None,
    };
    let clip = LayoutRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let root = context.layout(
        root,
        Allocation {
            x: 0,
            y: 0,
            width,
            height: Some(height),
            clip,
        },
    );
    let mut screen = vec![Rc::<str>::from(""); height];
    paint_box(&root, &mut screen, width, &images.borrow());
    LayoutFrame {
        root,
        width,
        height,
        lines: screen.into(),
        primary_scroll_view: context.primary_scroll_view,
        render_cache: context.render_cache,
    }
}

fn visit_at<'a>(
    layout_box: &'a LayoutBox,
    x: isize,
    y: isize,
    depth: usize,
    visit: &mut impl FnMut(&'a LayoutBox, usize),
) {
    if !layout_box.clip.contains(x, y) {
        return;
    }
    visit(layout_box, depth);
    for child in &layout_box.children {
        visit_at(child, x, y, depth + 1, visit);
    }
}

pub fn get_layout_boxes_at(frame: &LayoutFrame, x: isize, y: isize) -> Vec<&LayoutBox> {
    let mut result = Vec::new();
    visit_at(&frame.root, x, y, 0, &mut |layout_box, depth| {
        result.push((layout_box, depth))
    });
    result.sort_by_key(|(layout_box, depth)| std::cmp::Reverse((layout_box.layer, *depth)));
    result
        .into_iter()
        .map(|(layout_box, _)| layout_box)
        .collect()
}

pub fn get_scroll_view_box<'a>(
    frame: &'a LayoutFrame,
    scroll_view: &ScrollViewHandle,
) -> Option<&'a LayoutBox> {
    fn find<'a>(
        layout_box: &'a LayoutBox,
        scroll_view: &ScrollViewHandle,
    ) -> Option<&'a LayoutBox> {
        if layout_box
            .scroll_view
            .as_ref()
            .is_some_and(|handle| Rc::ptr_eq(handle, scroll_view))
        {
            Some(layout_box)
        } else {
            layout_box
                .children
                .iter()
                .find_map(|child| find(child, scroll_view))
        }
    }
    find(&frame.root, scroll_view)
}

pub fn get_scroll_views_at(frame: &LayoutFrame, x: isize, y: isize) -> Vec<&ScrollViewHandle> {
    let mut result = Vec::new();
    visit_at(&frame.root, x, y, 0, &mut |layout_box, depth| {
        if let Some(scroll) = &layout_box.scroll_view
            && layout_box.rect.contains(x, y)
        {
            result.push((scroll, depth));
        }
    });
    result.sort_by_key(|(_, depth)| std::cmp::Reverse(*depth));
    result.into_iter().map(|(scroll, _)| scroll).collect()
}
