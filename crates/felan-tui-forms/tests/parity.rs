use std::{
    future::Future,
    io,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

use felan_client::{
    Result,
    ui::{Choice, GenericUiDriver},
};
use felan_tui_core::{
    Component, MouseButton, MouseEvent, MouseEventType, colors::TerminalColorMode,
    terminal_image::TerminalCapabilities,
};
use felan_tui_forms::*;
use felan_tui_input::{
    KeybindingDefinition, KeybindingValue, KeybindingsManager, SharedKeybindings, get_keybindings,
};
use felan_tui_screen::{OverlayAnchor, OverlayMargin, SizeValue, Terminal, Tui};
use felan_tui_view::{
    renderers::tools::terminal_tool_presentation,
    subagents::{
        agent_transcript::AgentTranscript, transcript_components::TranscriptStyle,
        types::MermaidMode,
    },
    theme::{Theme, ThemeOptions, bundled_client_themes, client_markdown_theme},
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}
fn array(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}
fn usize(value: &Value) -> usize {
    value.as_u64().unwrap() as usize
}
fn theme(name: &str, mode: TerminalColorMode) -> Rc<Theme> {
    bundled_client_themes(ThemeOptions {
        mode,
        attributes: true,
    })
    .unwrap()
    .remove(name)
    .unwrap()
}

fn compare(actual: impl Serialize, expected: &Value) -> std::result::Result<(), String> {
    let actual = serde_json::to_value(actual).unwrap();
    if felan_json::to_string(&actual) == felan_json::to_string(expected) {
        return Ok(());
    }
    if let (Some(a), Some(b)) = (actual.as_array(), expected.as_array()) {
        if a.len() != b.len() {
            return Err(format!("{} rows instead of {}", a.len(), b.len()));
        }
        if let Some((i, (a, b))) = a.iter().zip(b).enumerate().find(|(_, (a, b))| a != b) {
            return Err(format!(
                "row {}\n  actual   {}\n  expected {}",
                i + 1,
                felan_json::to_string(a),
                felan_json::to_string(b)
            ));
        }
    }
    Err(format!(
        "actual {}\nexpected {}",
        felan_json::to_string(&actual),
        felan_json::to_string(expected)
    ))
}

struct FakeTerminal {
    cols: usize,
    rows: usize,
}
impl Terminal for FakeTerminal {
    fn start(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn stop(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn write(&mut self, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn columns(&self) -> usize {
        self.cols
    }
    fn rows(&self) -> usize {
        self.rows
    }
}

struct RecordingHost {
    spec: Value,
    alternate: bool,
    call: AtomicUsize,
    errors: Mutex<Vec<String>>,
    notices: Mutex<Vec<Value>>,
    mounts: AtomicUsize,
}

impl RecordingHost {
    fn new(spec: Value, alternate: bool) -> Self {
        Self {
            spec,
            alternate,
            call: AtomicUsize::new(0),
            errors: Mutex::default(),
            notices: Mutex::default(),
            mounts: AtomicUsize::new(0),
        }
    }

    fn check(&self, description: impl AsRef<str>, actual: impl Serialize, expected: &Value) {
        if let Err(diff) = compare(actual, expected) {
            self.errors
                .lock()
                .unwrap()
                .push(format!("{}: {diff}", description.as_ref()));
        }
    }

    fn call(&self, actual: Value) -> Option<String> {
        let i = self.call.fetch_add(1, Ordering::Relaxed);
        let mut expected = self.spec["calls"][i].clone();
        let result = expected
            .as_object_mut()
            .and_then(|call| call.shift_remove("result"));
        self.check(format!("host call {}", i + 1), actual, &expected);
        result.and_then(|v| v.as_str().map(str::to_owned))
    }

    async fn dispatch(
        &self,
        dialog: CustomDialog,
        signal: &CancellationToken,
    ) -> Result<Option<CustomAnswer>> {
        let width = usize(&self.spec["width"]);
        let rows = usize(&self.spec["height"]);
        let terminal = FakeTerminal {
            cols: width + 2,
            rows,
        };
        let mut tui = if self.alternate {
            Tui::new_alternate(terminal, Default::default(), Default::default())
        } else {
            Tui::new(terminal, Default::default())
        };
        let images = tui.terminal_images();
        let env = FormEnvironment {
            tui: tui.host(),
            theme: theme(text(&self.spec["theme"]), TerminalColorMode::Ansi256),
            keys: get_keybindings(),
            version: text(&self.spec["version"]).into(),
            terminal_images: images.clone(),
        };
        let MountedDialog {
            component,
            overlay,
            mut toggle,
            result,
        } = dialog.mount(env)?;
        self.check("overlay", overlay.as_ref().map(|options| {
            assert_eq!(options.anchor, OverlayAnchor::Center);
            assert_eq!(options.width, Some(SizeValue::Percent(92.0)));
            assert_eq!(options.max_height, Some(SizeValue::Percent(85.0)));
            assert_eq!(options.margin, OverlayMargin::all(1));
            json!({"anchor":"center", "width":"92%", "minWidth":options.min_width, "maxHeight":"85%", "margin":1})
        }), &self.spec["overlay"]);
        let overlay = if let Some(options) = overlay {
            Some(tui.show_overlay(component.clone(), options).unwrap())
        } else {
            tui.add_child(component.clone());
            tui.set_focus(Some(component.clone()));
            None
        };
        let pending = result.wait(signal);
        tokio::pin!(pending);
        let mut answer = None;
        let script = std::iter::once(None).chain(array(&self.spec["script"]).iter().map(Some));
        for (i, key) in script.enumerate() {
            if answer.is_none() {
                match key {
                    None => (),
                    Some(key) if key == "timeout" => {
                        let duration = Duration::from_millis(
                            self.spec["request"]["timeout"].as_u64().unwrap(),
                        );
                        tokio::time::advance(duration).await;
                        answer = Some((&mut pending).await);
                    }
                    Some(key) if key == "abort" => signal.cancel(),
                    Some(key) if let Some(hyperlinks) = key["hyperlinks"].as_bool() => {
                        images.borrow_mut().set_capabilities(TerminalCapabilities {
                            hyperlinks,
                            ..Default::default()
                        });
                    }
                    Some(key) if key.is_object() => {
                        let position = array(&key["click"]);
                        let (x, y) = (
                            position[0].as_i64().unwrap() as isize,
                            position[1].as_i64().unwrap() as isize,
                        );
                        let mut component = component.borrow_mut();
                        let height = component.render(width).len();
                        assert!(
                            component
                                .handle_mouse(MouseEvent {
                                    kind: MouseEventType::Click,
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
                                    click_count: Some(1)
                                })
                                .is_some()
                        );
                    }
                    Some(key) => {
                        let key = text(key);
                        let change =
                            toggle
                                .as_mut()
                                .zip(overlay.as_ref())
                                .and_then(|(toggle, handle)| {
                                    toggle
                                        .input(key, handle.is_hidden(&tui))
                                        .map(|change| (handle, change))
                                });
                        if let Some((handle, change)) = change {
                            handle.set_hidden(&mut tui, change.hidden);
                            if let Some(notice) = change.notice {
                                self.notify(&notice, NoticeLevel::Info);
                            }
                        } else {
                            tui.handle_terminal_input(key);
                        }
                    }
                }
                if answer.is_none()
                    && let Poll::Ready(value) = pending
                        .as_mut()
                        .poll(&mut Context::from_waker(Waker::noop()))
                {
                    answer = Some(value);
                }
            }
            let snapshot = if answer.is_some() {
                Value::Null
            } else if overlay
                .as_ref()
                .is_some_and(|handle| handle.is_hidden(&tui))
            {
                json!([])
            } else {
                json!(&*component.borrow_mut().render(width))
            };
            self.check(
                format!("step {i} {key:?}"),
                snapshot,
                &self.spec["renders"][i],
            );
        }
        if let Some(handle) = overlay {
            handle.hide(&mut tui).unwrap();
        }
        if let Some(answer) = answer {
            Ok(answer)
        } else {
            panic!("{} did not finish", self.spec["name"])
        }
    }
}

impl FormHost for RecordingHost {
    async fn custom(
        &self,
        dialog: CustomDialog,
        signal: &CancellationToken,
    ) -> Result<Option<CustomAnswer>> {
        if self.spec["customUnavailable"] == true {
            return Ok(None);
        }
        self.mounts.fetch_add(1, Ordering::Relaxed);
        std::thread::scope(|scope| {
            scope
                .spawn(move || {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .start_paused(true)
                        .build()
                        .unwrap()
                        .block_on(self.dispatch(dialog, signal))
                })
                .join()
                .unwrap()
        })
    }
    async fn select(
        &self,
        title: &str,
        labels: &[String],
        _: DialogOptions<'_>,
        _: &CancellationToken,
    ) -> Result<Option<String>> {
        Ok(self.call(json!({"kind":"select","title":title,"labels":labels})))
    }
    async fn input(
        &self,
        title: &str,
        options: DialogOptions<'_>,
        _: &CancellationToken,
    ) -> Result<Option<String>> {
        let mut call = json!({"kind":"input","title":title});
        if let Some(value) = options.placeholder {
            call["placeholder"] = json!(value);
        }
        if let Some(value) = options.initial_value {
            call["initialValue"] = json!(value);
        }
        Ok(self.call(call))
    }
    async fn editor(
        &self,
        title: &str,
        initial: &str,
        _: &CancellationToken,
    ) -> Result<Option<String>> {
        Ok(self.call(json!({"kind":"editor","title":title,"initialValue":initial})))
    }
    fn notify(&self, message: &str, level: NoticeLevel) {
        self.notices.lock().unwrap().push(json!({"message":message,"level": match level { NoticeLevel::Info => "info", NoticeLevel::Warning => "warning" }}));
    }
}

fn config(value: &Value) -> AskUserConfig {
    if value.is_null() {
        AskUserConfig::default()
    } else {
        serde_json::from_value(value.clone()).unwrap()
    }
}

async fn run(host: &RecordingHost) -> Vec<String> {
    let spec = &host.spec;
    let signal = CancellationToken::new();
    let progress = Arc::new(Mutex::new(Vec::new()));
    let output = progress.clone();
    let callback: ProgressCallback =
        Arc::new(move |answers| output.lock().unwrap().push(json!(answers)));
    let driver = create_generic_tui_driver(host);
    let actual = match text(&spec["kind"]) {
        "ask" => {
            let mut request = spec["request"].clone();
            let questions = serde_json::from_value(request["questions"].take()).unwrap();
            let mut hints = request.as_object().unwrap().clone();
            hints.shift_remove("questions");
            create_tui_ask_user_presenter(config(&spec["config"]))
                .present(
                    AskUserRequest { questions, hints },
                    host,
                    &signal,
                    Some(callback),
                )
                .await
                .map(|outcome| json!(outcome))
        }
        "form" => present_ask_user_form(
            &spec["form"],
            host,
            &signal,
            config(&spec["config"]),
            Some(callback),
        )
        .await
        .map(|value| json!(value)),
        "display" => driver
            .display(text(&spec["message"]), &signal)
            .await
            .map(|()| Value::Null),
        "choose" | "decide" => {
            let choices = array(&spec["choices"])
                .iter()
                .map(|choice| Choice {
                    id: text(&choice["id"]).into(),
                    label: text(&choice["label"]).into(),
                })
                .collect::<Vec<_>>();
            let message = text(&spec["message"]);
            let selected = if spec["kind"] == "decide" {
                driver
                    .decide(text(&spec["title"]), message, &choices, &signal)
                    .unwrap()
                    .await
            } else {
                driver.choose(message, &choices, &signal).await
            };
            selected.map(|value| json!(value))
        }
        "fields" => driver
            .fields(text(&spec["message"]), &spec["input"], &signal)
            .await
            .map(|value| json!(value)),
        kind => panic!("unrecognized case {kind}"),
    };
    let actual = match actual {
        Ok(value) => json!({"value":value}),
        Err(error) => json!({"error":error.message}),
    };
    host.check("result", actual, &spec["result"]);
    host.check("progress", &*progress.lock().unwrap(), &spec["progress"]);
    host.check("notices", &*host.notices.lock().unwrap(), &spec["notices"]);
    assert_eq!(
        host.mounts.load(Ordering::Relaxed),
        usize::from(!spec["renders"][0].is_null()),
        "{} mounts",
        spec["name"]
    );
    assert_eq!(
        host.call.load(Ordering::Relaxed),
        array(&spec["calls"]).len(),
        "{} calls",
        spec["name"]
    );
    std::mem::take(&mut *host.errors.lock().unwrap())
}

#[tokio::test]
async fn forms_match_original() {
    let mut failures = Vec::new();
    let mut matching = 0;
    let mut cases = 0;
    let mut checkpoints = 0;
    let mut dialog_calls = 0;
    for line in include_str!("../cases/forms.jsonl")
        .lines()
        .chain(include_str!("../cases/hyperlinks.jsonl").lines())
        .chain(include_str!("../cases/decisions.jsonl").lines())
    {
        let spec = felan_json::parse(line).unwrap();
        let name = text(&spec["name"]).to_owned();
        if std::env::var("FELAN_FORMS_CASE").is_ok_and(|prefix| !name.starts_with(&prefix)) {
            continue;
        }
        let host = RecordingHost::new(spec, false);
        let errors = run(&host).await;
        cases += 1;
        dialog_calls += array(&host.spec["calls"]).len();
        if !host.spec["renders"][0].is_null() {
            checkpoints += array(&host.spec["renders"]).len();
        }
        if errors.is_empty() {
            matching += 1;
        } else {
            failures.push(format!(
                "{name}: {} differences\n{}",
                errors.len(),
                errors
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
    }
    eprintln!(
        "{matching}/{cases} scripts matched. Compared {checkpoints} custom render checkpoints and {dialog_calls} dialog calls."
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[tokio::test]
async fn generic_reader_pages_on_the_alternate_screen() {
    let spec = include_str!("../cases/forms.jsonl")
        .lines()
        .map(|line| felan_json::parse(line).unwrap())
        .find(|spec| spec["name"] == "generic-display-scroll")
        .unwrap();
    let errors = run(&RecordingHost::new(spec, true)).await;
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn preferences_and_layout_match_original() {
    let fixture = felan_json::parse(include_str!("../cases/layout.json")).unwrap();
    for row in array(&fixture["preferences"]) {
        let input = |key| row.get(key).map(Value::as_str);
        let expected = match input("expected") {
            None => ShortcutOverride::Inherit,
            Some(None) => ShortcutOverride::Disabled,
            Some(Some(value)) => ShortcutOverride::Key(value.into()),
        };
        assert_eq!(
            normalize_ask_user_shortcut(input("value")),
            expected,
            "{}",
            row["value"]
        );
    }
    for row in array(&fixture["layouts"]) {
        let p = &row["params"];
        let options: Vec<felan_ext_ask_user::AskUserOption> =
            serde_json::from_value(p["options"].clone()).unwrap();
        let actual = render_single_select_rows(SingleSelectRows {
            options: &options,
            width: usize(&p["width"]),
            selected_index: usize(&p["selectedIndex"]),
            max_rows: p.get("maxRows").map(usize),
            allow_freeform: p["allowFreeform"] == true,
            allow_comment: p["allowComment"] == true,
            comment_enabled: p["commentEnabled"] == true,
            hide_descriptions: p["hideDescriptions"] == true,
        });
        compare(
            actual
                .into_iter()
                .map(|row| json!({"line":row.line,"selected":row.selected}))
                .collect::<Vec<_>>(),
            &row["expected"],
        )
        .unwrap();
    }
    eprintln!(
        "{} shortcuts and {} layouts matched.",
        array(&fixture["preferences"]).len(),
        array(&fixture["layouts"]).len()
    );
}

fn transcript_keys() -> SharedKeybindings {
    let raw =
        felan_json::parse(include_str!("../../felan-tui-view/cases/keybindings.json")).unwrap();
    let definitions = raw
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, values)| {
            (
                key.clone(),
                KeybindingDefinition {
                    default_keys: KeybindingValue::Many(
                        array(values).iter().map(|v| text(v).into()).collect(),
                    ),
                    description: None,
                },
            )
        })
        .collect();
    Arc::new(std::sync::RwLock::new(KeybindingsManager::new(
        definitions,
        Default::default(),
    )))
}

#[test]
fn ask_user_transcript_matches_original() {
    let row = include_str!("../../felan-tui-view/cases/transcript.jsonl")
        .lines()
        .find(|row| {
            row.contains("\"kind\":\"transcript\"")
                && row.contains("\"name\":\"reference-k4/execution-steer/final\"")
        })
        .unwrap();
    let fixture = felan_json::parse(row).unwrap();
    let projection: Rc<felan_tui_view::subagents::types::AgentViewTranscript> =
        Rc::new(serde_json::from_value(fixture["input"]["projection"].clone()).unwrap());
    let mut count = 0;
    for config in array(&fixture["table"]) {
        let mode = if config["mode"] == "truecolor" {
            TerminalColorMode::TrueColor
        } else {
            TerminalColorMode::Ansi256
        };
        let theme = theme(text(&config["theme"]), mode);
        let style = TranscriptStyle {
            theme: Rc::new({
                let theme = theme.clone();
                move || theme.clone()
            }),
            markdown: Rc::new(client_markdown_theme(move || theme.clone())),
            padding: 1,
            mermaid: MermaidMode::Off,
            transform_mermaid: None,
        };
        let mut transcript = AgentTranscript::new(
            style,
            transcript_keys(),
            cfg!(target_os = "macos"),
            Rc::new(|| {}),
            Rc::new(|name| {
                ask_user_tool_presentation(name).or_else(|| terminal_tool_presentation(name))
            }),
        );
        transcript.show_projection(projection.clone(), 1766784000000.);
        for step in array(&config["steps"]) {
            transcript.set_tools_expanded(step["input"]["expanded"] == true);
            for (width, expected) in [40, 80, 120].into_iter().zip(array(&step["widths"])) {
                compare(&*transcript.render(width), expected).unwrap_or_else(|diff| {
                    panic!(
                        "{} {}, width {width}, {}: {diff}",
                        config["mode"], config["theme"], step["input"]
                    )
                });
                count += 1;
            }
        }
    }
    assert_eq!(count, 24);
    eprintln!("{count} tool block renders matched.");
}
