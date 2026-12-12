use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    io,
    rc::Rc,
};

use felan_tui_core::{
    Component, ComponentHandle, Focusable, Lines, MouseButton, MouseEvent, MouseEventType,
    MouseResponse, MouseResult, component_handle, erase_component, lines,
    terminal_colors::TerminalColorScheme, terminal_image::KittyImageMetadata,
};
use felan_tui_screen::{
    InputAction, KeyboardNegotiation, MainScreenState, OverlayAnchor, OverlayHandle, OverlayMargin,
    OverlayMouseHit, OverlayOptions, OverlayUnfocus, ProgramState, ProgramStatus,
    ProgramStatusKind, SizeValue, Terminal, Tui, TuiOptions, parse_keyboard_negotiation,
    program_resume::{
        ProgramResumeCommand, ProgramResumeSender, format_program_resume,
        format_program_resume_clear,
    },
    program_status::{format_program_status, is_program_status_reply},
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
    releases: bool,
    mouse: bool,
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
    fn render(&mut self, _width: usize) -> Lines {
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
    fn wants_key_release(&self) -> bool {
        self.releases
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
            event.height
        ]));
        Some(MouseResponse::Direct(MouseResult {
            capture: true,
            focus: true,
            ..Default::default()
        }))
    }
}

struct Replay {
    tui: Tui,
    size: Rc<Cell<(usize, usize)>>,
    writes: Rc<RefCell<Vec<String>>>,
    events: Events,
    components: BTreeMap<String, Rc<RefCell<FixtureComponent>>>,
    overlays: BTreeMap<String, OverlayHandle>,
    captured: Option<MainScreenState>,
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
fn offset(value: &V) -> isize {
    value.as_i64().unwrap_or_default() as isize
}
fn fixture_lines(value: &V) -> Lines {
    lines(value.as_array().unwrap().iter().map(text))
}

impl Replay {
    fn new(options: &V) -> Self {
        let size = Rc::new(Cell::new((
            options["columns"].as_u64().unwrap_or(16) as usize,
            options["rows"].as_u64().unwrap_or(6) as usize,
        )));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let events = Rc::new(RefCell::new(Vec::new()));
        let terminal = Fake {
            size: size.clone(),
            writes: writes.clone(),
            events: events.clone(),
        };
        let tui = Tui::new(
            terminal,
            TuiOptions {
                termux: enabled(&options["termux"]),
                images_supported: enabled(&options["images"]),
                show_hardware_cursor: enabled(&options["showHardware"]),
                ..Default::default()
            },
        );
        Self {
            tui,
            size,
            writes,
            events,
            components: BTreeMap::new(),
            overlays: BTreeMap::new(),
            captured: None,
        }
    }

    fn make_component(&mut self, id: &str, value: &V, releases: &V, mouse: &V) -> ComponentHandle {
        let component = component_handle(FixtureComponent {
            id: id.into(),
            lines: fixture_lines(value),
            focused: false,
            releases: enabled(releases),
            mouse: mouse.is_string(),
            events: self.events.clone(),
        });
        let result = erase_component(&component);
        self.components.insert(id.into(), component);
        result
    }

    fn name(&self, handle: Option<&ComponentHandle>) -> Option<&str> {
        let handle = handle?;
        self.components
            .iter()
            .find(|(_, component)| Rc::ptr_eq(handle, &erase_component(component)))
            .map(|(name, _)| name.as_str())
    }

    fn step(&mut self, step: &V) -> io::Result<V> {
        let arg = |i| step.get(i).unwrap_or(&V::Null);
        match text(arg(0_usize)) {
            "start" => self.tui.start()?,
            "stop" => self.tui.stop(enabled(arg(1)))?,
            "capture" => {
                let state = self.tui.main_screen().capture_render_state();
                let rows: Vec<_> = state.previous_lines.iter().map(AsRef::as_ref).collect();
                self.events.borrow_mut().push(json!(["capture", rows]));
                self.captured = Some(state);
            }
            "restore" => self
                .tui
                .main_screen_mut()
                .restore_render_state(self.captured.clone().unwrap()),
            "registerImage" => {
                let rows = number(arg(2));
                self.tui
                    .terminal_images()
                    .borrow_mut()
                    .register_kitty_image_metadata(KittyImageMetadata {
                        image_id: number(arg(1)) as u32,
                        columns: 4,
                        rows,
                        width_px: 32,
                        height_px: 16 * rows as u32,
                    });
            }
            "add" => {
                let c = self.make_component(text(arg(1)), arg(2), arg(3), arg(4));
                self.tui.add_child(c);
            }
            "set" => self.components[text(arg(1))].borrow_mut().lines = fixture_lines(arg(2)),
            "remove" => self
                .tui
                .remove_child(&erase_component(&self.components[text(arg(1))])),
            "clear" => self.tui.clear(),
            "request" => self.tui.request_render(),
            "force" => self.tui.request_forced_render(),
            "now" => self.tui.render_now(enabled(arg(1)))?,
            "flush" => while self.tui.flush_render()? {},
            "focus" => self.tui.set_focus(
                arg(1)
                    .as_str()
                    .map(|name| erase_component(&self.components[name])),
            ),
            "overlay" => {
                let name = text(arg(1));
                let c = self.make_component(name, arg(2), arg(4), arg(5));
                self.overlays
                    .insert(name.into(), self.tui.show_overlay(c, options(arg(3)))?);
            }
            "hide" => self.overlays[text(arg(1))].hide(&mut self.tui)?,
            "hideTop" => self.tui.hide_overlay()?,
            "hidden" => self.overlays[text(arg(1))].set_hidden(&mut self.tui, enabled(arg(2))),
            "bring" => self.overlays[text(arg(1))].focus(&mut self.tui),
            "unfocus" => {
                let opt = if step.as_array().unwrap().len() > 2 {
                    OverlayUnfocus::Target(
                        arg(2)
                            .as_str()
                            .map(|name| erase_component(&self.components[name])),
                    )
                } else {
                    OverlayUnfocus::Previous
                };
                self.overlays[text(arg(1))].unfocus(&mut self.tui, opt);
            }
            "resize" => {
                self.size.set((number(arg(1)), number(arg(2))));
                self.tui.resize()?;
            }
            "showHardware" => self.tui.set_show_hardware_cursor(enabled(arg(1)))?,
            "clearOnShrink" => self.tui.set_clear_on_shrink(enabled(arg(1))),
            "input" => self.tui.handle_terminal_input(text(arg(1))),
            "inspect" => {
                let h = arg(1).as_str().and_then(|name| self.overlays.get(name));
                let bounds = h
                    .and_then(|h| h.bounds(&self.tui))
                    .map(|b| [b.row, b.col, b.width, b.height]);
                self.events.borrow_mut().push(json!([
                    "inspect",
                    self.name(self.tui.focused_component()),
                    h.is_some_and(|h| h.is_focused(&self.tui)),
                    h.is_some_and(|h| h.is_hidden(&self.tui)),
                    self.tui.has_overlay(),
                    self.tui.main_screen().full_redraws(),
                    bounds
                ]));
            }
            "mouse" => {
                let kind = match text(arg(2)) {
                    "press" => MouseEventType::Press,
                    "release" => MouseEventType::Release,
                    "wheel" => MouseEventType::Wheel,

                    other => panic!("Unknown fixture mouse event {other}"),
                };
                let (x, y) = (offset(arg(3)), offset(arg(4)));
                let (width, height) = self.size.get();
                let event = MouseEvent {
                    kind,
                    button: MouseButton::Left,
                    x,
                    y,
                    screen_x: x,
                    screen_y: y,
                    width,
                    height,
                    shift: false,
                    alt: false,
                    ctrl: false,
                    wheel_delta: None,
                    click_count: None,
                };
                let (hit, dispatch) = if text(arg(1)) == "overlay" {
                    match self.tui.dispatch_mouse_to_overlay(event) {
                        OverlayMouseHit::Hit(dispatch) => (true, dispatch),
                        OverlayMouseHit::Miss => (false, None),
                    }
                } else {
                    (
                        true,
                        self.tui
                            .handle_mouse(event)
                            .and_then(|result| match result {
                                MouseResponse::Forwarded(dispatch) => Some(dispatch),
                                _ => None,
                            }),
                    )
                };
                self.events.borrow_mut().push(json!([
                    "dispatch",
                    hit,
                    self.name(dispatch.as_ref().map(|d| &d.target.component)),
                    self.name(dispatch.as_ref().and_then(|d| d.focus_target.as_ref()))
                ]));
            }
            "listeners" => {
                self.tui.add_input_listener(|data| match data {
                    "rewrite" => InputAction::Replace("changed".into()),
                    "skip" => InputAction::Consume,
                    _ => InputAction::Keep,
                });
                let events = self.events.clone();
                self.tui.on_terminal_color_scheme_change(move |scheme| {
                    events.borrow_mut().push(json!([
                        "scheme",
                        match scheme {
                            TerminalColorScheme::Dark => "dark",
                            TerminalColorScheme::Light => "light",
                        }
                    ]))
                });
                let events = self.events.clone();
                self.tui.set_debug_handler(Some(Box::new(move || {
                    events.borrow_mut().push(json!(["debug"]))
                })));
            }
            "notifyColors" => self
                .tui
                .set_terminal_color_scheme_notifications(enabled(arg(1)))?,
            op => panic!("Unknown case operation {op}"),
        }
        Ok(json!([self.writes.take(), self.events.take()]))
    }
}

fn options(v: &V) -> OverlayOptions {
    let size = |key| {
        v[key]
            .as_i64()
            .map(|n| SizeValue::Cells(n as isize))
            .or_else(|| SizeValue::parse_percent(v[key].as_str()?))
    };
    let m = &v["margin"];
    let margin_side = |key| m[key].as_u64().unwrap_or_default() as usize;
    let margin = m.as_u64().map_or_else(
        || OverlayMargin {
            top: margin_side("top"),
            right: margin_side("right"),
            bottom: margin_side("bottom"),
            left: margin_side("left"),
        },
        |n| OverlayMargin::all(n as usize),
    );
    use OverlayAnchor::*;
    OverlayOptions {
        width: size("width"),
        min_width: v["minWidth"].as_u64().map(|n| n as usize),
        max_height: size("maxHeight"),
        anchor: match v["anchor"].as_str().unwrap_or("center") {
            "top-left" => TopLeft,
            "top-center" => TopCenter,
            "top-right" => TopRight,
            "left-center" => LeftCenter,
            "center" => Center,
            "right-center" => RightCenter,
            "bottom-left" => BottomLeft,
            "bottom-center" => BottomCenter,
            "bottom-right" => BottomRight,
            name => panic!("Unknown overlay anchor {name}"),
        },
        offset_x: offset(&v["offsetX"]),
        offset_y: offset(&v["offsetY"]),
        row: size("row"),
        col: size("col"),
        margin,
        visible: v["visibleAt"].as_u64().map(|min| {
            Rc::new(move |width: usize, _| width >= min as usize)
                as Rc<dyn Fn(usize, usize) -> bool>
        }),
        non_capturing: enabled(&v["nonCapturing"]),
    }
}

#[test]
fn recorded_screen_writes_and_events() {
    let mut differences = Vec::new();
    let (mut cases, mut matching_cases, mut steps, mut writes) = (0, 0, 0, 0);
    for row in include_str!("../cases/screen.jsonl").lines() {
        let case = felan_json::parse(row).unwrap();
        let name = text(&case["name"]);
        cases += 1;
        let mut replay = Replay::new(&case["options"]);
        let ops = case["steps"].as_array().unwrap();
        let expected = case["expected"].as_array().unwrap();
        assert_eq!(ops.len(), expected.len());
        let start = differences.len();
        for (index, (step, want)) in ops.iter().zip(expected).enumerate() {
            steps += 1;
            writes += want[0].as_array().unwrap().len();
            let actual = replay
                .step(step)
                .unwrap_or_else(|err| panic!("{name} step {}: {err}", index + 1));
            let expected = felan_json::to_string(want);
            let actual = felan_json::to_string(&actual);
            if expected != actual {
                differences.push(format!(
                    "{name} step {} {}\n  expected {expected}\n  actual   {actual}",
                    index + 1,
                    felan_json::to_string(step)
                ));
            }
        }
        matching_cases += usize::from(differences.len() == start);
    }
    println!(
        "{matching_cases}/{cases} screen cases match across {steps} steps and {writes} recorded writes"
    );
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn recorded_terminal_protocol_values() {
    let sender = ProgramResumeSender {
        pid: 1234,
        time: 1730000000,
        token: "fixture-only",
    };
    let mut count = 0;
    for row in include_str!("../cases/protocol.jsonl").lines() {
        count += 1;
        let row = felan_json::parse(row).unwrap();
        let input = &row[1];
        let result = match text(&row[0]) {
            "status" => {
                let state = match text(&input["state"]) {
                    "blocked" => ProgramState::Blocked,
                    "working" => ProgramState::Working,
                    "done" => ProgramState::Done,
                    "clear" => ProgramState::Clear,
                    s => panic!("Unknown state {s}"),
                };
                let kind = input["kind"].as_str().map(|kind| match kind {
                    "permission" => ProgramStatusKind::Permission,
                    "auth" => ProgramStatusKind::Auth,
                    value => panic!("Unknown status kind {value}"),
                });
                json!(format_program_status(&ProgramStatus {
                    state,
                    kind,
                    app: input["app"].as_str().map(str::to_owned),
                    message: input["message"].as_str().map(str::to_owned)
                }))
            }
            "reply" => json!(is_program_status_reply(text(input))),
            "resume" => {
                let argv: Vec<_> = input["argv"].as_array().unwrap().iter().map(text).collect();
                json!(format_program_resume(
                    &ProgramResumeCommand {
                        argv: &argv,
                        cwd: input["cwd"].as_str()
                    },
                    &sender
                ))
            }
            "resumeClear" => json!(format_program_resume_clear(&sender)),
            "keyboard" => match parse_keyboard_negotiation(text(input)) {
                Some(KeyboardNegotiation::KittyFlags { nonzero }) => json!(nonzero),
                Some(KeyboardNegotiation::DeviceAttributes) => json!("device-attributes"),
                None => V::Null,
            },
            operation => panic!("Unknown protocol case {operation}"),
        };
        assert_eq!(result, row[2], "terminal protocol case {count}");
    }
    println!("{count}/{count} terminal protocol cases match");
}
