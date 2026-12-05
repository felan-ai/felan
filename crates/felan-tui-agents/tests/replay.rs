use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io,
    rc::Rc,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use felan_protocol::Execution;
use felan_tui_agents::{
    AgentControl, AgentNavigator, AgentNavigatorOptions, AgentRailEditor, AgentRailEditorOptions,
    NavigatorEvent, navigator_overlay_options,
};
use felan_tui_core::{
    Component, Lines, colors::TerminalColorMode, component_handle, erase_component,
    terminal_image::TerminalCapabilities, utils::strip_terminal_sequences,
};
use felan_tui_editor::{Editor, EditorComponent, EditorOptions, EditorTheme};
use felan_tui_input::{
    KeybindingDefinition, KeybindingValue, KeybindingsManager, SharedKeybindings, TUI_KEYBINDINGS,
    set_keybindings,
};
use felan_tui_screen::{
    AltScreenOptions, OverlayHandle, Terminal, Tui, TuiOptions, WheelScrollLines,
};
use felan_tui_view::{
    renderers::tools::terminal_tool_presentation,
    subagents::{
        transcript_components::{ThemeSource, TranscriptStyle},
        types::{AgentViewTranscript, MermaidMode},
    },
    theme::{
        ThemeColor, ThemeOptions, bundled_client_themes, client_markdown_theme,
        client_select_list_theme,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Script {
    name: String,
    epoch: i64,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    in_editor: bool,
    initial: Option<String>,
    records: Vec<Rc<Execution>>,
    steps: Vec<Vec<Value>>,
    strings: Vec<String>,
    runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Run {
    theme: String,
    width: usize,
    frames: Vec<Frame>,
    result: Value,
}

#[derive(Deserialize)]
struct Frame {
    lines: Vec<usize>,
    rail: Vec<usize>,
    writes: Vec<usize>,
}

struct FakeTerminal {
    dimensions: Rc<Cell<(usize, usize)>>,
    writes: Rc<RefCell<Vec<String>>>,
}

impl Terminal for FakeTerminal {
    fn start(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn stop(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn write(&mut self, data: &str) -> io::Result<()> {
        self.writes.borrow_mut().push(data.to_owned());
        Ok(())
    }
    fn columns(&self) -> usize {
        self.dimensions.get().0
    }
    fn rows(&self) -> usize {
        self.dimensions.get().1
    }
}

struct ExternalRail(Rc<RefCell<AgentRailEditor>>);
impl Component for ExternalRail {
    fn render(&mut self, width: usize) -> Lines {
        self.0.borrow_mut().render_rail(width)
    }
}

fn keybindings() -> SharedKeybindings {
    let mut keys = TUI_KEYBINDINGS.clone();
    for (name, key) in [
        ("app.interrupt", "escape"),
        ("app.exit", "ctrl+d"),
        ("app.tools.expand", "ctrl+o"),
        ("app.thinking.toggle", "ctrl+t"),
    ] {
        keys.insert(
            name.into(),
            KeybindingDefinition {
                default_keys: KeybindingValue::One(key.into()),
                description: None,
            },
        );
    }
    Arc::new(RwLock::new(KeybindingsManager::new(
        keys,
        Default::default(),
    )))
}

#[derive(Default)]
struct Outcome {
    logical: Vec<Difference>,
    terminal: Vec<Difference>,
    result: Option<String>,
}

struct Difference {
    step: usize,
    detail: String,
    inside_transcript: bool,
}

type ProjectedStatus = (Option<Rc<AgentViewTranscript>>, Option<String>);

struct Replay<'a> {
    script: &'a Script,
    run: &'a Run,
    tui: Tui,
    navigator: Option<Rc<RefCell<AgentNavigator>>>,
    rail: Option<Rc<RefCell<AgentRailEditor>>>,
    overlay: Option<OverlayHandle>,
    dimensions: Rc<Cell<(usize, usize)>>,
    now: Rc<Cell<i64>>,
    instant: Instant,
    writes: Rc<RefCell<Vec<String>>>,
    events: Rc<RefCell<Vec<Value>>>,
    pending: Rc<Cell<Option<u64>>>,
    closed: Rc<Cell<bool>>,
    projections: HashMap<String, ProjectedStatus>,
}

impl<'a> Replay<'a> {
    fn new(script: &'a Script, run: &'a Run) -> Self {
        let dimensions = Rc::new(Cell::new((run.width, 16)));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let terminal = FakeTerminal {
            dimensions: dimensions.clone(),
            writes: writes.clone(),
        };
        let mut tui = Tui::new_alternate(
            terminal,
            TuiOptions::default(),
            AltScreenOptions {
                wheel_scroll_lines: WheelScrollLines::Fixed(1.0),
                accelerate_wheel: Some(false),
                button_motion_only: Some(false),
                capabilities: Some(TerminalCapabilities::default()),
                ..Default::default()
            },
        );
        let theme = bundled_client_themes(ThemeOptions {
            mode: TerminalColorMode::Ansi256,
            attributes: true,
        })
        .unwrap()
        .remove(&run.theme)
        .unwrap();
        let theme: ThemeSource = Rc::new(move || theme.clone());
        let keys = keybindings();
        set_keybindings(keys.clone());
        let now = Rc::new(Cell::new(script.epoch));
        let clock = {
            let now = now.clone();
            Rc::new(move || now.get())
        };
        let events: Rc<RefCell<Vec<Value>>> = Rc::default();
        let pending: Rc<Cell<Option<u64>>> = Rc::default();
        let closed: Rc<Cell<bool>> = Rc::default();
        let mut navigator = None;
        let mut overlay = None;
        let mut rail = None;
        tui.start().unwrap();
        if script.kind == "rail" {
            let border = theme.clone();
            let editor = Editor::new(
                tui.host(),
                EditorTheme {
                    border_color: Rc::new(move |text| border().fg(ThemeColor::Border, text)),
                    select_list: client_select_list_theme({
                        let theme = theme.clone();
                        move || theme()
                    }),
                },
                EditorOptions {
                    padding_x: 1,
                    ..Default::default()
                },
            );
            let log = events.clone();
            let open_agent = Rc::new(move |id: &str| log.borrow_mut().push(json!(["open", id])));
            let component = component_handle(AgentRailEditor::new(
                editor,
                AgentRailEditorOptions {
                    host: tui.host(),
                    clock,
                    theme,
                    keybindings: keys,
                    open_agent,
                    render_rail_in_editor: script.in_editor,
                },
            ));
            component.borrow_mut().set_records(&script.records);
            tui.add_child(erase_component(&component));
            if !script.in_editor {
                tui.add_child(component_handle(ExternalRail(component.clone())));
            }
            tui.set_focus(Some(erase_component(&component)));
            rail = Some(component);
        } else {
            let style = TranscriptStyle {
                theme: theme.clone(),
                markdown: Rc::new(client_markdown_theme(move || theme())),
                padding: 1,
                mermaid: MermaidMode::Off,
                transform_mermaid: None,
            };
            let on_event = {
                let (events, pending, closed) = (events.clone(), pending.clone(), closed.clone());
                Rc::new(move |event| {
                    let value = match event {
                        NavigatorEvent::Select(id) => json!(["select", id]),
                        NavigatorEvent::Close => {
                            closed.set(true);
                            json!(["close"])
                        }
                        NavigatorEvent::Control {
                            token,
                            execution_id,
                            action,
                        } => {
                            assert!(pending.replace(Some(token)).is_none());
                            match action {
                                AgentControl::Steer { message } => {
                                    json!(["steer", execution_id, message])
                                }
                                AgentControl::Cancel { reason } => {
                                    json!(["cancel", execution_id, reason])
                                }
                            }
                        }
                    };
                    events.borrow_mut().push(value);
                })
            };
            let component = component_handle(AgentNavigator::new(
                AgentNavigatorOptions {
                    host: tui.host(),
                    clock,
                    style,
                    keybindings: keys,
                    darwin: false,
                    tool_presentation: Rc::new(terminal_tool_presentation),
                    setup_transcript: None,
                    on_event,
                },
                &script.records,
                script.initial.as_deref(),
            ));
            overlay = Some(
                tui.show_overlay(erase_component(&component), navigator_overlay_options())
                    .unwrap(),
            );
            navigator = Some(component);
        }
        Self {
            script,
            run,
            tui,
            navigator,
            rail,
            overlay,
            dimensions,
            now,
            instant: Instant::now(),
            writes,
            events,
            pending,
            closed,
            projections: HashMap::new(),
        }
    }

    fn advance(&mut self, millis: i64) {
        self.now.set(self.now.get() + millis);
        self.instant += Duration::from_millis(millis as u64);
    }

    fn step(&mut self, op: &[Value]) -> (Lines, Lines) {
        let a = op.get(1).unwrap_or(&Value::Null);
        let b = op.get(2).unwrap_or(&Value::Null);
        let c = op.get(3).unwrap_or(&Value::Null);
        match op[0].as_str().unwrap() {
            "draw" => (),
            "key" => {
                self.advance(1);
                self.tui
                    .handle_terminal_input_at(a.as_str().unwrap(), self.instant)
                    .unwrap();
            }
            "records" => {
                let records: Vec<Rc<Execution>> = serde_json::from_value(a.clone()).unwrap();
                self.projections
                    .retain(|id, _| records.iter().any(|row| row.id == *id));
                if let Some(view) = &self.navigator {
                    view.borrow_mut().set_records(&records);
                }
                if let Some(rail) = &self.rail {
                    rail.borrow_mut().set_records(&records);
                }
            }
            "activity" => self
                .navigator
                .as_ref()
                .unwrap()
                .borrow_mut()
                .set_activity(a.as_str().unwrap(), b.as_str().map(Rc::from)),
            "transcript" => {
                let key = a.as_str().unwrap().to_owned();
                self.projections.insert(
                    key,
                    (
                        serde_json::from_value(b.clone()).unwrap(),
                        c.as_str().map(str::to_owned),
                    ),
                );
            }
            "status" => self
                .navigator
                .as_ref()
                .unwrap()
                .borrow_mut()
                .set_status(a.as_str()),
            "reply" => self
                .navigator
                .as_ref()
                .unwrap()
                .borrow_mut()
                .complete_control(
                    self.pending.take().expect("pending control"),
                    a.as_str().map_or(Ok(()), Err),
                ),
            "size" => {
                self.dimensions.set((
                    a.as_u64().map_or(self.dimensions.get().0, |w| w as usize),
                    b.as_u64().unwrap() as usize,
                ));
                self.tui.resize().unwrap();
            }
            "time" => self.advance(a.as_i64().unwrap()),
            "text" => self
                .rail
                .as_ref()
                .unwrap()
                .borrow_mut()
                .editor_mut()
                .set_text(a.as_str().unwrap()),
            op => panic!("unknown step {op}"),
        }
        if self.closed.get()
            && let Some(view) = self.navigator.take()
        {
            self.overlay.take().unwrap().hide(&mut self.tui).unwrap();
            view.borrow_mut().dispose();
        }
        if let Some(view) = &self.navigator {
            let mut view = view.borrow_mut();
            if let Some(id) = view.selected_id().map(str::to_owned)
                && let Some((projection, status)) = self.projections.get(&id)
            {
                view.set_transcript(&id, projection.clone(), status.as_deref());
            }
        }
        self.tui.render_now(false).unwrap();
        let width = self.dimensions.get().0;
        if let Some(view) = &self.navigator {
            (view.borrow_mut().render(width), Rc::default())
        } else if let Some(view) = &self.rail {
            let mut view = view.borrow_mut();
            (view.render(width), view.render_rail(width))
        } else {
            (Rc::default(), Rc::default())
        }
    }

    fn run(mut self) -> Outcome {
        let mut outcome = Outcome::default();
        assert_eq!(self.script.steps.len(), self.run.frames.len());
        for (index, (step, frame)) in self.script.steps.iter().zip(&self.run.frames).enumerate() {
            let (lines, rail) = self.step(step);
            let writes = self.writes.take();
            for (kind, actual, expected) in [
                (
                    "lines",
                    lines.iter().map(Rc::as_ref).collect::<Vec<_>>(),
                    &frame.lines,
                ),
                (
                    "rail",
                    rail.iter().map(Rc::as_ref).collect::<Vec<_>>(),
                    &frame.rail,
                ),
                (
                    "writes",
                    writes.iter().map(String::as_str).collect::<Vec<_>>(),
                    &frame.writes,
                ),
            ] {
                let expected: Vec<_> = expected
                    .iter()
                    .map(|&index| self.script.strings[index].as_str())
                    .collect();
                if let Some(reason) = first_difference(&actual, &expected) {
                    let target = if kind == "writes" {
                        &mut outcome.terminal
                    } else {
                        &mut outcome.logical
                    };
                    target.push(Difference {
                        step: index,
                        detail: format!("step {index} {} {kind}: {reason}", step[0]),
                        inside_transcript: kind == "lines" && inside_transcript(&actual, &expected),
                    });
                }
            }
        }
        if let Some(view) = self.navigator.take() {
            view.borrow_mut().dispose();
        }
        self.tui.stop(true).unwrap();
        let result = felan_json::to_string(&json!(*self.events.borrow()));
        let expected = felan_json::to_string(&self.run.result);
        if result != expected {
            outcome.result = Some(format!("result:\n  actual {result}\nexpected {expected}"));
        }
        outcome
    }
}

fn first_difference(actual: &[&str], expected: &[&str]) -> Option<String> {
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        if actual != expected {
            return Some(format!(
                "row {index}\n  actual {actual:?}\nexpected {expected:?}"
            ));
        }
    }
    (actual.len() != expected.len()).then(|| {
        format!(
            "{} entries, expected {}. Actual tail: {:?}, expected tail: {:?}",
            actual.len(),
            expected.len(),
            actual.get(expected.len()..),
            expected.get(actual.len()..)
        )
    })
}

fn inside_transcript(actual: &[&str], expected: &[&str]) -> bool {
    let divider = expected.iter().position(|line| {
        let plain = strip_terminal_sequences(line);
        plain.starts_with("│─")
            && plain.ends_with('│')
            && plain.matches('─').count() + 2 == plain.chars().count()
    });
    divider.is_some_and(|divider| {
        actual.get(..2) == expected.get(..2) && actual.get(divider..) == expected.get(divider..)
    })
}

fn known_steps(case: &str) -> (&'static [usize], &'static [usize]) {
    match case {
        "scroll-and-follow-shared-timestamp" => (&[4, 5], &[4, 5]),
        "reference-k4/execution-cancel-tree" => (
            &[5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 19],
            &[5, 9, 13, 14, 15, 16, 17, 18, 19],
        ),
        _ => (&[], &[]),
    }
}

fn scripts() -> impl Iterator<Item = Script> {
    include_str!("../cases/navigator.jsonl")
        .lines()
        .map(|line| serde_json::from_value(felan_json::parse(line).unwrap()).unwrap())
}

#[test]
fn navigator_and_rail_replay() {
    let filter = std::env::var("FELAN_AGENTS_CASE").unwrap_or_default();
    let mut script_count = 0;
    let mut runs = 0;
    let mut steps = 0;
    let mut lines_match = 0;
    let mut writes_match = 0;
    let mut fully_match = 0;
    let mut failures = Vec::new();
    for script in scripts().filter(|script| script.name.starts_with(&filter)) {
        script_count += 1;
        let (documented_lines, documented_writes) = known_steps(&script.name);
        for run in &script.runs {
            runs += 1;
            steps += run.frames.len();
            let mismatches = Replay::new(&script, run).run();
            let line_steps: Vec<_> = mismatches
                .logical
                .iter()
                .map(|difference| difference.step)
                .collect();
            let write_steps: Vec<_> = mismatches
                .terminal
                .iter()
                .map(|difference| difference.step)
                .collect();
            lines_match += run.frames.len() - line_steps.len();
            writes_match += run.frames.len() - write_steps.len();
            fully_match += usize::from(
                line_steps.is_empty() && write_steps.is_empty() && mismatches.result.is_none(),
            );
            let name = format!("{}/{}@{}", script.name, run.theme, run.width);
            if line_steps != documented_lines || write_steps != documented_writes {
                failures.push(format!("{name} mismatched at steps {line_steps:?} for lines and {write_steps:?} for writes."));
                failures.extend(
                    mismatches
                        .logical
                        .iter()
                        .chain(&mismatches.terminal)
                        .take(4)
                        .map(|difference| difference.detail.clone()),
                );
            } else if let Some(difference) = mismatches
                .logical
                .iter()
                .find(|difference| !difference.inside_transcript)
            {
                failures.push(format!(
                    "{name} changed outside the transcript: {}",
                    difference.detail
                ));
            }
            if let Some(result) = mismatches.result {
                failures.push(format!("{name} {result}"));
            }
        }
        if !documented_lines.is_empty() {
            println!(
                "{} has recorded transcript differences at steps {documented_lines:?} and terminal byte differences at {documented_writes:?}.",
                script.name
            );
        }
    }
    println!(
        "{script_count} scripts, {runs} runs, {steps} steps. {fully_match} runs match exactly. {lines_match} steps match component lines and {writes_match} match terminal bytes."
    );
    assert!(script_count > 0);
    assert!(
        failures.is_empty(),
        "{}",
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn active_rail_reuses_unchanged_rows() {
    let script = scripts()
        .find(|script| script.name == "editor/separate")
        .unwrap();
    let replay = Replay::new(&script, &script.runs[1]);
    let mut rail = replay.rail.as_ref().unwrap().borrow_mut();
    let before = rail.render_rail(80);
    assert!(!before.is_empty());
    rail.set_records(&script.records);
    let unchanged = rail.render_rail(80);
    assert!(
        before
            .iter()
            .zip(&*unchanged)
            .all(|(a, b)| Rc::ptr_eq(a, b))
    );
    replay.now.set(script.epoch + 1000);
    let changed = rail.render_rail(80);
    assert!(before.iter().zip(&*changed).all(|(a, b)| !Rc::ptr_eq(a, b)));
    drop(rail);
    let mut tui = replay.tui;
    tui.stop(true).unwrap();
}

#[test]
fn repeated_and_unselected_projections_do_not_schedule_a_frame() {
    let script = scripts()
        .find(|script| script.name == "steer-and-live-deltas")
        .unwrap();
    let mut replay = Replay::new(&script, &script.runs[1]);
    for step in &script.steps[..4] {
        replay.step(step);
    }
    let mut navigator = replay.navigator.as_ref().unwrap().borrow_mut();
    let id = navigator.selected_id().unwrap().to_owned();
    let (projection, status) = &replay.projections[&id];
    assert!(projection.is_some());
    let before = navigator.render(80);
    navigator.set_transcript(&id, projection.clone(), status.as_deref());
    navigator.set_transcript("other", projection.clone(), Some("Unselected transcript"));
    assert!(!replay.tui.render_requested());
    assert_eq!(navigator.render(80), before);
    navigator.dispose();
    drop(navigator);
    replay.tui.stop(true).unwrap();
}
