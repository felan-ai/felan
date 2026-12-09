use std::{cell::RefCell, rc::Rc, sync::Arc};

use felan_ext_prompt_history::PromptHistoryItem;
use felan_ext_tasks::parse_task_state;
use felan_tui_core::{
    Component, Focusable, MouseButton, MouseEvent, MouseEventType, TuiHost,
    colors::TerminalColorMode,
    lines,
    terminal_image::{TerminalCapabilities, TerminalImagesHandle},
};
use felan_tui_input::get_keybindings;
use felan_tui_panels::{
    ActionSink,
    insights::{InsightsOutcome, InsightsPanel},
    plan_review::PlanReview,
    powerline::{Config, PowerlineFooter},
    processes::{Completion, ProcessesPanel},
    prompt_history::{PromptHistoryPicker, PromptOptions, SearchState, format_date_utc},
    savings::SavingsPanel,
    tasks::TasksPanel,
};
use felan_tui_view::{
    client::powerline_presenter::{PowerlineInputs, PowerlineSegment},
    theme::{Theme, ThemeOptions, bundled_client_themes},
};
use serde_json::{Value, json};

type Events = Rc<RefCell<Vec<Value>>>;

struct Host(usize);
impl TuiHost for Host {
    fn request_render(&self) {}
    fn terminal_rows(&self) -> usize {
        self.0
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn number(value: &Value) -> usize {
    value.as_u64().unwrap_or_default() as usize
}

fn choices(events: &Events) -> ActionSink {
    let events = events.clone();
    Rc::new(move |id, item| events.borrow_mut().push(json!([id, item])))
}

fn prime_navigation(panel: &mut impl Component, seed: &Value, width: usize) {
    panel.render(width);
    for key in array(&seed["keys"]) {
        panel.handle_input(text(key));
        panel.render(width);
    }
}

fn make_component(
    case: &Value,
    theme: Rc<Theme>,
    events: &Events,
) -> Result<Box<dyn Component>, String> {
    let panel = text(&case["panel"]);
    let input = &case["input"];
    let settings = &case["settings"];
    let overlay = settings["overlay"] == true;
    let seed = &settings["seedNavigation"];
    let width = number(&case["width"]);
    let host = Rc::new(Host(settings["rows"].as_u64().unwrap_or(18) as usize));
    let e = events.clone();
    Ok(match panel {
        "powerline" => {
            let config = Config::new(
                serde_json::from_value(input["display"].clone()).map_err(|e| e.to_string())?,
                &input["definitions"],
            )?;
            let data = PowerlineInputs {
                segments: array(&input["segments"])
                    .iter()
                    .map(|s| PowerlineSegment {
                        name: text(&s["name"]).into(),
                        color_key: text(&s["colorKey"]).into(),
                        values: s["values"].clone(),
                    })
                    .collect(),
                statuses: array(&input["statuses"])
                    .iter()
                    .map(|s| text(s).into())
                    .collect(),
            };
            let mut footer = PowerlineFooter::default();
            footer.update(
                1,
                &config,
                Some(&data),
                theme,
                input["now"].as_i64().unwrap_or_default(),
                lines(array(&input["extra"]).iter().map(text)),
            );
            Box::new(footer)
        }
        "tasks" => {
            let mut navigation = Default::default();
            if seed.is_object() {
                let mut previous = TasksPanel::from_element(
                    &seed["input"],
                    theme.clone(),
                    overlay,
                    Default::default(),
                    Rc::new(|_, _| {}),
                )?;
                prime_navigation(&mut previous, seed, width);
                navigation = previous.navigation();
            }
            Box::new(TasksPanel::from_element(
                input,
                theme,
                overlay,
                navigation,
                choices(events),
            )?)
        }
        "tasks-local" => {
            let mut panel = TasksPanel::local(
                theme,
                overlay,
                Default::default(),
                settings["requestDetails"] == true,
                choices(events),
            );
            panel.update_local(parse_task_state(input)?, true, String::new());
            Box::new(panel)
        }
        "process" => {
            let mut navigation = Default::default();
            if seed.is_object() {
                let mut previous = ProcessesPanel::from_element(
                    &seed["input"],
                    theme.clone(),
                    Default::default(),
                    Rc::new(|_, _| {}),
                )?;
                prime_navigation(&mut previous, seed, width);
                navigation = previous.navigation();
            }
            Box::new(ProcessesPanel::from_element(
                input,
                theme,
                navigation,
                choices(events),
            )?)
        }
        "process-local" => Box::new(ProcessesPanel::local(
            input,
            theme,
            Default::default(),
            1_774_008_000_000,
            Rc::new(move |v| e.borrow_mut().push(v)),
        )?),
        "completion" => Box::new(Completion::new(
            &input["details"],
            text(&input["fallback"]),
            settings["expanded"] == true,
            number(&settings["padding"]),
            theme,
        )),
        "plan" => {
            let mut panel = PlanReview::new(
                host,
                theme,
                get_keybindings(),
                text(input),
                Rc::new(move |r| e.borrow_mut().push(json!(r))),
                settings["max"].as_u64().map(|max| {
                    Rc::new(move |result: &felan_tui_panels::plan_review::PlanResult| {
                        (result.feedback.as_ref().map_or(0, String::len) as u64 > max).then(|| {
                            "This response is too large. Shorten the feedback and try again.".into()
                        })
                    }) as Rc<_>
                }),
            );
            panel.set_focused(true);
            Box::new(panel)
        }
        "prompt" | "prompt-local" => {
            let queue = Rc::new(RefCell::new(None));
            let requests = queue.clone();
            let local = panel == "prompt-local";
            let emit = events.clone();
            let options = PromptOptions {
                theme,
                overlay,
                navigation: Default::default(),
                date: Rc::new(format_date_utc),
                search: Rc::new(move |r| {
                    emit.borrow_mut()
                        .push(json!({"query":r.query,"scope":r.scope.as_str()}));
                    *requests.borrow_mut() = Some(r.generation);
                }),
            };
            if local {
                let mut panel = PromptHistoryPicker::local(
                    options,
                    Rc::new(move |r| e.borrow_mut().push(json!(r))),
                );
                panel.set_focused(true);
                let items = array(&input["items"])
                    .iter()
                    .map(|p| {
                        Arc::new(PromptHistoryItem {
                            id: text(&p["id"]).into(),
                            text: text(&p["text"]).into(),
                            cwd: text(&p["cwd"]).into(),
                            session_label: text(&p["sessionLabel"]).into(),
                            session_name: p["sessionName"].as_str().map(str::to_owned),
                            timestamp: p["timestamp"].as_i64().unwrap_or_default(),
                        })
                    })
                    .collect();
                let state = SearchState {
                    items,
                    loading: input["loading"] == true,
                    scanned: number(&input["scanned"]),
                    total: input["total"].as_u64().map(|n| n as usize),
                    complete: input["complete"] == true,
                };
                let mut runner = LocalPrompt {
                    panel,
                    state,
                    queue,
                };
                if settings["start"] == true {
                    runner.panel.start_search();
                    runner.refresh();
                }
                Box::new(runner)
            } else {
                Box::new(PromptHistoryPicker::from_element(
                    input,
                    options,
                    choices(events),
                    Rc::new(move || e.borrow_mut().push(json!("use"))),
                )?)
            }
        }
        "insights" => Box::new(InsightsPanel::new(
            input,
            Default::default(),
            theme,
            host,
            Rc::new(move |outcome| {
                e.borrow_mut().push(match outcome {
                    InsightsOutcome::Action(value) => value,
                    InsightsOutcome::Search => json!("search"),
                    InsightsOutcome::Dismiss => Value::Null,
                })
            }),
        )?),
        "savings" => {
            let mut state = None;
            if seed.is_object() {
                let mut previous = SavingsPanel::new(
                    &seed["input"],
                    None,
                    theme.clone(),
                    host.clone(),
                    Rc::new(|_| {}),
                )?;
                prime_navigation(&mut previous, seed, width);
                state = Some(previous.state().clone());
            }
            Box::new(SavingsPanel::new(
                input,
                state,
                theme,
                host,
                Rc::new(move |value| e.borrow_mut().push(json!(value))),
            )?)
        }
        _ => return Err(format!("Unknown panel {panel}")),
    })
}

struct LocalPrompt {
    panel: PromptHistoryPicker,
    state: SearchState,
    queue: Rc<RefCell<Option<u64>>>,
}
impl LocalPrompt {
    fn refresh(&mut self) {
        if let Some(rev) = self.queue.borrow_mut().take() {
            self.panel.update_search(rev, self.state.clone());
        }
    }
}
impl Component for LocalPrompt {
    fn render(&mut self, width: usize) -> felan_tui_core::Lines {
        self.panel.render(width)
    }
    fn handle_input(&mut self, data: &str) {
        self.panel.handle_input(data);
        self.refresh();
    }
}

fn check(case: &Value, theme: Rc<Theme>) -> Result<usize, String> {
    let events = Events::default();
    let mut component = make_component(case, theme, &events)?;
    let width = number(&case["width"]);
    let frames = array(&case["expected"]["frames"]);
    let keys = array(&case["keys"]);
    let pool = array(&case["expected"]["pool"]);
    assert_eq!(frames.len(), keys.len() + 1, "{}", case["name"]);
    for (index, frame) in frames.iter().enumerate() {
        if let Some(k) = index.checked_sub(1).and_then(|i| keys.get(i)) {
            if let Some(delta) = k.as_i64() {
                component.handle_mouse(MouseEvent {
                    kind: MouseEventType::Wheel,
                    button: MouseButton::None,
                    x: 0,
                    y: 0,
                    screen_x: 0,
                    screen_y: 0,
                    width,
                    height: 18,
                    shift: false,
                    alt: false,
                    ctrl: false,
                    wheel_delta: Some(delta as isize),
                    click_count: None,
                });
            } else {
                component.handle_input(text(k));
            }
        }
        let actual = component.render(width);
        let expected = array(frame);
        if actual.len() != expected.len() {
            return Err(format!(
                "frame {index}: {} lines != {} lines. First actual line: {:?}",
                actual.len(),
                expected.len(),
                actual.first()
            ));
        }
        for (row, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            let expected = text(&pool[number(expected)]);
            if actual.as_ref() != expected {
                return Err(format!(
                    "frame {index} row {row}\n  actual:   {actual:?}\n  expected: {expected:?}"
                ));
            }
        }
    }
    let actual = felan_json::to_string(&json!(*events.borrow()));
    let expected = felan_json::to_string(&case["expected"]["results"]);
    if actual != expected {
        return Err(format!("results {actual} != {expected}"));
    }
    Ok(frames.len())
}

fn replay(panel: &str) {
    let themes = bundled_client_themes(ThemeOptions {
        mode: TerminalColorMode::TrueColor,
        attributes: true,
    })
    .unwrap();
    let mut failures = Vec::new();
    let mut count = 0;
    let mut frames = 0;
    let recordings = include_str!("../cases/panels.jsonl")
        .lines()
        .chain(include_str!("navigation/frames.jsonl").lines());
    for row in recordings {
        let row: Value = felan_json::parse(row).unwrap();
        if row["panel"] != panel {
            continue;
        }
        let name = text(&row["name"]);
        count += 1;
        match check(&row, themes[text(&row["theme"])].clone()) {
            Ok(size) => frames += size,
            Err(problem) => failures.push(format!("{name}: {problem}")),
        }
    }
    assert!(count > 0);
    eprintln!(
        "{panel}: {}/{count} matching cases, {frames} frames",
        count - failures.len()
    );
    assert!(failures.is_empty(), "{}\n", failures.join("\n"));
}

#[test]
fn powerline() {
    replay("powerline");
}
#[test]
fn tasks() {
    replay("tasks");
}
#[test]
fn local_tasks() {
    replay("tasks-local");
}
#[test]
fn processes() {
    replay("process");
}
#[test]
fn local_processes() {
    replay("process-local");
}
#[test]
fn completion() {
    replay("completion");
}
#[test]
fn plan() {
    replay("plan");
}
#[test]
fn prompt() {
    replay("prompt");
}
#[test]
fn local_prompt() {
    replay("prompt-local");
}
#[test]
fn insights() {
    replay("insights");
}
#[test]
fn savings() {
    replay("savings");
}

#[test]
fn powerline_reuses_frame_until_width_or_revision_changes() {
    let theme = Rc::new(
        felan_tui_view::theme::default_client_theme(ThemeOptions {
            mode: TerminalColorMode::TrueColor,
            attributes: true,
        })
        .unwrap(),
    );
    let inputs = PowerlineInputs {
        segments: Vec::new(),
        statuses: vec!["test status".into()],
    };
    let mut footer = PowerlineFooter::default();
    let config = Config::default();
    footer.update(
        1,
        &config,
        Some(&inputs),
        theme.clone(),
        0,
        lines(std::iter::empty::<String>()),
    );
    let first = footer.render(40);
    assert!(Rc::ptr_eq(&first, &footer.render(40)));
    footer.update(
        1,
        &config,
        None,
        theme.clone(),
        0,
        lines(std::iter::empty::<String>()),
    );
    assert!(Rc::ptr_eq(&first, &footer.render(40)));
    let wider = footer.render(80);
    assert!(!Rc::ptr_eq(&first, &wider));
    footer.update(
        2,
        &config,
        None,
        theme,
        0,
        lines(std::iter::empty::<String>()),
    );
    assert!(!Rc::ptr_eq(&wider, &footer.render(80)));
}

#[test]
fn prompt_rejects_stale_search_updates() {
    let theme = Rc::new(
        felan_tui_view::theme::default_client_theme(ThemeOptions {
            mode: TerminalColorMode::TrueColor,
            attributes: true,
        })
        .unwrap(),
    );
    let requests = Rc::new(RefCell::new(Vec::new()));
    let log = requests.clone();
    let opts = PromptOptions {
        theme,
        overlay: false,
        navigation: Default::default(),
        date: Rc::new(format_date_utc),
        search: Rc::new(move |r| log.borrow_mut().push(r)),
    };
    let mut picker = PromptHistoryPicker::local(opts, Rc::new(|_| {}));
    picker.start_search();
    picker.handle_input("表");
    let requests = requests.borrow();
    assert_eq!(requests.len(), 2);
    assert!(!picker.update_search(requests[0].generation, SearchState::default()));
    assert!(picker.update_search(requests[1].generation, SearchState::default()));
    picker.dispose();
    assert!(!picker.update_search(requests[1].generation, SearchState::default()));
}

#[test]
fn plan_review_link_recording_matches() {
    let case = felan_json::parse(include_str!("../cases/hyperlinks.jsonl")).unwrap();
    let theme = bundled_client_themes(ThemeOptions {
        mode: TerminalColorMode::Ansi256,
        attributes: true,
    })
    .unwrap()
    .remove("felan-dark")
    .unwrap();
    let images = TerminalImagesHandle::default();
    let mut panel = PlanReview::new(
        Rc::new(Host(number(&case["rows"]))),
        theme,
        get_keybindings(),
        text(&case["markdown"]),
        Rc::new(|_| {}),
        None,
    )
    .with_terminal_images(images.clone());
    panel.set_focused(true);
    let mut frames = 0;
    for (index, step) in array(&case["steps"]).iter().enumerate() {
        if index != 0 {
            images.borrow_mut().set_capabilities(TerminalCapabilities {
                hyperlinks: step["hyperlinks"] == true,
                ..Default::default()
            });
        }
        let actual = panel.render(number(&case["width"]));
        let expected = array(&step["frame"]);
        assert_eq!(
            actual.len(),
            expected.len(),
            "{} step {index}",
            case["name"]
        );
        for (row, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert_eq!(
                actual.as_ref(),
                text(expected),
                "{} step {index} row {row}",
                case["name"]
            );
        }
        frames += 1;
    }
    assert_eq!(frames, 3);
    eprintln!("1 plan review link case matched in {frames} frames.");
}
