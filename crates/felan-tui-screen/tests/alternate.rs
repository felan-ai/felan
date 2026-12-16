use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    io,
    rc::Rc,
    time::{Duration, Instant},
};

use felan_tui_core::{
    Component, ComponentHandle, Focusable, Lines, MouseEvent, MouseEventType, MouseResponse,
    MouseResult, component_handle, erase_component, lines,
    terminal_image::{ImageProtocol, KittyImageMetadata, TerminalCapabilities},
};
use felan_tui_screen::{
    AltScreenOptions, OverlayHandle, OverlayOptions, SizeValue, Terminal, Tui, TuiOptions,
    WheelScrollAccelerator, WheelScrollLines,
};
use felan_tui_widgets::{
    ScrollFollow, ScrollView, ScrollViewOptions, ScrollViewScrollbar, SelectItem, SelectList,
    StackEntry, StackEntryOptions, VStack,
};
use serde_json::{Value as V, json};

type Events = Rc<RefCell<Vec<V>>>;

struct Fake {
    size: Rc<Cell<(usize, usize)>>,
    writes: Rc<RefCell<Vec<String>>>,
    events: Events,
}

impl Terminal for Fake {
    fn start(&mut self) -> io::Result<()> {
        self.events.borrow_mut().push(json!(["start"]));
        Ok(())
    }
    fn stop(&mut self) -> io::Result<()> {
        self.events.borrow_mut().push(json!(["stop"]));
        Ok(())
    }
    fn write(&mut self, data: &str) -> io::Result<()> {
        self.writes.borrow_mut().push(data.to_owned());
        Ok(())
    }
    fn columns(&self) -> usize {
        self.size.get().0
    }
    fn rows(&self) -> usize {
        self.size.get().1
    }
}

struct FixtureComponent {
    id: String,
    lines: Lines,
    focused: bool,
    mouse: bool,
    count_draws: bool,
    events: Events,
}

impl Focusable for FixtureComponent {
    fn focused(&self) -> bool {
        self.focused
    }
    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }
}

impl Component for FixtureComponent {
    fn render(&mut self, width: usize) -> Lines {
        if self.count_draws {
            self.events
                .borrow_mut()
                .push(json!(["render", self.id, width]));
        }
        self.lines.clone()
    }
    fn invalidate(&mut self) {
        self.events
            .borrow_mut()
            .push(json!(["invalidate", self.id]));
    }
    fn handle_input(&mut self, data: &str) {
        self.events
            .borrow_mut()
            .push(json!(["input", self.id, data]));
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        if !self.mouse {
            return None;
        }
        let kind = match event.kind {
            MouseEventType::Press => "press",
            MouseEventType::Release => "release",
            MouseEventType::Move => "move",
            MouseEventType::Drag => "drag",
            MouseEventType::Click => "click",
            MouseEventType::Wheel => "wheel",
        };
        self.events.borrow_mut().push(json!([
            "mouse",
            self.id,
            kind,
            event.x,
            event.y,
            event.width,
            event.height,
            event.click_count
        ]));
        Some(MouseResponse::Direct(MouseResult {
            capture: true,
            focus: true,
            ..Default::default()
        }))
    }
}

fn text(value: &V) -> &str {
    value.as_str().unwrap()
}
fn enabled(value: &V) -> bool {
    value.as_bool().unwrap_or_default()
}
fn number(value: &V) -> usize {
    value.as_u64().unwrap() as usize
}
fn wheel(value: &V) -> WheelScrollLines {
    if value.as_str() == Some("auto") {
        WheelScrollLines::Auto
    } else {
        WheelScrollLines::Fixed(value.as_f64().unwrap_or(1.0))
    }
}

struct Replay {
    tui: Tui,
    now: Instant,
    size: Rc<Cell<(usize, usize)>>,
    writes: Rc<RefCell<Vec<String>>>,
    events: Events,
    components: BTreeMap<String, Rc<RefCell<FixtureComponent>>>,
    overlays: BTreeMap<String, OverlayHandle>,
    count_draws: bool,
}

impl Replay {
    fn new(options: &V) -> Self {
        let size = Rc::new(Cell::new((
            number(&options["columns"]),
            number(&options["rows"]),
        )));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let events = Rc::new(RefCell::new(Vec::new()));
        let terminal = Fake {
            size: size.clone(),
            writes: writes.clone(),
            events: events.clone(),
        };
        let options_tui = TuiOptions {
            show_hardware_cursor: enabled(&options["hardware"]),
            ..Default::default()
        };
        let images = match options["images"].as_str() {
            Some("kitty") => Some(ImageProtocol::Kitty),
            Some("iterm2") => Some(ImageProtocol::ITerm2),
            _ => None,
        };
        let options_alt = AltScreenOptions {
            wheel_scroll_lines: wheel(&options["wheel"]),
            accelerate_wheel: Some(true),
            button_motion_only: Some(enabled(&options["buttonMotion"])),
            mouse: options["mouse"].as_bool().unwrap_or(true),
            capabilities: Some(TerminalCapabilities {
                images,
                ..Default::default()
            }),
            scroll_to_end_indicator: enabled(&options["endLabel"])
                .then(|| Rc::new(|| " End ↓ ".to_owned()) as _),
            ..Default::default()
        };
        let now = Instant::now();
        let tui = Tui::new_alternate_at(terminal, options_tui, options_alt, now);
        Self {
            tui,
            now,
            size,
            writes,
            events,
            components: BTreeMap::new(),
            overlays: BTreeMap::new(),
            count_draws: enabled(&options["countDraws"]),
        }
    }

    fn make_component(&mut self, name: &str, values: &V, mouse: bool) -> ComponentHandle {
        let component = component_handle(FixtureComponent {
            id: name.into(),
            lines: lines(values.as_array().unwrap().iter().map(text)),
            focused: false,
            mouse,
            count_draws: self.count_draws,
            events: self.events.clone(),
        });
        self.components.insert(name.into(), component.clone());
        erase_component(&component)
    }

    fn step(&mut self, op: &V) -> io::Result<V> {
        let [a, b, c, d] = [&op[1], &op[2], &op[3], &op[4]];
        match text(&op[0]) {
            "start" => self.tui.start()?,
            "stop" => self.tui.stop(enabled(a))?,
            "add" => {
                let component = self.make_component(text(a), b, false);
                self.tui.add_child(component);
            }
            "set" => {
                self.components[text(a)].borrow_mut().lines =
                    lines(b.as_array().unwrap().iter().map(text))
            }
            "scroll-root" => {
                let content = self.make_component("doc", a, false);
                let scrollbar = match text(b) {
                    "always" => ScrollViewScrollbar::Always,
                    "auto" => ScrollViewScrollbar::Auto,
                    "hidden" => ScrollViewScrollbar::Hidden,
                    other => panic!("unknown scrollbar {other}"),
                };
                let scroll = component_handle(ScrollView::new(
                    content,
                    ScrollViewOptions {
                        follow: ScrollFollow::End,
                        primary: true,
                        scrollbar,
                        scrollbar_hide_delay_ms: 650,
                        ..Default::default()
                    },
                ));
                let footer = self.make_component("footer", c, enabled(d));
                let stack = component_handle(VStack::new(
                    vec![
                        StackEntry::new(
                            scroll,
                            StackEntryOptions {
                                basis: Some(0),
                                grow: Some(1),
                                min_size: Some(0),
                                ..Default::default()
                            },
                        ),
                        StackEntry::new(
                            footer,
                            StackEntryOptions {
                                shrink: Some(0),
                                ..Default::default()
                            },
                        ),
                    ],
                    Default::default(),
                ));
                self.tui.set_layout_root(Some(stack.into()));
            }
            "scroll" => self.tui.scroll_by(number(a) as isize),
            "register-kitty" => self
                .tui
                .terminal_images()
                .borrow_mut()
                .register_kitty_image_metadata(KittyImageMetadata {
                    image_id: 7,
                    columns: 4,
                    rows: 2,
                    width_px: 36,
                    height_px: 36,
                }),
            "select-list" => {
                let items = a
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| SelectItem {
                        value: text(value).into(),
                        label: text(value).into(),
                        description: None,
                    })
                    .collect();
                let mut list = SelectList::new(items, 3, Default::default(), Default::default());
                let events = self.events.clone();
                list.on_select = Some(Box::new(move |item| {
                    events.borrow_mut().push(json!(["select", item.value]))
                }));
                let events = self.events.clone();
                list.on_cancel = Some(Box::new(move || {
                    events.borrow_mut().push(json!(["cancel"]))
                }));
                let events = self.events.clone();
                list.on_selection_change = Some(Box::new(move |item| {
                    events
                        .borrow_mut()
                        .push(json!(["selection-change", item.value]))
                }));
                let id = self.tui.show_overlay(
                    component_handle(list),
                    OverlayOptions {
                        row: Some(SizeValue::Cells(1)),
                        col: Some(SizeValue::Cells(1)),
                        width: Some(SizeValue::Cells(14)),
                        ..Default::default()
                    },
                )?;
                self.overlays.insert("list".into(), id);
            }
            "request" => self.tui.request_render(),
            "view" => self.tui.request_view_render(),
            "force" => self.tui.request_forced_render(),
            "flush" => {
                for i in 0..100 {
                    if !self.tui.flush_render_at(self.now)? {
                        break;
                    }
                    assert!(i < 99, "unsettled renderer");
                }
            }
            "resize" => {
                self.size.set((number(a), number(b)));
                self.tui.resize()?;
            }
            "input" => {
                self.now += Duration::from_millis(number(b) as u64);
                self.tui.handle_terminal_input_at(text(a), self.now)?;
            }
            "focus" => self
                .tui
                .set_focus(Some(erase_component(&self.components[text(a)]))),
            "wheel" => self.tui.set_wheel_scroll_lines(wheel(a)),
            "copy-on-select" => self.tui.set_copy_on_select(enabled(a)),
            "reset-selection" => self.tui.reset_text_selection(),
            "overlay" => {
                let component = self.make_component(text(a), b, enabled(c));
                let handle = self.tui.show_overlay(
                    component,
                    OverlayOptions {
                        row: Some(SizeValue::Cells(1)),
                        col: Some(SizeValue::Cells(1)),
                        width: Some(SizeValue::Cells(10)),
                        non_capturing: enabled(d),
                        ..Default::default()
                    },
                )?;
                self.overlays.insert(text(a).into(), handle);
            }
            "hide" => self.overlays[text(a)].hide(&mut self.tui)?,
            "hardware" => self.tui.set_show_hardware_cursor(enabled(a))?,
            "flash" => self.tui.flash_at(text(a), b.as_i64(), self.now),
            "advance" => {
                self.now += Duration::from_millis(number(a) as u64);
                self.tui.service_viewport_timeout(self.now);
            }
            "suspend-signal" => {
                let events = self.events.clone();
                self.tui.set_suspend_signal_handler(Some(Box::new(move || {
                    events.borrow_mut().push(json!(["suspend"]))
                })));
                self.tui.dispatch_suspend_signal();
                self.tui.set_suspend_signal_handler(None);
            }
            "inspect" => {
                let focused = self.tui.focused_component().and_then(|focused| {
                    self.components
                        .iter()
                        .find(|(_, component)| Rc::ptr_eq(focused, &erase_component(component)))
                        .map(|(name, _)| name)
                });
                self.events.borrow_mut().push(json!([
                    "inspect",
                    self.tui.viewport_top(),
                    self.tui.is_following_output(),
                    focused,
                    self.tui.has_active_selection(),
                    self.tui.alternate_full_redraw_count()
                ]));
            }
            other => panic!("unknown operation {other}"),
        }
        Ok(json!([self.writes.take(), self.events.take()]))
    }
}

#[test]
fn alternate_screen_replays_every_write() {
    let mut failures = Vec::new();
    let (mut cases, mut steps, mut writes) = (0, 0, 0);
    for row in include_str!("../cases/alternate.jsonl").lines() {
        cases += 1;
        let case: V = felan_json::parse(row).unwrap();
        let name = text(&case["name"]);
        let mut replay = Replay::new(&case["options"]);
        for (i, (op, expected)) in case["steps"]
            .as_array()
            .unwrap()
            .iter()
            .zip(case["expected"].as_array().unwrap())
            .enumerate()
        {
            steps += 1;
            writes += expected[0].as_array().unwrap().len();
            let actual = replay.step(op).unwrap();
            if actual != *expected {
                failures.push(format!(
                    "{name} step {} {}\n  expected {}\n  actual   {}",
                    i + 1,
                    felan_json::to_string(op),
                    felan_json::to_string(expected),
                    felan_json::to_string(&actual)
                ));
            }
        }
    }
    println!(
        "{cases} alternate cases, {steps} steps, {writes} writes, {} mismatches",
        failures.len()
    );
    assert!(failures.is_empty(), "{}\n", failures.join("\n"));
}

#[test]
fn wheel_acceleration_matches_original() {
    let mut count = 0;
    let mut cases = 0;
    for row in include_str!("../cases/wheel.jsonl").lines() {
        cases += 1;
        let case: V = felan_json::parse(row).unwrap();
        let mut wheel =
            WheelScrollAccelerator::new(wheel(&case["lines"]), enabled(&case["accelerate"]));
        for (step, expected) in case["steps"]
            .as_array()
            .unwrap()
            .iter()
            .zip(case["expected"].as_array().unwrap())
        {
            count += 1;
            assert_eq!(
                wheel.next(
                    step[0].as_i64().unwrap() as isize,
                    step[1].as_f64().unwrap()
                ),
                number(expected) as isize,
                "{} step {step}",
                case["name"]
            );
        }
    }
    println!("{cases} wheel cases, {count} matching steps");
}
