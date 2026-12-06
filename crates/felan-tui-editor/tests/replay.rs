use std::{
    cell::RefCell,
    collections::VecDeque,
    future::ready,
    io,
    rc::Rc,
    sync::{Arc, Mutex},
    task::{Context, Wake, Waker},
};

use felan_tui_core::{
    Component, MouseButton, MouseEvent, MouseEventType, MouseResponse, TuiHost, component_handle,
    erase_component,
};
use felan_tui_editor::{
    AutocompleteIo, AutocompleteItem, AutocompleteProvider, AutocompleteSuggestions,
    CancellationToken, CombinedAutocompleteProvider, Completion, CompletionFuture, Cursor,
    DirectoryEntry, Editor, EditorComponent, EditorLines, EditorOptions, EditorTheme, Input,
    InputOptions, SettingItem, SettingSubmenu, SettingsList, SettingsListTheme, SlashCommand,
    SubmenuClose, apply_completion, word_wrap_line,
};
use felan_tui_input::{KeybindingValue, KeybindingsConfig, get_keybindings};
use futures::channel::oneshot;
use serde_json::{Value, json};

const WIDTHS: [usize; 4] = [20, 40, 80, 120];
type Events = Arc<Mutex<Vec<Value>>>;

fn emit(events: &Events, event: Value) {
    events.lock().unwrap().push(event);
}

struct Host {
    rows: usize,
    events: Events,
}
impl TuiHost for Host {
    fn request_render(&self) {
        emit(&self.events, json!(["render"]));
    }
    fn terminal_rows(&self) -> usize {
        self.rows
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}
fn integer(value: &Value) -> usize {
    value.as_u64().unwrap() as usize
}

struct FixtureIo {
    fixture: Rc<Value>,
    missing: bool,
}
impl FixtureIo {
    fn entries(&self, path: &str) -> Option<&Vec<Value>> {
        let local = path
            .trim_end_matches('/')
            .strip_prefix("/fixture")?
            .trim_start_matches('/');
        self.fixture["directories"][if local.is_empty() { "." } else { local }].as_array()
    }

    fn walk(&self, directory: &str, base: &str, shallow: bool, out: &mut Vec<(String, String)>) {
        if let Some(entries) = self.entries(directory) {
            for entry in entries {
                let name = text(&entry[0]);
                let is_dir = entry[1].as_bool().unwrap();
                let path = format!("{base}{name}{}", if is_dir { "/" } else { "" });
                if is_dir && !shallow {
                    self.walk(
                        &format!("{}/{name}", directory.trim_end_matches('/')),
                        &path,
                        shallow,
                        out,
                    );
                }
                out.push((path, name.to_owned()));
            }
        }
    }
}

impl AutocompleteIo for FixtureIo {
    fn read_dir(&self, directory: &str) -> io::Result<Vec<DirectoryEntry>> {
        self.entries(directory)
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| DirectoryEntry {
                        name: text(&entry[0]).into(),
                        is_directory: entry[1].as_bool().unwrap(),
                    })
                    .collect()
            })
            .ok_or(io::ErrorKind::NotFound.into())
    }
    fn is_directory(&self, path: &str) -> bool {
        self.entries(path).is_some()
    }
    fn run_fd(
        &self,
        _: &str,
        args: Vec<String>,
        _: CancellationToken,
    ) -> CompletionFuture<io::Result<String>> {
        if self.missing {
            return Box::pin(ready(Err(io::ErrorKind::NotFound.into())));
        }
        let mut files = Vec::new();
        let mut tail = &args[16..];
        let depth = matches!(tail, [flag, max, ..] if flag == "--max-depth" && max == "1");
        if depth {
            tail = &tail[2..];
        }
        let full = tail.first().is_some_and(|arg| arg == "--full-path");
        if full {
            tail = &tail[1..];
        }
        let pattern = match tail {
            [] => "",
            [separator, pattern] if separator == "--" && !pattern.is_empty() => pattern,
            _ => panic!("expected -- before fd pattern: {args:?}"),
        };
        let filter = regex::RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()
            .unwrap();
        self.walk(&args[1], "", depth, &mut files);
        let output = files
            .into_iter()
            .filter(|(path, name)| filter.is_match(if full { path } else { name }))
            .map(|(path, _)| {
                let prefix = if path.starts_with('-') { "./" } else { "" };
                format!("{prefix}{path}\n")
            })
            .collect();
        Box::pin(ready(Ok(output)))
    }
}

fn file_provider(fixture: &Rc<Value>, mode: &str) -> Rc<dyn AutocompleteProvider> {
    let commands = fixture["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let mut command = SlashCommand::new(text(&entry[0]));
            command.description = entry[1].as_str().map(str::to_owned);
            command.argument_hint = entry[2].as_str().map(str::to_owned);
            if command.name == "theme" {
                command.argument_completions = Some(Rc::new(|prefix| {
                    let items = ["dark", "day", "light"]
                        .into_iter()
                        .filter(|s| s.starts_with(prefix))
                        .map(item)
                        .collect();
                    Box::pin(ready(Some(items)))
                }));
            }
            command
        })
        .collect();
    Rc::new(CombinedAutocompleteProvider::new(
        commands,
        "/fixture",
        "/fixture/home",
        (mode != "disabled").then(|| "fd".into()),
        Rc::new(FixtureIo {
            fixture: fixture.clone(),
            missing: mode == "missing",
        }),
    ))
}

struct AbortWake {
    events: Events,
    before: String,
}
impl Wake for AbortWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        emit(&self.events, json!(["aborted", self.before]));
    }
}

type CancelledListener = CompletionFuture<()>;
struct Delayed {
    events: Events,
    waiting: RefCell<VecDeque<oneshot::Sender<String>>>,
    abort_listeners: RefCell<Vec<CancelledListener>>,
}

impl AutocompleteProvider for Delayed {
    fn get_suggestions(
        &self,
        lines: EditorLines,
        cursor: Cursor,
        _: bool,
        cancel: CancellationToken,
    ) -> CompletionFuture<Option<AutocompleteSuggestions>> {
        let before = String::from_utf16(
            &lines[cursor.line]
                .encode_utf16()
                .take(cursor.col)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        emit(&self.events, json!(["requested", before]));
        let mut listener: CancelledListener = Box::pin(cancel.cancelled_owned());
        let waker = Waker::from(Arc::new(AbortWake {
            events: self.events.clone(),
            before: before.clone(),
        }));
        assert!(
            listener
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        self.abort_listeners.borrow_mut().push(listener);
        let (send, receive) = oneshot::channel();
        self.waiting.borrow_mut().push_back(send);
        let prefix = before.rsplit(' ').next().unwrap().to_owned();
        Box::pin(async move {
            Some(AutocompleteSuggestions {
                items: vec![item(&receive.await.ok()?)],
                prefix,
            })
        })
    }
    fn apply_completion(
        &self,
        lines: EditorLines,
        cursor: Cursor,
        item: &AutocompleteItem,
        prefix: &str,
    ) -> Completion {
        apply_completion(lines, cursor, item, prefix)
    }
}

fn item(text: &str) -> AutocompleteItem {
    AutocompleteItem {
        value: text.into(),
        label: text.into(),
        description: None,
    }
}

fn settings(events: &Events) -> SettingsList {
    let submenu: SettingSubmenu = Rc::new(|value, done| {
        let mut child = Input::new(InputOptions {
            prompt: format!("Value ({value}): "),
            ..Default::default()
        });
        let done = Rc::new(RefCell::new(Some(done)));
        let submit = done.clone();
        child.on_submit = Some(Box::new(move |value| {
            if let Some(cb) = submit.borrow_mut().take() {
                cb(SubmenuClose {
                    selected_value: (!value.is_empty()).then(|| value.to_owned()),
                    navigate_to: (value == "x").then(|| "size".into()),
                });
            }
        }));
        child.on_escape = Some(Box::new(move || {
            if let Some(cb) = done.borrow_mut().take() {
                cb(SubmenuClose::default());
            }
        }));
        erase_component(&component_handle(child))
    });
    let items = vec![
        SettingItem {
            description: Some("Wrap long lines and preserve the cursor while typing.".into()),
            values: vec!["no".into(), "yes".into()],
            ..SettingItem::new("wrap", "Line wrapping", "no")
        },
        SettingItem {
            description: Some("Choose a theme.".into()),
            submenu: Some(submenu.clone()),
            ..SettingItem::new("theme", "Theme", "default")
        },
        SettingItem {
            submenu: Some(submenu),
            ..SettingItem::new("size", "Font size", "12")
        },
        SettingItem {
            description: Some("Read without editing.".into()),
            values: vec!["no".into(), "yes".into()],
            ..SettingItem::new("read", "Read only", "no")
        },
    ];
    let change = events.clone();
    let cancel = events.clone();
    SettingsList::new(
        items,
        2,
        SettingsListTheme::default(),
        Box::new(move |id, value| emit(&change, json!(["change", id, value]))),
        Box::new(move || emit(&cancel, json!(["cancel"]))),
        true,
    )
}

enum Subject {
    Editor(Box<Editor>),
    Input(Input),
    Settings(Box<SettingsList>),
}
impl Subject {
    fn component(&mut self) -> &mut dyn Component {
        match self {
            Self::Editor(editor) => editor.as_mut(),
            Self::Input(input) => input,
            Self::Settings(settings) => settings.as_mut(),
        }
    }

    fn state(&self) -> (String, Value) {
        match self {
            Self::Editor(editor) => {
                let cursor = editor.cursor();
                (
                    editor.text(),
                    json!({"line": cursor.line, "col": cursor.col}),
                )
            }
            Self::Input(input) => (input.value().into(), json!(input.cursor())),
            Self::Settings(settings) => (
                settings.query().unwrap_or("").into(),
                json!(settings.search_cursor().unwrap_or(0)),
            ),
        }
    }
}

fn mouse(subject: &mut Subject, step: &Value) -> Value {
    let kind = match text(&step[1]) {
        "press" => MouseEventType::Press,
        "click" => MouseEventType::Click,
        "wheel" => MouseEventType::Wheel,
        other => panic!("unknown mouse action {other}"),
    };
    let x = step[2].as_i64().unwrap() as isize;
    let y = step[3].as_i64().unwrap() as isize;
    let response = subject.component().handle_mouse(MouseEvent {
        kind,
        button: MouseButton::Left,
        x,
        y,
        screen_x: x,
        screen_y: y,
        width: integer(&step[4]),
        height: 20,
        shift: false,
        alt: false,
        ctrl: false,
        wheel_delta: step[5].as_i64().map(|delta| delta as isize),
        click_count: None,
    });
    match response {
        Some(MouseResponse::Direct(result)) => {
            let mut fields = json!({"handled": result.handled});
            if result.focus {
                fields["focus"] = json!(true);
            }
            if let Some(render) = result.render {
                fields["render"] = json!(render);
            }
            fields
        }
        Some(MouseResponse::Forwarded(_)) => panic!("fixture expects a direct dispatch"),
        None => Value::Null,
    }
}

fn replay(case: &Value, fixture: &Rc<Value>) -> (usize, Vec<Value>) {
    let name = text(&case["name"]);
    let mut bindings = KeybindingsConfig::new();
    if case["customHistory"] == true {
        bindings.insert(
            "tui.editor.historyPrevious".into(),
            KeybindingValue::One("ctrl+p".into()),
        );
        bindings.insert(
            "tui.editor.historyNext".into(),
            KeybindingValue::One("ctrl+n".into()),
        );
    }
    if case["customDelete"] == true {
        bindings.insert(
            "tui.editor.deleteCharBackward".into(),
            KeybindingValue::One("ctrl+shift+backspace".into()),
        );
        bindings.insert(
            "tui.editor.deleteCharForward".into(),
            KeybindingValue::One("ctrl+shift+delete".into()),
        );
    }
    if case["customSubmit"] == true {
        bindings.insert(
            "tui.input.newLine".into(),
            KeybindingValue::Many(vec!["enter".into(), "ctrl+j".into()]),
        );
        bindings.insert(
            "tui.input.submit".into(),
            KeybindingValue::One("shift+enter".into()),
        );
    }
    get_keybindings()
        .write()
        .unwrap()
        .set_user_bindings(bindings);
    let events = Events::default();
    let delayed = Rc::new(Delayed {
        events: events.clone(),
        waiting: RefCell::new(VecDeque::new()),
        abort_listeners: RefCell::new(Vec::new()),
    });
    let is_delayed = case["provider"] == "delayed";
    let mut subject = match text(&case["kind"]) {
        "editor" => {
            let host = Rc::new(Host {
                rows: case["rows"].as_u64().unwrap_or(24) as usize,
                events: events.clone(),
            });
            let mut editor = Editor::new(
                host,
                EditorTheme::default(),
                EditorOptions {
                    padding_x: case["paddingX"].as_u64().unwrap_or(0) as usize,
                    autocomplete_max_visible: case["maxVisible"].as_u64().map(|n| n as usize),
                },
            );
            let change = events.clone();
            let submit = events.clone();
            editor.on_change = Some(Box::new(move |value| {
                emit(&change, json!(["change", value]))
            }));
            editor.on_submit = Some(Box::new(move |value| {
                emit(&submit, json!(["submit", value]))
            }));
            if is_delayed {
                editor.set_autocomplete_provider(Some(delayed.clone()));
            } else if case["provider"].is_string() {
                editor.set_autocomplete_provider(Some(file_provider(
                    fixture,
                    text(&case["provider"]),
                )));
            }
            Subject::Editor(Box::new(editor))
        }
        "input" => {
            let mut input = Input::new(InputOptions {
                prompt: case["prompt"].as_str().unwrap_or("> ").into(),
                placeholder: case["placeholder"].as_str().unwrap_or("").into(),
                ..Default::default()
            });
            let submit = events.clone();
            let cancel = events.clone();
            input.on_submit = Some(Box::new(move |value| {
                emit(&submit, json!(["submit", value]))
            }));
            input.on_escape = Some(Box::new(move || emit(&cancel, json!(["cancel"]))));
            Subject::Input(input)
        }
        "settings" => Subject::Settings(Box::new(settings(&events))),
        other => panic!("unknown subject kind {other}"),
    };
    let mut width = None;
    let mut old_timer = None;
    let mut diffs = Vec::new();
    let mut matching = 0;
    let steps = case["steps"].as_array().unwrap();
    for (i, step) in steps.iter().enumerate() {
        let mut mouse_result = Value::Null;
        match text(&step[0]) {
            "key" => subject.component().handle_input(text(&step[1])),
            "focus" => subject
                .component()
                .focusable()
                .unwrap()
                .set_focused(step[1].as_bool().unwrap()),
            "text" => match &mut subject {
                Subject::Editor(editor) => editor.set_text(text(&step[1])),
                Subject::Input(input) => input.set_value(text(&step[1])),
                _ => unreachable!(),
            },
            "interactionWidth" => {
                let w = integer(&step[1]);
                width = Some(w);
                subject.component().render(w);
            }
            "mouse" => mouse_result = mouse(&mut subject, step),
            "resolve" => delayed
                .waiting
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| panic!("no delay to resolve in {name}#{i}"))
                .send(text(&step[1]).into())
                .unwrap(),
            action => {
                if let Subject::Editor(editor) = &mut subject {
                    match action {
                        "history" => editor.add_to_history(text(&step[1])),
                        "insert" => editor.insert_text_at_cursor(text(&step[1])),
                        "disable" => editor.disable_submit = step[1].as_bool().unwrap(),
                        "timer" => {
                            if let Some(timer) = editor.autocomplete_timer() {
                                editor.fire_autocomplete_timer(timer.revision);
                            }
                        }
                        "saveTimer" => old_timer = editor.autocomplete_timer(),
                        "fireOld" => {
                            if let Some(timer) = old_timer {
                                editor.fire_autocomplete_timer(timer.revision);
                            }
                        }
                        other => panic!("unknown editor action {other}"),
                    }
                } else {
                    panic!("editor action in {name}")
                }
            }
        }
        if let Subject::Editor(editor) = &mut subject {
            if !is_delayed && let Some(timer) = editor.autocomplete_timer() {
                editor.fire_autocomplete_timer(timer.revision);
            }
            let _ = editor.poll_autocomplete(&mut Context::from_waker(Waker::noop()));
        }
        let (value, cursor) = subject.state();
        let frames: Vec<_> = WIDTHS
            .iter()
            .map(|&w| {
                subject
                    .component()
                    .render(w)
                    .iter()
                    .map(|line| json!(line.as_ref()))
                    .collect::<Vec<_>>()
            })
            .collect();
        if let Some(w) = width {
            subject.component().render(w);
        }
        let callbacks = std::mem::take(&mut *events.lock().unwrap());
        let actual = json!({"value":value,"cursor":cursor,"frames":frames,"callbacks":callbacks,"mouse":mouse_result});
        let expected = &case["output"][i];
        let mut fields = serde_json::Map::new();
        for field in ["value", "cursor", "frames", "callbacks", "mouse"] {
            if felan_json::to_string(&actual[field]) != felan_json::to_string(&expected[field]) {
                fields.insert(field.into(), actual[field].clone());
            }
        }
        if felan_json::to_string(&actual) == felan_json::to_string(expected) {
            matching += 1;
        } else {
            diffs.push(json!({"case": name, "step": i, "actual": fields}));
        }
    }
    get_keybindings()
        .write()
        .unwrap()
        .set_user_bindings(KeybindingsConfig::new());
    (matching, diffs)
}

#[test]
fn recorded_editor_input_and_settings() {
    let fixture = Rc::new(felan_json::parse(include_str!("../cases/fixture.json")).unwrap());
    let filter = std::env::var("FELAN_EDITOR_CASE").ok();
    let mut scripts = 0;
    let mut matching = 0;
    let mut diffs = Vec::new();
    for row in include_str!("../cases/editor.jsonl").lines() {
        let case = felan_json::parse(row).unwrap();
        if filter
            .as_ref()
            .is_some_and(|filter| !text(&case["name"]).starts_with(filter))
        {
            continue;
        }
        scripts += 1;
        let (count, found) = replay(&case, &fixture);
        matching += count;
        diffs.extend(found);
    }
    assert!(scripts > 0);
    println!(
        "{matching} exact steps across {scripts} scripts; {} differences",
        diffs.len()
    );
    for diff in diffs.iter().take(24) {
        println!("{}", felan_json::to_string(diff));
    }
    assert!(diffs.is_empty());
}

#[test]
fn recorded_word_wrap() {
    let mut count = 0;
    for row in include_str!("../cases/wrap.jsonl").lines() {
        let case = felan_json::parse(row).unwrap();
        let chunks: Vec<_> = word_wrap_line(text(&case["text"]), integer(&case["width"])).into_iter().map(|chunk| json!({"text":chunk.text, "startIndex":chunk.start_index, "endIndex":chunk.end_index})).collect();
        assert_eq!(
            felan_json::to_string(&json!(chunks)),
            felan_json::to_string(&case["output"])
        );
        count += 1;
    }
    println!("{count} exact word-wrap cases");
}

#[test]
fn recorded_completion_provider() {
    let fixture = Rc::new(felan_json::parse(include_str!("../cases/fixture.json")).unwrap());
    let mut count = 0;
    for row in include_str!("../cases/completion.jsonl").lines() {
        let case = felan_json::parse(row).unwrap();
        let provider = file_provider(&fixture, text(&case["mode"]));
        let lines: EditorLines = case["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| Rc::new(text(line).to_owned()))
            .collect();
        let cursor = Cursor {
            line: integer(&case["cursor"]["line"]),
            col: integer(&case["cursor"]["col"]),
        };
        let should_trigger = provider.should_trigger_file_completion(&lines, cursor);
        let query = provider.get_suggestions(
            lines.clone(),
            cursor,
            case["force"].as_bool().unwrap(),
            CancellationToken::new(),
        );
        let found = futures::executor::block_on(query);
        let mut applied = Vec::new();
        let suggestions = found.map(|found| {
            let items: Vec<_> = found.items.into_iter().map(|item| {
                let completion = provider.apply_completion(lines.clone(), cursor, &item, &found.prefix);
                applied.push(json!({ "lines": completion.lines.iter().map(|line| line.as_str()).collect::<Vec<_>>(), "cursorLine": completion.cursor.line, "cursorCol": completion.cursor.col }));
                let mut value = json!({ "value": item.value, "label": item.label });
                if let Some(desc) = item.description { value["description"] = json!(desc); }
                value
            }).collect();
            json!({ "items": items, "prefix": found.prefix })
        });
        let actual = json!({ "shouldTrigger": should_trigger, "suggestions": suggestions, "applied": applied });
        assert_eq!(
            felan_json::to_string(&actual),
            felan_json::to_string(&case["output"]),
            "query {}: {}",
            count + 1,
            lines[1]
        );
        count += 1;
    }
    println!("{count} exact completion queries and their applied results");
}

#[cfg(unix)]
#[test]
fn real_process_output_exit_and_cancellation() {
    use felan_tui_editor::RealAutocompleteIo;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let io = RealAutocompleteIo;
        let shell = "/bin/sh";
        let args = |script: &str| vec!["-c".into(), script.into()];
        let output = io
            .run_fd(shell, args("printf 'main.ts\\n'"), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(output, "main.ts\n");
        let output = io
            .run_fd(
                shell,
                args("printf 'not a result\\n'; exit 2"),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(output.is_empty());
        let cancel = CancellationToken::new();
        cancel.cancel();
        let output = io
            .run_fd(shell, args("printf 'did not start\\n'"), cancel)
            .await
            .unwrap();
        assert!(output.is_empty());
    });
}
