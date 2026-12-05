use std::rc::Rc;

use felan_tui_core::{Component, Container, Lines, MouseEvent, MouseResponse, lines};

use crate::{LayoutComponent, Style};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ScrollViewScrollbar {
    #[default]
    Hidden,
    Auto,
    Always,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ScrollFollow {
    #[default]
    None,
    End,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Overscroll {
    #[default]
    Chain,
    Contain,
}

#[derive(Clone)]
pub struct ScrollViewOptions {
    pub follow: ScrollFollow,
    pub primary: bool,
    pub overscroll: Overscroll,
    pub scrollbar: ScrollViewScrollbar,
    pub scrollbar_track_style: Style,
    pub scrollbar_thumb_style: Style,
    pub scrollbar_hide_delay_ms: u64,
}

impl Default for ScrollViewOptions {
    fn default() -> Self {
        Self {
            follow: ScrollFollow::None,
            primary: false,
            overscroll: Overscroll::Chain,
            scrollbar: ScrollViewScrollbar::Hidden,
            scrollbar_track_style: Rc::new(|text| format!("\x1b[90m{text}\x1b[39m")),
            scrollbar_thumb_style: Rc::new(|text| format!("\x1b[37m{text}\x1b[39m")),
            scrollbar_hide_delay_ms: 1000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScrollViewScrollToOptions {
    pub disable_follow: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScrollbarHideTimer {
    pub revision: u64,
    pub delay_ms: u64,
}

pub struct ScrollView {
    pub(crate) child: LayoutComponent,
    container: Container,
    pub(crate) options: ScrollViewOptions,
    current_scroll_top: usize,
    content_height: usize,
    viewport_height: usize,
    following_end: bool,
    follow_suppressed_at_end: bool,
    request_render: Option<Rc<dyn Fn()>>,
    transient_scrollbar_visible: bool,
    scrollbar_active: bool,
    scrollbar_revision: u64,
    scrollbar_hide_timer: Option<ScrollbarHideTimer>,
    padded_lines: Option<(Lines, Lines)>,
}

impl ScrollView {
    pub fn new(child: impl Into<LayoutComponent>, options: ScrollViewOptions) -> Self {
        let child = child.into();
        let mut container = Container::default();
        container.add_child(child.component());
        Self {
            child,
            container,
            following_end: options.follow == ScrollFollow::End,
            options,
            current_scroll_top: 0,
            content_height: 0,
            viewport_height: 0,
            follow_suppressed_at_end: false,
            request_render: None,
            transient_scrollbar_visible: false,
            scrollbar_active: false,
            scrollbar_revision: 0,
            scrollbar_hide_timer: None,
            padded_lines: None,
        }
    }

    pub fn scroll_top(&self) -> usize {
        self.current_scroll_top
    }
    pub fn is_following_end(&self) -> bool {
        self.following_end
    }
    pub fn viewport_height(&self) -> usize {
        self.viewport_height
    }
    pub fn scrollbar(&self) -> ScrollViewScrollbar {
        self.options.scrollbar
    }
    pub fn is_scrollbar_active(&self) -> bool {
        self.scrollbar_active
    }
    pub fn primary(&self) -> bool {
        self.options.primary
    }
    pub fn overscroll(&self) -> Overscroll {
        self.options.overscroll
    }
    pub fn follow_end(&self) -> bool {
        self.options.follow == ScrollFollow::End
    }
    pub fn scrollbar_hide_timer(&self) -> Option<ScrollbarHideTimer> {
        self.scrollbar_hide_timer
    }

    pub fn is_scrollbar_visible(&self) -> bool {
        match self.scrollbar() {
            ScrollViewScrollbar::Always => self.viewport_height > 0,
            ScrollViewScrollbar::Auto => {
                self.max_scroll_top() > 0 && self.transient_scrollbar_visible
            }
            ScrollViewScrollbar::Hidden => false,
        }
    }

    pub fn set_scrollbar(&mut self, scrollbar: ScrollViewScrollbar) {
        if self.scrollbar() == scrollbar {
            return;
        }
        self.options.scrollbar = scrollbar;
        self.padded_lines = None;
        if scrollbar != ScrollViewScrollbar::Auto {
            self.hide_transient_scrollbar();
        } else if self.scrollbar_active {
            self.mark_scrollbar_activity();
        }
        self.request_render();
    }

    pub fn get_content_width(&self, width: usize) -> usize {
        if self.scrollbar() == ScrollViewScrollbar::Always && width > 1 {
            width - 1
        } else {
            width
        }
    }

    fn mark_scrollbar_activity(&mut self) {
        if self.scrollbar() != ScrollViewScrollbar::Auto || self.max_scroll_top() == 0 {
            return;
        }
        self.transient_scrollbar_visible = true;
        self.scrollbar_revision = self.scrollbar_revision.wrapping_add(1);
        self.scrollbar_hide_timer = (!self.scrollbar_active).then_some(ScrollbarHideTimer {
            revision: self.scrollbar_revision,
            delay_ms: self.options.scrollbar_hide_delay_ms,
        });
    }

    fn hide_transient_scrollbar(&mut self) {
        self.transient_scrollbar_visible = false;
        self.scrollbar_hide_timer = None;
    }

    pub fn expire_scrollbar(&mut self, revision: u64) {
        if self
            .scrollbar_hide_timer
            .is_some_and(|timer| timer.revision == revision)
        {
            self.hide_transient_scrollbar();
            self.request_render();
        }
    }

    pub fn set_scrollbar_active(&mut self, active: bool) {
        if active == self.scrollbar_active {
            return;
        }
        self.scrollbar_active = active;
        self.mark_scrollbar_activity();
        self.request_render();
    }

    pub fn scroll_to(&mut self, top: isize, options: ScrollViewScrollToOptions) {
        let max = self.max_scroll_top();
        let next = (top.max(0) as usize).min(max);
        let suppressed = options.disable_follow && next == max;
        let following_end = !suppressed && self.follow_end() && next == max;
        let moved = next != self.current_scroll_top;
        if !moved
            && following_end == self.following_end
            && suppressed == self.follow_suppressed_at_end
        {
            return;
        }
        self.current_scroll_top = next;
        self.following_end = following_end;
        self.follow_suppressed_at_end = suppressed;
        if moved {
            self.mark_scrollbar_activity();
        }
        self.request_render();
    }

    pub fn scroll_by(&mut self, requested: isize) -> isize {
        if requested == 0 {
            return 0;
        }
        let max = self.max_scroll_top();
        let start = if self.following_end {
            max
        } else {
            self.current_scroll_top
        };
        let next = start.saturating_add_signed(requested).min(max);
        let moved = next as isize - start as isize;
        let was_following = self.following_end;
        self.current_scroll_top = next;
        self.following_end = self.follow_end() && next == max;
        self.follow_suppressed_at_end = false;
        if moved != 0 {
            self.mark_scrollbar_activity();
        }
        if moved != 0 || self.following_end != was_following {
            self.request_render();
        }
        requested - moved
    }

    pub fn scroll_to_start(&mut self) {
        self.scroll_to_edge(0, self.follow_end() && self.max_scroll_top() == 0);
    }
    pub fn scroll_to_end(&mut self) {
        self.scroll_to_edge(self.max_scroll_top(), self.follow_end());
    }

    fn scroll_to_edge(&mut self, next: usize, follow: bool) {
        let changed = self.current_scroll_top != next || self.following_end != follow;
        self.current_scroll_top = next;
        self.following_end = follow;
        self.follow_suppressed_at_end = false;
        if changed {
            self.mark_scrollbar_activity();
            self.request_render();
        }
    }

    pub fn update_layout(
        &mut self,
        content_height: usize,
        viewport_height: usize,
        request_render: Rc<dyn Fn()>,
    ) {
        self.content_height = content_height;
        self.viewport_height = viewport_height;
        self.request_render = Some(request_render);
        let max = self.max_scroll_top();
        self.current_scroll_top = if self.following_end {
            max
        } else {
            self.current_scroll_top.min(max)
        };
        if self.current_scroll_top < max {
            self.follow_suppressed_at_end = false;
        }
        if self.follow_end() && self.current_scroll_top == max && !self.follow_suppressed_at_end {
            self.following_end = true;
        }
        if max == 0 {
            self.hide_transient_scrollbar();
        }
    }

    fn max_scroll_top(&self) -> usize {
        self.content_height.saturating_sub(self.viewport_height)
    }

    fn request_render(&self) {
        if let Some(request) = &self.request_render {
            request();
        }
    }
}

impl Component for ScrollView {
    fn render(&mut self, width: usize) -> Lines {
        let content_width = self.get_content_width(width);
        let part = self.child.component().borrow_mut().render(content_width);
        if content_width == width {
            return part;
        }
        if let Some((source, padded)) = &self.padded_lines
            && (Rc::ptr_eq(source, &part) || source == &part)
        {
            return padded.clone();
        }
        let padded = lines(part.iter().map(|line| format!("{line} ")));
        self.padded_lines = Some((part, padded.clone()));
        padded
    }

    fn invalidate(&mut self) {
        self.padded_lines = None;
        self.container.invalidate();
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        self.container.handle_mouse(event)
    }
}
