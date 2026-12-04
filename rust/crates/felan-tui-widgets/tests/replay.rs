use std::{cell::RefCell, rc::Rc};

use felan_tui_core::{
    Component, ComponentHandle, Lines, MouseButton, MouseEvent, MouseEventType, MouseResult,
    TuiHost, component_handle, dispatch_mouse_event, erase_component, lines,
    terminal_image::{
        CellDimensions, ImageDimensions, ImageProtocol, TerminalCapabilities, TerminalEnvironment,
        TerminalImagesHandle,
    },
};
use felan_tui_widgets as w;
use serde_json::{Value, json};

type Handle<T> = Rc<RefCell<T>>;
type Effects = Handle<Vec<Value>>;

struct Host(Effects);

impl TuiHost for Host {
    fn request_render(&self) {
        self.0.borrow_mut().push(json!("render"));
    }
    fn terminal_rows(&self) -> usize {
        24
    }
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

struct Fixed(Lines);

impl Component for Fixed {
    fn render(&mut self, _: usize) -> Lines {
        self.0.clone()
    }
}

enum Node {
    Plain(ComponentHandle),
    Text(Handle<w::Text>),
    Spacer(Handle<w::Spacer>),
    Box(Handle<w::Box>),
    Select(Handle<w::SelectList>),
    Vertical(Handle<w::VStack>),
    Horizontal(Handle<w::HStack>),
    Scroll(w::ScrollViewHandle),
    Loader(Handle<w::Loader>),
    Cancellable(Handle<w::CancellableLoader>),
    Image(Handle<w::Image>),
    Flash(Handle<w::AltScreenFlashContainer>),
}

impl Node {
    fn layout(&self) -> w::LayoutComponent {
        match self {
            Self::Plain(node) => node.clone().into(),
            Self::Text(node) => erase_component(node).into(),
            Self::Spacer(node) => erase_component(node).into(),
            Self::Box(node) => erase_component(node).into(),
            Self::Select(node) => erase_component(node).into(),
            Self::Vertical(node) => node.clone().into(),
            Self::Horizontal(node) => node.clone().into(),
            Self::Scroll(node) => node.clone().into(),
            Self::Loader(node) => erase_component(node).into(),
            Self::Cancellable(node) => erase_component(node).into(),
            Self::Image(node) => erase_component(node).into(),
            Self::Flash(node) => erase_component(node).into(),
        }
    }

    fn handle(&self) -> ComponentHandle {
        self.layout().component()
    }

    fn snapshot(&self, label: &str) -> Option<Value> {
        Some(match self {
            Self::Select(select) => json!([
                label,
                select.borrow().get_selected_item().map(|item| &item.value)
            ]),
            Self::Scroll(scroll) => {
                let scroll = scroll.borrow();
                json!([
                    label,
                    scroll.scroll_top(),
                    scroll.is_following_end(),
                    scroll.viewport_height(),
                    scrollbar_name(scroll.scrollbar()),
                    scroll.is_scrollbar_visible(),
                    scroll.is_scrollbar_active(),
                    scroll.scrollbar_hide_timer().map(|timer| timer.delay_ms),
                    scroll.primary(),
                    if scroll.overscroll() == w::Overscroll::Chain {
                        "chain"
                    } else {
                        "contain"
                    }
                ])
            }
            Self::Image(image) => json!([label, image.borrow().get_image_id()]),
            Self::Loader(loader) => json!([
                label,
                loader.borrow().timer().map(|timer| timer.interval_ms)
            ]),
            Self::Cancellable(loader) => {
                let loader = loader.borrow();
                json!([
                    label,
                    loader.aborted(),
                    loader.signal().aborted(),
                    loader.timer().map(|timer| timer.interval_ms)
                ])
            }
            _ => return None,
        })
    }
}

fn i(value: &Value) -> isize {
    value.as_f64().unwrap() as isize
}
fn u(value: &Value) -> usize {
    value.as_u64().unwrap() as usize
}
fn s(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn style(sgr: u64) -> w::Style {
    Rc::new(move |text| format!("\x1b[{sgr}m{text}\x1b[0m"))
}
fn opt_style(value: &Value) -> Option<w::Style> {
    value.as_u64().map(style)
}

fn scrollbar(value: &Value) -> w::ScrollViewScrollbar {
    match value.as_str().unwrap_or("hidden") {
        "hidden" => w::ScrollViewScrollbar::Hidden,
        "always" => w::ScrollViewScrollbar::Always,
        "auto" => w::ScrollViewScrollbar::Auto,
        unknown => panic!("Unknown scrollbar: {unknown}"),
    }
}

fn scrollbar_name(value: w::ScrollViewScrollbar) -> &'static str {
    match value {
        w::ScrollViewScrollbar::Always => "always",
        w::ScrollViewScrollbar::Hidden => "hidden",
        w::ScrollViewScrollbar::Auto => "auto",
    }
}

fn entry_options(value: &Value) -> w::StackEntryOptions {
    let visible = value["visibleAt"].as_array().map(|dims| {
        let (width, height) = (u(&dims[0]), u(&dims[1]));
        Rc::new(move |viewport: w::LayoutViewport| {
            viewport.width >= width && viewport.height >= height
        }) as Rc<dyn Fn(_) -> _>
    });
    w::StackEntryOptions {
        basis: value["basis"].as_u64().map(|n| n as usize),
        grow: value["grow"].as_u64().map(|n| n as usize),
        shrink: value["shrink"].as_u64().map(|n| n as usize),
        min_size: value["minSize"].as_u64().map(|n| n as usize),
        max_size: value["maxSize"].as_u64().map(|n| n as usize),
        visible,
    }
}

fn scroll_options(value: &Value) -> w::ScrollViewOptions {
    assert!(matches!(value["axis"].as_str(), None | Some("vertical")));
    let mut opts = w::ScrollViewOptions {
        follow: if value["follow"] == "end" {
            w::ScrollFollow::End
        } else {
            w::ScrollFollow::None
        },
        primary: value["primary"].as_bool().unwrap_or_default(),
        overscroll: if value["overscroll"] == "contain" {
            w::Overscroll::Contain
        } else {
            w::Overscroll::Chain
        },
        scrollbar: scrollbar(&value["scrollbar"]),
        ..w::ScrollViewOptions::default()
    };
    if let Some(colors) = value["colors"].as_array() {
        opts.scrollbar_track_style = opt_style(&colors[0]).unwrap();
        opts.scrollbar_thumb_style = opt_style(&colors[1]).unwrap();
    }
    if let Some(ms) = value["scrollbarHideDelayMs"].as_u64() {
        opts.scrollbar_hide_delay_ms = ms;
    }
    opts
}

fn frames(value: &Value) -> Option<w::LoaderIndicatorOptions> {
    value.is_object().then(|| w::LoaderIndicatorOptions {
        frames: value["frames"]
            .as_array()
            .map(|frames| frames.iter().map(|v| s(v).to_owned()).collect()),
        interval_ms: value["intervalMs"].as_u64(),
    })
}

fn mouse_kind(kind: &str) -> MouseEventType {
    match kind {
        "press" => MouseEventType::Press,
        "click" => MouseEventType::Click,
        "wheel" => MouseEventType::Wheel,
        "move" => MouseEventType::Move,
        _ => panic!("Unknown mouse kind {kind}"),
    }
}

fn mouse_kind_name(kind: MouseEventType) -> &'static str {
    match kind {
        MouseEventType::Press => "press",
        MouseEventType::Release => "release",
        MouseEventType::Click => "click",
        MouseEventType::Wheel => "wheel",
        MouseEventType::Move => "move",
        MouseEventType::Drag => "drag",
    }
}

struct Replay {
    nodes: Vec<(String, Node)>,
    effects: Effects,
    render: Rc<dyn Fn()>,
    images: TerminalImagesHandle,
    image_context: Rc<w::ImageContext>,
    width: usize,
    height: Option<usize>,
    last_frame: Option<w::LayoutFrame>,
    flash_timers: Vec<(String, u64)>,
}

impl Replay {
    fn new(width: usize, height: Option<usize>) -> Self {
        let effects = Effects::default();
        let render = {
            let effects = effects.clone();
            Rc::new(move || effects.borrow_mut().push(json!("render")))
        };
        let images = TerminalImagesHandle::default();
        images.borrow_mut().set_capabilities(TerminalCapabilities {
            images: None,
            true_color: false,
            hyperlinks: false,
        });
        let image_context = Rc::new(w::ImageContext::new(
            images.clone(),
            Environment,
            Some("/home/example".into()),
        ));
        Self {
            nodes: Vec::new(),
            effects,
            render,
            images,
            image_context,
            width,
            height,
            last_frame: None,
            flash_timers: Vec::new(),
        }
    }

    fn add(&mut self, label: &str, node: Node) {
        if let Some((_, previous)) = self.nodes.iter_mut().find(|(key, _)| key == label) {
            *previous = node;
        } else {
            self.nodes.push((label.to_owned(), node));
        }
    }

    fn find(&self, label: &str) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|(key, _)| key == label)
            .map(|(_, node)| node)
    }
    fn get(&self, label: &str) -> &Node {
        self.find(label).unwrap()
    }

    fn identity(&self, value: &ComponentHandle) -> Option<&str> {
        self.nodes
            .iter()
            .find(|(_, node)| Rc::ptr_eq(&node.handle(), value))
            .map(|(name, _)| name.as_str())
    }

    fn construct(&self, op: &str, id: &str, args: &[Value]) -> Option<Node> {
        let null = Value::Null;
        let arg = |index: usize| args.get(index).unwrap_or(&null);
        Some(match op {
            "text" => Node::Text(component_handle(w::Text::new(
                arg(0).as_str().unwrap_or_default(),
                arg(1).as_u64().unwrap_or(1) as usize,
                arg(2).as_u64().unwrap_or(1) as usize,
                opt_style(arg(3)),
            ))),
            "truncated" => Node::Plain(erase_component(&component_handle(w::TruncatedText::new(
                s(arg(0)),
                arg(1).as_u64().unwrap_or(0) as usize,
                arg(2).as_u64().unwrap_or(0) as usize,
            )))),
            "spacer" => Node::Spacer(component_handle(w::Spacer::new(
                arg(0).as_u64().unwrap_or(1) as usize,
            ))),
            "box" => Node::Box(component_handle(w::Box::new(
                arg(0).as_u64().unwrap_or(1) as usize,
                arg(1).as_u64().unwrap_or(1) as usize,
                opt_style(arg(2)),
            ))),
            "fixed" => Node::Plain(erase_component(&component_handle(Fixed(lines(
                arg(0).as_array().unwrap().iter().map(s),
            ))))),
            "region" => {
                let effects = self.effects.clone();
                let id = id.to_owned();
                let kind = s(arg(1)).to_owned();
                let handler = Box::new(move |event: MouseEvent| {
                    let event_kind = mouse_kind_name(event.kind);
                    effects.borrow_mut().push(json!([
                        "mouse",
                        id,
                        event_kind,
                        event.x,
                        event.y,
                        event.width,
                        event.height,
                        event.shift
                    ]));
                    (kind == "all" || kind == event_kind).then_some(MouseResult {
                        capture: true,
                        focus: true,
                        render: Some(false),
                        ..MouseResult::default()
                    })
                });
                Node::Plain(erase_component(&component_handle(w::MouseRegion::new(
                    self.get(s(arg(0))).handle(),
                    handler,
                ))))
            }
            "select" => {
                let items = arg(0)
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| w::SelectItem {
                        value: s(&item["value"]).into(),
                        label: s(&item["label"]).into(),
                        description: item["description"].as_str().map(str::to_owned),
                    })
                    .collect();
                let layout = arg(2);
                let custom = layout["custom"] == true;
                let truncate: w::TruncatePrimary = Rc::new(|ctx| {
                    format!(
                        "{}{}/{}:{}:{}界",
                        if ctx.is_selected { '*' } else { '-' },
                        ctx.max_width,
                        ctx.column_width,
                        ctx.text,
                        ctx.item.value
                    )
                });
                let mut select = w::SelectList::new(
                    items,
                    u(arg(1)),
                    w::SelectListTheme {
                        selected_prefix: style(31),
                        selected_text: style(32),
                        description: style(33),
                        scroll_info: style(34),
                        no_match: style(35),
                    },
                    w::SelectListLayoutOptions {
                        min_primary_column_width: layout["minPrimaryColumnWidth"]
                            .as_i64()
                            .map(|w| w as isize),
                        max_primary_column_width: layout["maxPrimaryColumnWidth"]
                            .as_i64()
                            .map(|w| w as isize),
                        truncate_primary: custom.then_some(truncate),
                    },
                );
                let effects = self.effects.clone();
                select.on_select = Some(Box::new(move |item| {
                    effects.borrow_mut().push(json!(["select", item.value]))
                }));
                let effects = self.effects.clone();
                select.on_selection_change = Some(Box::new(move |item| {
                    effects.borrow_mut().push(json!(["change", item.value]))
                }));
                let effects = self.effects.clone();
                select.on_cancel =
                    Some(Box::new(move || effects.borrow_mut().push(json!("cancel"))));
                Node::Select(component_handle(select))
            }
            "vstack" | "hstack" => {
                let options = w::StackOptions {
                    gap: u(arg(0)),
                    align: match s(arg(1)) {
                        "start" => w::StackAlign::Start,
                        "center" => w::StackAlign::Center,
                        "end" => w::StackAlign::End,
                        "stretch" => w::StackAlign::Stretch,
                        unknown => panic!("Unknown alignment: {unknown}"),
                    },
                };
                let entries = arg(2)
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|entry| {
                        w::StackEntry::new(
                            self.get(s(&entry[0])).layout(),
                            entry_options(&entry[1]),
                        )
                    })
                    .collect();
                if op == "vstack" {
                    Node::Vertical(component_handle(w::VStack::new(entries, options)))
                } else {
                    Node::Horizontal(component_handle(w::HStack::new(entries, options)))
                }
            }
            "scroll" => Node::Scroll(component_handle(w::ScrollView::new(
                self.get(s(arg(0))).layout(),
                scroll_options(arg(1)),
            ))),
            "loader" | "cancellable" => {
                let host = Rc::new(Host(self.effects.clone()));
                let message = arg(0).as_str().map(str::to_owned);
                let indicator = frames(arg(1));
                if op == "loader" {
                    Node::Loader(component_handle(w::Loader::new(
                        host,
                        style(36),
                        style(37),
                        message,
                        indicator,
                    )))
                } else {
                    let mut loader =
                        w::CancellableLoader::new(host, style(36), style(37), message, indicator);
                    let effects = self.effects.clone();
                    loader.on_abort =
                        Some(Box::new(move || effects.borrow_mut().push(json!("abort"))));
                    Node::Cancellable(component_handle(loader))
                }
            }
            "image" => {
                let options = arg(2);
                let options = w::ImageOptions {
                    max_width_cells: options["maxWidthCells"].as_f64(),
                    max_height_cells: options["maxHeightCells"].as_f64(),
                    filename: options["filename"].as_str().map(str::to_owned),
                    image_id: options["imageId"].as_u64().map(|n| n as u32),
                };
                let dimensions = arg(3).as_array().map(|v| ImageDimensions {
                    width_px: u(&v[0]) as u32,
                    height_px: u(&v[1]) as u32,
                });
                Node::Image(component_handle(w::Image::new(
                    self.image_context.clone(),
                    s(arg(0)),
                    s(arg(1)),
                    w::ImageTheme {
                        fallback_color: style(35),
                    },
                    options,
                    dimensions,
                )))
            }
            "flash-container" => Node::Flash(component_handle(w::AltScreenFlashContainer::new(
                self.render.clone(),
            ))),
            _ => return None,
        })
    }

    fn step(&mut self, step: &Value) -> Value {
        let step = step.as_array().unwrap();
        let op = s(&step[0]);
        let id = step.get(1).unwrap_or(&Value::Null);
        let label = id.as_str().unwrap_or("");
        let args = step.get(2..).unwrap_or_default();
        let arg = |i: usize| args.get(i).unwrap_or(&Value::Null);
        if let Some(node) = self.construct(op, label, args) {
            self.add(label, node);
            return Value::Null;
        }
        match op {
            "capabilities" => {
                let images = match id.as_str() {
                    Some("kitty") => Some(ImageProtocol::Kitty),
                    Some("iterm2") => Some(ImageProtocol::ITerm2),
                    _ => None,
                };
                self.images
                    .borrow_mut()
                    .set_capabilities(TerminalCapabilities {
                        images,
                        true_color: false,
                        hyperlinks: arg(0) == true,
                    });
            }
            "cells" => self
                .images
                .borrow_mut()
                .set_cell_dimensions(CellDimensions {
                    width_px: u(id) as u32,
                    height_px: u(arg(0)) as u32,
                }),
            "transcoder" => {
                let transcoder = id.as_str().map(|data| {
                    let png = (data != "fail").then(|| Rc::<str>::from(data));
                    let effects = self.effects.clone();
                    let f: w::ImageTranscoder = Rc::new(move |data, mime| {
                        effects.borrow_mut().push(json!(["transcode", data, mime]));
                        png.clone()
                    });
                    f
                });
                self.image_context.set_image_transcoder(transcoder);
            }
            "timeouts" => {
                for (_, node) in &self.nodes {
                    if let Node::Scroll(node) = node {
                        let timer = node.borrow().scrollbar_hide_timer();
                        if let Some(timer) = timer {
                            node.borrow_mut().expire_scrollbar(timer.revision);
                        }
                    }
                }
                for (id, timer) in self.flash_timers.drain(..) {
                    if let Some((_, Node::Flash(node))) =
                        self.nodes.iter().find(|(label, _)| label == &id)
                    {
                        node.borrow_mut().expire(timer);
                    }
                }
            }
            "reuse" => {}
            "flash" => {
                let Node::Flash(flash) = self.get(label) else {
                    panic!("Expected flash container");
                };
                let timer = flash.borrow_mut().flash(s(arg(0)), arg(1).as_i64());
                self.flash_timers.push((label.to_owned(), timer.id));
                return json!([timer.id, timer.delay_ms]);
            }
            "expireFlash" => {
                let id = u(arg(0)) as u64;
                self.flash_timers
                    .retain(|(node, timer)| node != label || *timer != id);
                let Node::Flash(flash) = self.get(label) else {
                    panic!("Expected flash container");
                };
                flash.borrow_mut().expire(id);
            }
            _ => return self.modify(self.get(label), op, args),
        }
        Value::Null
    }

    fn modify(&self, node: &Node, op: &str, args: &[Value]) -> Value {
        let arg = |i: usize| args.get(i).unwrap_or(&Value::Null);
        match op {
            "invalidate" => node.handle().borrow_mut().invalidate(),
            "key" => node.handle().borrow_mut().handle_input(s(arg(0))),
            "mouse" => {
                let kind = mouse_kind(s(arg(0)));
                let x = i(arg(1));
                let y = i(arg(2));
                let event = MouseEvent {
                    kind,
                    x,
                    y,
                    button: if kind == MouseEventType::Wheel {
                        MouseButton::None
                    } else {
                        MouseButton::Left
                    },
                    screen_x: x + 3,
                    screen_y: y + 4,
                    width: self.width,
                    height: 14,
                    shift: true,
                    alt: false,
                    ctrl: false,
                    wheel_delta: arg(3).as_i64().map(|d| d as isize),
                    click_count: None,
                };
                return dispatch_mouse_event(&node.handle(), event).map_or(Value::Null, |mouse| {
                    json!([
                        mouse.result.handled,
                        mouse.result.capture,
                        mouse.result.focus,
                        mouse.result.render,
                        self.identity(&mouse.target.component),
                        mouse.target.origin_x,
                        mouse.target.origin_y,
                        mouse.target.width,
                        mouse.target.height,
                        mouse
                            .focus_target
                            .as_ref()
                            .and_then(|target| self.identity(target)),
                    ])
                });
            }
            _ => match node {
                Node::Text(text) => {
                    let mut text = text.borrow_mut();
                    match op {
                        "setText" => text.set_text(s(arg(0))),
                        "setPaddingX" => text.set_padding_x(u(arg(0))),
                        "setCustomBgFn" => text.set_custom_bg_fn(opt_style(arg(0))),
                        _ => panic!("Unknown Text operation {op}"),
                    }
                }
                Node::Spacer(spacer) if op == "setLines" => {
                    spacer.borrow_mut().set_lines(u(arg(0)))
                }
                Node::Box(b) => {
                    let mut b = b.borrow_mut();
                    match op {
                        "add" => b.add_child(self.get(s(arg(0))).handle()),
                        "remove" => b.remove_child(&self.get(s(arg(0))).handle()),
                        "clear" => b.clear(),
                        "setBgFn" => b.set_bg_fn(opt_style(arg(0))),
                        "setPaddingX" => b.set_padding_x(u(arg(0))),
                        _ => panic!("Unknown Box operation {op}"),
                    }
                }
                Node::Select(select) => match op {
                    "setFilter" => select.borrow_mut().set_filter(s(arg(0))),
                    "setSelectedIndex" => select.borrow_mut().set_selected_index(i(arg(0))),
                    _ => panic!("Unknown SelectList operation {op}"),
                },
                Node::Vertical(stack) => self.stack_op(&mut stack.borrow_mut(), op, args),
                Node::Horizontal(stack) => self.stack_op(&mut stack.borrow_mut(), op, args),
                Node::Scroll(scroll) => {
                    let mut scroll = scroll.borrow_mut();
                    match op {
                        "setScrollbar" => scroll.set_scrollbar(scrollbar(arg(0))),
                        "setScrollbarActive" => {
                            scroll.set_scrollbar_active(arg(0).as_bool().unwrap())
                        }
                        "scrollTo" => scroll.scroll_to(
                            i(arg(0)),
                            w::ScrollViewScrollToOptions {
                                disable_follow: arg(1) == true,
                            },
                        ),
                        "scrollBy" => return json!(scroll.scroll_by(i(arg(0)))),
                        "scrollToStart" => scroll.scroll_to_start(),
                        "scrollToEnd" => scroll.scroll_to_end(),
                        "updateLayout" => {
                            scroll.update_layout(u(arg(0)), u(arg(1)), self.render.clone())
                        }
                        _ => panic!("Unknown ScrollView operation {op}"),
                    }
                }
                Node::Loader(loader) => Self::loader_op(&mut loader.borrow_mut(), op, args),
                Node::Cancellable(loader) if op == "dispose" => loader.borrow_mut().dispose(),
                Node::Cancellable(loader) => Self::loader_op(&mut loader.borrow_mut(), op, args),
                Node::Flash(flash) if op == "dispose" => flash.borrow_mut().dispose(),
                _ => panic!("Unexpected operation {op}"),
            },
        }
        Value::Null
    }

    fn stack_op<const H: bool>(&self, stack: &mut w::Stack<H>, op: &str, args: &[Value]) {
        match op {
            "add" => stack.add_child(
                self.get(s(&args[0])).layout(),
                entry_options(args.get(1).unwrap_or(&Value::Null)),
            ),
            "remove" => stack.remove_child(&self.get(s(&args[0])).handle()),
            "clear" => stack.clear(),
            _ => panic!("Unknown Stack operation {op}"),
        }
    }

    fn loader_op(loader: &mut w::Loader, op: &str, args: &[Value]) {
        match op {
            "ticks" => {
                for _ in 0..u(&args[0]) {
                    loader.tick();
                }
            }
            "start" => loader.start(),
            "stop" => loader.stop(),
            "setMessage" => loader.set_message(s(&args[0])),
            "setIndicator" => loader.set_indicator(frames(&args[0])),
            "setPaddingX" => loader.set_padding_x(u(&args[0])),
            "setCustomBgFn" => loader.set_custom_bg_fn(opt_style(&args[0])),
            "setText" => loader.set_text(s(&args[0])),
            _ => panic!("Unknown Loader operation {op}"),
        }
    }

    fn record_step(&mut self, step: &Value) -> Value {
        let result = self.step(step);
        let reuse = step[0] == "reuse" || (step[0] == "scrollBy" && step[3] == true);
        let rendered = self.render_root(reuse);
        let effects = self.effects.take();
        let state: Vec<_> = self
            .nodes
            .iter()
            .filter_map(|(name, node)| node.snapshot(name))
            .collect();
        json!([rendered, result, effects, state])
    }

    fn render_root(&mut self, reuse: bool) -> Value {
        let Some(root) = self.find("root").map(Node::layout) else {
            return Value::Null;
        };
        let Some(height) = self.height else {
            return render_lines(&root.component().borrow_mut().render(self.width));
        };
        let cache = self
            .last_frame
            .as_ref()
            .filter(|_| reuse)
            .map(|frame| &frame.render_cache);
        let frame = w::render_layout_frame(
            &root,
            self.width,
            height,
            self.render.clone(),
            &self.images,
            cache,
        );
        let points = [
            (0, 0),
            (frame.width as isize - 1, frame.height as isize - 1),
            (1, 1),
            (0, frame.height as isize),
        ];
        let paths: Vec<_> = points
            .into_iter()
            .map(|(x, y)| {
                let boxes: Vec<_> = w::get_layout_boxes_at(&frame, x, y)
                    .into_iter()
                    .map(|b| self.identity(&b.component))
                    .collect();
                let scrolls: Vec<_> = w::get_scroll_views_at(&frame, x, y)
                    .into_iter()
                    .map(|scroll| self.identity(&erase_component(scroll)))
                    .collect();
                json!([boxes, scrolls])
            })
            .collect();
        let primary = frame.primary_scroll_view.as_ref();
        let output = json!([
            render_lines(&frame.lines),
            self.tree(&frame, &frame.root),
            primary.and_then(|scroll| self.identity(&erase_component(scroll))),
            primary
                .and_then(|scroll| w::get_scroll_view_box(&frame, scroll))
                .map(|layout| rect(layout.rect)),
            paths,
        ]);
        self.last_frame = Some(frame);
        output
    }

    fn tree(&self, frame: &w::LayoutFrame, b: &w::LayoutBox) -> Value {
        let children: Vec<_> = b.children.iter().map(|b| self.tree(frame, b)).collect();
        json!([
            self.identity(&b.component),
            frame
                .parent_of(b)
                .and_then(|parent| self.identity(&parent.component)),
            rect(b.rect),
            rect(b.clip),
            b.layer,
            b.line_offset,
            b.scroll_content_lines.as_ref().map(|lines| lines.len()),
            geometry(b, false),
            geometry(b, true),
            children
        ])
    }
}

fn render_lines(lines: &Lines) -> Value {
    json!(lines.iter().map(|line| line.as_ref()).collect::<Vec<_>>())
}
fn rect(r: w::LayoutRect) -> Value {
    json!([r.x, r.y, r.width, r.height])
}
fn geometry(b: &w::LayoutBox, include_hidden: bool) -> Value {
    w::get_scrollbar_geometry(b, include_hidden).map_or(Value::Null, |g| {
        json!([
            g.column,
            g.track_top,
            g.track_height,
            g.thumb_top,
            g.thumb_height,
            g.max_scroll_top
        ])
    })
}

#[test]
fn replay_widgets() {
    let mut cases = 0;
    let mut steps = 0;
    let mut failures = Vec::new();
    let only = std::env::var("FELAN_WIDGET_CASE").ok();
    for row in include_str!("../cases/widgets.jsonl").lines() {
        let case = felan_json::parse(row).unwrap();
        let name = s(&case[0]);
        if only
            .as_ref()
            .is_some_and(|pattern| !name.starts_with(pattern))
        {
            continue;
        }
        let width = u(&case[1]);
        let height = case[2].as_u64().map(|n| n as usize);
        let actions = case[3].as_array().unwrap();
        let expected = case[4].as_array().unwrap();
        assert_eq!(actions.len(), expected.len());
        let mut replay = Replay::new(width, height);
        cases += 1;
        for (index, (step, want)) in actions.iter().zip(expected).enumerate() {
            steps += 1;
            let got = replay.record_step(step);
            let got = felan_json::to_string(&got);
            let want = felan_json::to_string(want);
            if got != want {
                failures.push(format!(
                    "{name}@{width} step {} {}\n  JS   {want}\n  Rust {got}",
                    index + 1,
                    s(&step[0])
                ));
            }
        }
    }
    assert!(cases > 0);
    eprintln!(
        "{cases} recorded cases. {} of {steps} steps matched byte for byte.",
        steps - failures.len()
    );
    assert!(
        failures.is_empty(),
        "{}\n{}",
        failures
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
        failures
            .iter()
            .map(|failure| failure.lines().next().unwrap())
            .collect::<Vec<_>>()
            .join("\n")
    );
}
