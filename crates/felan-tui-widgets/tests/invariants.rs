use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use felan_tui_core::{
    Component, Lines, TuiHost, component_handle, erase_component, lines,
    terminal_image::{
        ImageProtocol, TerminalCapabilities, TerminalEnvironment, TerminalImagesHandle,
    },
};
use felan_tui_widgets as w;

#[test]
fn text_and_box_retain_lines_until_their_inputs_change() {
    let child = component_handle(w::Text::new("content", 0, 0, None));
    let text_lines = child.borrow_mut().render(20);
    child.borrow_mut().set_text("content");
    assert!(Rc::ptr_eq(&text_lines, &child.borrow_mut().render(20)));

    let background = Rc::new(Cell::new(44));
    let style: w::Style = {
        let background = background.clone();
        Rc::new(move |text| format!("\x1b[{}m{text}\x1b[0m", background.get()))
    };
    let mut boxed = w::Box::new(0, 1, Some(style.clone()));
    boxed.add_child(erase_component(&child));
    let first = boxed.render(20);
    boxed.set_bg_fn(Some(style));
    child.borrow_mut().invalidate();
    assert!(Rc::ptr_eq(&first, &boxed.render(20)));

    background.set(45);
    let restyled = boxed.render(20);
    assert_ne!(first, restyled);
    assert!(Rc::ptr_eq(&restyled, &boxed.render(20)));
    child.borrow_mut().set_text("changed");
    assert_ne!(restyled, boxed.render(20));
}

struct Document {
    count: Rc<Cell<usize>>,
    lines: Lines,
}

impl Component for Document {
    fn render(&mut self, _: usize) -> Lines {
        self.count.set(self.count.get() + 1);
        self.lines.clone()
    }
}

#[test]
fn layout_scroll_reuses_the_document_and_shares_visible_lines() {
    let count = Rc::new(Cell::new(0));
    let content = lines((0..400).map(|row| row.to_string()));
    let document = component_handle(Document {
        count: count.clone(),
        lines: content.clone(),
    });
    let scroll = component_handle(w::ScrollView::new(
        erase_component(&document),
        w::ScrollViewOptions::default(),
    ));
    let root = scroll.clone().into();
    let request = Rc::new(|| {});
    let images = TerminalImagesHandle::default();
    let first = w::render_layout_frame(&root, 40, 4, request.clone(), &images, None);
    let renders = count.get();
    assert!(renders > 0);
    scroll.borrow_mut().scroll_to_end();
    let moved = w::render_layout_frame(
        &root,
        40,
        4,
        request.clone(),
        &images,
        Some(&first.render_cache),
    );
    assert_eq!(renders, count.get());
    assert!(!Rc::ptr_eq(&first.lines[0], &moved.lines[0]));
    assert!(Rc::ptr_eq(
        moved.lines.last().unwrap(),
        content.last().unwrap()
    ));
    let _resized =
        w::render_layout_frame(&root, 20, 4, request, &images, Some(&moved.render_cache));
    assert!(count.get() > renders);
}

#[test]
fn scroll_view_ignores_a_stale_hide_timer() {
    let mut scroll = w::ScrollView::new(
        erase_component(&component_handle(w::Spacer::default())),
        w::ScrollViewOptions {
            scrollbar: w::ScrollViewScrollbar::Auto,
            ..Default::default()
        },
    );
    scroll.update_layout(80, 10, Rc::new(|| {}));
    scroll.scroll_by(1);
    let old = scroll.scrollbar_hide_timer().unwrap();
    scroll.scroll_by(2);
    let new = scroll.scrollbar_hide_timer().unwrap();
    assert_ne!(old.revision, new.revision);
    scroll.expire_scrollbar(old.revision);
    assert!(scroll.is_scrollbar_visible());
    scroll.expire_scrollbar(new.revision);
    assert!(!scroll.is_scrollbar_visible());
}

struct Host;

impl TuiHost for Host {
    fn request_render(&self) {}
    fn terminal_rows(&self) -> usize {
        24
    }
}

#[test]
fn abort_signal_notifies_listeners_once() {
    let style: w::Style = Rc::new(str::to_owned);
    let mut loader = w::CancellableLoader::new(Rc::new(Host), style.clone(), style, None, None);
    let signal = loader.signal();
    let notices = Arc::new(AtomicUsize::new(0));
    let listener = notices.clone();
    let status = signal.clone();
    assert!(signal.on_abort(move || {
        assert!(status.aborted());
        listener.fetch_add(1, Ordering::Relaxed);
    }));
    loader.handle_input("\x1b");
    assert!(signal.aborted());
    let after_first = notices.load(Ordering::Relaxed);
    assert_ne!(after_first, 0);
    loader.handle_input("\x1b");
    assert_eq!(after_first, notices.load(Ordering::Relaxed));
    assert!(!signal.on_abort(|| panic!("A late listener must not run")));
}

struct Environment;

impl TerminalEnvironment for Environment {
    fn env(&self, _: &str) -> Option<&str> {
        None
    }
    fn is_windows(&self) -> bool {
        false
    }
    fn tmux_forwards_hyperlinks(&self) -> bool {
        false
    }
}

#[test]
fn image_allocates_its_id_once() {
    let images = TerminalImagesHandle::default();
    images.borrow_mut().set_capabilities(TerminalCapabilities {
        images: Some(ImageProtocol::Kitty),
        true_color: false,
        hyperlinks: false,
    });
    let context = Rc::new(w::ImageContext::new(images, Environment, None));
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==";
    let mut image = w::Image::new(
        context,
        png,
        "image/png",
        w::ImageTheme::default(),
        w::ImageOptions::default(),
        None,
    );
    assert!(image.get_image_id().is_none());
    let first = image.render(10);
    assert!(Rc::ptr_eq(&first, &image.render(10)));
    let id = image.get_image_id().unwrap();
    assert!(id > 0);
    image.invalidate();
    assert!(!Rc::ptr_eq(&first, &image.render(40)));
    assert_eq!(image.get_image_id(), Some(id));
}
