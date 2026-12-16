use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    io,
    rc::Rc,
    sync::{Arc, RwLock},
    time::Duration,
};

use felan_protocol::{SessionSummary, SetupJob, SetupStatus, TreePage};
use felan_tui_core::{
    Component, Lines, colors::TerminalColorMode, component_handle, erase_component,
};
use felan_tui_dialogs::{
    command_help::{CommandHelp, SlashCommand, command_help},
    dialogs::{
        CustomOptions, DialogCallback, DialogFinish, DialogId, DialogOptions, DialogTimer,
        PendingDialog, SecondaryAction, ThemeSource, TuiDialogHost, TuiDialogs,
    },
    keybindings::{client_keybinding_label, create_client_keybindings, parse_client_keybindings},
    session_navigator::{
        SessionAction, SessionListing, SessionNavigatorOptions, SessionPicker, SessionSelection,
        pick_session,
    },
    settings_menu::{SettingsEntry, SettingsSaved},
    setup_ui::{
        DependenciesDialog, DependenciesOptions, LoginOptions, ProgressDialog, ProviderOptions,
        SetupProgressAction, TerminalSetupUi,
    },
    theme_picker::{ThemeAppearance, ThemePicker, ThemePickerCallbacks, ThemePreview},
    tree_navigator::{
        LabelDate, TreeFilter, TreeNavigator, TreeNavigatorOptions, TreeSelection, TreeViewState,
    },
};
use felan_tui_input::{KeybindingValue, set_keybindings};
use felan_tui_screen::{OverlayAnchor, OverlayOptions, SizeValue, Terminal, Tui};
use felan_tui_view::theme::{Appearance, Theme, ThemeOptions, bundled_client_themes};
use felan_tui_widgets::{SelectItem, Text};
use serde_json::{Value, json};
use time::OffsetDateTime;

const INPUTS: &str = include_str!("../cases/inputs.json");
const RECORDINGS: &str = include_str!("../cases/recordings.jsonl");
const BINDINGS: &str = include_str!("../cases/bindings.jsonl");

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn flag(value: &Value) -> bool {
    value.as_bool().unwrap_or_default()
}
fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn json_text(value: &Value) -> String {
    felan_json::to_string(value)
}

struct ScriptedTerminal(usize);
impl Terminal for ScriptedTerminal {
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
        self.0
    }
    fn rows(&self) -> usize {
        32
    }
}

fn binding(value: &KeybindingValue) -> Value {
    match value {
        KeybindingValue::One(key) => json!(key),
        KeybindingValue::Many(keys) => json!(keys),
    }
}

#[test]
fn recorded_keybindings() {
    let mut count = 0;
    for (index, line) in BINDINGS.lines().enumerate() {
        let recorded = felan_json::parse(line).unwrap();
        let actual = match parse_client_keybindings(&recorded["raw"]) {
            Ok(config) => {
                let parsed: Vec<_> = config
                    .iter()
                    .map(|(action, value)| json!([action, binding(value)]))
                    .collect();
                let mut keys = create_client_keybindings(config);
                keys.set_user_bindings(keys.get_user_bindings().clone());
                let resolved = keys.get_resolved_bindings();
                let definitions: Vec<_> = resolved
                    .keys()
                    .map(|action| {
                        let definition = keys.get_definition(action).unwrap();
                        let mut value = json!({"defaultKeys": binding(&definition.default_keys)});
                        if let Some(description) = &definition.description {
                            value["description"] = json!(description);
                        }
                        json!([action, value, client_keybinding_label(action)])
                    })
                    .collect();
                let resolved: Vec<_> = resolved
                    .iter()
                    .map(|(action, value)| json!([action, binding(value)]))
                    .collect();
                let conflicts: Vec<_> = keys.get_conflicts().iter().map(|conflict| json!({"key": conflict.key, "keybindings": conflict.keybindings})).collect();
                json!({"parsed": parsed, "resolved": resolved, "conflicts": conflicts, "definitions": definitions})
            }
            Err(error) => json!({"error": error}),
        };
        let expected = &recorded["expected"];
        if actual != *expected {
            for field in ["parsed", "resolved", "conflicts", "definitions", "error"] {
                if actual[field] == expected[field] {
                    continue;
                }
                if actual[field].is_array() && expected[field].is_array() {
                    let a = array(&actual[field]);
                    let e = array(&expected[field]);
                    assert_eq!(a.len(), e.len(), "case {index} {field} count");
                    for (n, (a, e)) in a.iter().zip(e).enumerate() {
                        assert_eq!(json_text(a), json_text(e), "case {index} {field}[{n}]");
                    }
                } else {
                    assert_eq!(actual[field], expected[field], "case {index} {field}");
                }
            }
        }
        assert_eq!(json_text(&actual), json_text(expected), "case {index} JSON");
        count += 1;
    }
    println!("{count} keybinding cases matched");
}

type Events = Rc<RefCell<Vec<Value>>>;
type Completion = Rc<RefCell<Option<Value>>>;
type ClipboardCallback = Box<dyn FnOnce(bool)>;

struct Fixture {
    tui: Tui,
    dialogs: TuiDialogs,
    id: Option<DialogId>,
    theme: ThemeSource,
    appearance: ThemeAppearance,
    preview: ThemePreview,
    events: Events,
    completed: Completion,
    saved: Rc<RefCell<Option<SettingsSaved>>>,
    copied: Rc<RefCell<Option<ClipboardCallback>>>,
    timers: BTreeMap<DialogId, Duration>,
    pending: Option<PendingDialog<String>>,
    progress: Option<ProgressDialog>,
    addons: Option<DependenciesDialog>,
    session: Option<SessionPicker>,
}

impl Fixture {
    fn new(
        width: usize,
        theme_name: &str,
        themes: Rc<HashMap<String, Rc<Theme>>>,
        height: usize,
    ) -> Self {
        let initial = themes[theme_name].clone();
        let current = Rc::new(RefCell::new(initial.clone()));
        let theme: ThemeSource = Rc::new({
            let current = current.clone();
            move || current.borrow().clone()
        });
        let dark = theme_name.ends_with("dark");
        let appearance: ThemeAppearance = Rc::new(move || {
            if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            }
        });
        let events: Events = Default::default();
        let preview: ThemePreview = Rc::new({
            let events = events.clone();
            move |value| {
                events.borrow_mut().push(json!(["preview", value]));
                let name = value.map(|value| {
                    if let Some((light, darker)) = value.split_once('/') {
                        if dark { darker } else { light }
                    } else {
                        value
                    }
                });
                *current.borrow_mut() = name
                    .and_then(|name| themes.get(name).cloned())
                    .unwrap_or_else(|| initial.clone());
            }
        });
        let mut dialogs = TuiDialogs::new(theme.clone());
        dialogs.set_inline(
            Box::new(|tui, component| {
                tui.add_child(component.clone());
                tui.set_focus(Some(component.clone()));
                Ok(Box::new(move |tui| {
                    tui.remove_child(&component);
                    tui.set_focus(None);
                    Ok(())
                }))
            }),
            Some(Box::new(move || height)),
        );
        dialogs.subscribe(Box::new({
            let events = events.clone();
            move |secret| events.borrow_mut().push(json!(["secret", secret]))
        }));
        let mut tui = Tui::new(ScriptedTerminal(width), Default::default());
        tui.start().unwrap();
        Self {
            tui,
            dialogs,
            id: None,
            theme,
            appearance,
            preview,
            events,
            completed: Default::default(),
            saved: Default::default(),
            copied: Default::default(),
            timers: BTreeMap::new(),
            pending: None,
            progress: None,
            addons: None,
            session: None,
        }
    }

    fn open(&mut self, case: &Value, inputs: &Value) {
        let options = &case["options"];
        let keys = if options["bindings"].is_null() {
            Default::default()
        } else {
            parse_client_keybindings(&options["bindings"]).unwrap()
        };
        let keys = Arc::new(RwLock::new(create_client_keybindings(keys)));
        set_keybindings(keys.clone());
        let aborted = flag(&options["abortBefore"]);
        let mut dialog = DialogOptions {
            aborted,
            timeout: options["timeout"].as_u64().map(Duration::from_millis),
            secret: flag(&options["secret"]),
            placeholder: options["placeholder"].as_str().map(str::to_owned),
            initial_value: options["initialValue"].as_str().map(str::to_owned),
            confirm_label: options["confirmLabel"].as_str().map(str::to_owned),
            ..Default::default()
        };
        if flag(&options["secondary"]) {
            let events = self.events.clone();
            dialog.secondary = Some(SecondaryAction {
                key: "app.tools.inspect".into(),
                label: "inspect".into(),
                select: Box::new(move |value| {
                    events.borrow_mut().push(json!(["secondary", value]))
                }),
            });
        }
        let completed = &self.completed;
        let setup = TerminalSetupUi::new(self.theme.clone(), keys.clone(), Box::new(|| true));
        let height = self.dialogs.viewport_height(&self.tui);
        let id = match string(&case["kind"]) {
            "select" => {
                let choices = items(&inputs[options["choices"].as_str().unwrap_or("colors")]);
                self.dialogs.select(
                    &mut self.tui,
                    "Choose a \x1b[31mcolor\x1b[0m",
                    &choices,
                    dialog,
                    done(completed, |x: String| json!(x)),
                )
            }
            "confirm" => self.dialogs.confirm(
                &mut self.tui,
                "Confirm?",
                "The choice changes the setup.",
                dialog,
                Box::new({
                    let completed = completed.clone();
                    move |value| *completed.borrow_mut() = Some(json!(value.unwrap()))
                }),
            ),
            "input" => self.dialogs.input(
                &mut self.tui,
                "Your \x1b[31mname\x1b[0m",
                string(&options["initial"]),
                dialog,
                done(completed, |x: String| json!(x)),
            ),
            "editor" => self.dialogs.editor(
                &mut self.tui,
                "Edit instructions",
                string(&options["initial"]),
                dialog,
                done(completed, |x: String| json!(x)),
            ),
            "custom" if flag(&options["deferred"]) => {
                let pending = self.dialogs.begin_custom(
                    &self.tui,
                    aborted,
                    None,
                    done(completed, |x: String| json!(x)),
                );
                let id = pending.id();
                self.pending = Some(pending);
                Ok(id)
            }
            "custom" => {
                let overlay = flag(&options["overlay"]);
                let events = self.events.clone();
                let custom = CustomOptions {
                    on_dispose: None,
                    overlay,
                    overlay_options: overlay.then_some(Box::new(|| OverlayOptions {
                        width: Some(SizeValue::Percent(75.0)),
                        anchor: OverlayAnchor::BottomCenter,
                        ..Default::default()
                    })),
                    on_handle: Some(Box::new({
                        let events = events.clone();
                        move |_, _| events.borrow_mut().push(json!(["handle"]))
                    })),
                };
                self.dialogs.try_custom(
                    &mut self.tui,
                    aborted,
                    None,
                    custom,
                    done(completed, |x: String| json!(x)),
                    |finish| {
                        if flag(&options["factoryError"]) {
                            return Err(io::Error::other("Factory failed."));
                        }
                        if flag(&options["finishImmediately"]) {
                            finish(Some("early".into()));
                        }
                        Ok(erase_component(&component_handle(Leaf {
                            finish,
                            events,
                            keys: String::new(),
                        })))
                    },
                )
            }
            "help" => {
                let commands: Vec<_> = array(&inputs["commands"])
                    .iter()
                    .map(|command| SlashCommand {
                        name: string(&command["name"]),
                        description: command["description"].as_str(),
                    })
                    .collect();
                let text = command_help(&keys.read().unwrap(), &commands);
                self.dialogs.custom(
                    &mut self.tui,
                    false,
                    None,
                    CustomOptions::default(),
                    done(completed, |_: ()| Value::Null),
                    |finish| {
                        erase_component(&component_handle(CommandHelp::new(
                            &text,
                            Box::new(|| {}),
                            Box::new(move || finish(None)),
                        )))
                    },
                )
            }
            "theme" => {
                let names = array(&inputs["themeNames"])
                    .iter()
                    .map(|n| string(n).to_owned())
                    .collect();
                let preview = self.preview.clone();
                self.dialogs.custom(
                    &mut self.tui,
                    false,
                    None,
                    CustomOptions::default(),
                    done(completed, |x: String| json!(x)),
                    |finish| {
                        erase_component(&component_handle(ThemePicker::new(
                            names,
                            string(&options["current"]),
                            self.theme.clone(),
                            self.appearance.clone(),
                            ThemePickerCallbacks {
                                preview,
                                save: Rc::new({
                                    let finish = finish.clone();
                                    move |value| finish(Some(value))
                                }),
                                cancel: Rc::new(move || finish(None)),
                                changed: Rc::new(|| {}),
                            },
                        )))
                    },
                )
            }
            "settings" => {
                let settings = self.settings_entries(&inputs["settings"]);
                self.dialogs.settings(
                    &mut self.tui,
                    settings,
                    self.appearance.clone(),
                    done(completed, |_: ()| Value::Null),
                )
            }
            "providers" => setup.providers(
                &mut self.dialogs,
                &mut self.tui,
                ProviderOptions {
                    title: "Provider",
                    choices: &items(&inputs["providers"]),
                    initial_search: string(&options["initialSearch"]),
                    aborted,
                },
                done(completed, |x: String| json!(x)),
            ),
            "login" => setup.login(
                &mut self.dialogs,
                &mut self.tui,
                LoginOptions {
                    job: &job(inputs, options),
                    provider: "Provider",
                    aborted,
                },
                done(completed, |x: String| json!(x)),
            ),
            "dependencies" => {
                let mut status = json!({
                    "providers": [], "credentials": [],
                    "dependencies": if options["choices"] == "empty" { json!([]) } else { inputs["deps"].clone() },
                });
                if let Some(policy) = options.get("policy") {
                    status["dependencyInstalls"] = policy.clone();
                }
                let height = self.dialogs.viewport_height(&self.tui);
                let addons = setup
                    .dependencies(
                        &mut self.dialogs,
                        &mut self.tui,
                        DependenciesOptions {
                            status: serde_json::from_value(status).unwrap(),
                            selected_id: options["selected"].as_str(),
                            viewport_height: Some(height),
                            aborted,
                        },
                        done(completed, |x| json!(x)),
                    )
                    .unwrap();
                let id = addons.id;
                self.addons = Some(addons);
                Ok(id)
            }
            "progress" => {
                let progress = setup
                    .progress(
                        &mut self.dialogs,
                        &mut self.tui,
                        &job(inputs, options),
                        aborted,
                        done(completed, |action| match action {
                            SetupProgressAction::Links => json!("links"),
                        }),
                    )
                    .unwrap();
                let id = progress.id;
                self.progress = Some(progress);
                Ok(id)
            }
            "session" => {
                let first = summaries(&inputs["sessionData"][string(&options["list"])]);
                let cwd = if options["list"] == "real" {
                    first[0].cwd.clone()
                } else {
                    "/fixture/home/project".into()
                };
                let now = inputs["now"].as_u64().unwrap();
                let picker = pick_session(
                    &mut self.dialogs,
                    &mut self.tui,
                    SessionListing {
                        first,
                        has_more: flag(&options["pages"]),
                    },
                    SessionNavigatorOptions {
                        cwd,
                        home: string(&inputs["fixtureHome"]).into(),
                        current: options["current"].as_str().map(str::to_owned),
                        manage: options["manage"].as_bool().unwrap_or(true),
                        viewport_height: Rc::new(move || height),
                        now_millis: Rc::new(move || now),
                    },
                    done(completed, session_result),
                )
                .unwrap();
                let id = picker.id;
                self.session = Some(picker);
                Ok(id)
            }
            "tree" => {
                let page: TreePage =
                    serde_json::from_value(inputs["treeData"][string(&options["tree"])].clone())
                        .unwrap();
                let view = &options["view"];
                let state = TreeViewState {
                    filter: parse_filter(string(&view["filter"])),
                    query: string(&view["query"]).into(),
                    folded: array(&view["folded"])
                        .iter()
                        .map(|v| string(v).into())
                        .collect(),
                    show_label_timestamps: flag(&view["showLabelTimestamps"]),
                };
                let now = inputs["now"].as_u64().unwrap();
                self.dialogs.custom(
                    &mut self.tui,
                    false,
                    None,
                    CustomOptions::default(),
                    done(completed, tree_result),
                    |finish| {
                        let tree = TreeNavigator::new(
                            page,
                            TreeNavigatorOptions {
                                selected: options["selected"].as_str().map(str::to_owned),
                                view: state,
                                height: Rc::new(move || height),
                                now_millis: Rc::new(move || now),
                                local_date: Rc::new(label_date),
                                copy: Rc::new({
                                    let copied = self.copied.clone();
                                    let events = self.events.clone();
                                    move |text, done| {
                                        events.borrow_mut().push(json!(["copy", text]));
                                        *copied.borrow_mut() = Some(done);
                                    }
                                }),
                                request_render: Rc::new(|| {}),
                                darwin: flag(&inputs["darwin"]),
                            },
                            self.theme.clone(),
                            finish,
                        );
                        erase_component(&component_handle(tree))
                    },
                )
            }
            kind => panic!("Unknown fixture kind {kind}"),
        };
        self.id = Some(id.unwrap());
        self.reconcile();
    }

    fn settings_entries(&self, entries: &Value) -> Vec<SettingsEntry> {
        array(entries)
            .iter()
            .map(|entry| {
                let id = string(&entry["id"]).to_owned();
                let change = string(&entry["change"]).to_owned();
                SettingsEntry {
                    id: id.clone(),
                    label: string(&entry["label"]).into(),
                    description: string(&entry["description"]).into(),
                    current_value: string(&entry["currentValue"]).into(),
                    values: array(&entry["values"])
                        .iter()
                        .map(|v| string(v).into())
                        .collect(),
                    edit: flag(&entry["edit"]),
                    children: entry["children"]
                        .is_array()
                        .then(|| self.settings_entries(&entry["children"])),
                    choices: entry["choices"]
                        .is_array()
                        .then(|| items(&entry["choices"])),
                    preview: flag(&entry["preview"]).then(|| self.preview.clone()),
                    change: (!change.is_empty()).then(|| {
                        Rc::new({
                            let saved = self.saved.clone();
                            let events = self.events.clone();
                            move |value: String, done: SettingsSaved| {
                                events.borrow_mut().push(json!(["change", id, value]));
                                match change.as_str() {
                                    "defer" => *saved.borrow_mut() = Some(done),
                                    "reject" => done(Err("Rejected size".into())),
                                    "trim" => done(Ok(Some(value.trim().into()))),
                                    _ => done(Ok(Some(value))),
                                }
                            }
                        }) as _
                    }),
                }
            })
            .collect()
    }

    fn reconcile(&mut self) {
        self.dialogs.reconcile(&mut self.tui);
        for timer in self.dialogs.take_timers() {
            match timer {
                DialogTimer::Start(id, delay) => {
                    self.timers.insert(id, delay);
                }
                DialogTimer::Cancel(id) => {
                    self.timers.remove(&id);
                }
            }
        }
    }

    fn step(&mut self, step: &Value, inputs: &Value) {
        let arg = &step[1];
        match string(&step[0]) {
            "key" => self
                .tui
                .handle_terminal_input_at(string(arg), std::time::Instant::now())
                .unwrap(),
            "abort" => self.dialogs.cancel(&mut self.tui, self.id.unwrap()),
            "dispose" => self.dialogs.dispose(&mut self.tui),
            "timeout" => {
                let delay = Duration::from_millis(arg.as_u64().unwrap());
                if let Some((&id, _)) = self.timers.iter().find(|(_, d)| **d == delay) {
                    self.dialogs.timeout(&mut self.tui, id);
                }
            }
            "mount" => {
                let pending = self.pending.take().unwrap();
                if arg.as_bool() == Some(false) {
                    self.dialogs
                        .fail_custom(&mut self.tui, pending, io::Error::other("Factory failed."))
                        .unwrap();
                    self.reconcile();
                    return;
                }
                let component = erase_component(&component_handle(Leaf {
                    finish: pending.finish(),
                    events: self.events.clone(),
                    keys: String::new(),
                }));
                self.dialogs
                    .mount_custom(&mut self.tui, pending, component, CustomOptions::default())
                    .unwrap();
            }
            "save" => self.saved.borrow_mut().take().unwrap()(if flag(arg) {
                Ok(None)
            } else {
                Err("\x1b[31mSave failed\x1b[0m".into())
            }),
            "clipboard" => self.copied.borrow_mut().take().unwrap()(flag(arg)),
            "refresh" => {
                let deps = &inputs["deps"];
                let mut running = deps[0].clone();
                running["installing"] = json!(true);
                let status: SetupStatus = serde_json::from_value(json!({
                    "providers": [], "credentials": [], "dependencies": [deps[2], deps[1], running],
                }))
                .unwrap();
                self.addons.as_ref().unwrap().update(status);
            }
            "tick" => {
                let p = self.progress.as_ref().unwrap();
                if let Some(timer) = p.timer() {
                    p.tick(timer.revision);
                }
            }
            "page" => self
                .session
                .as_ref()
                .unwrap()
                .add_page(summaries(&inputs["sessionData"]["page"])),
            "finishPages" => self.session.as_ref().unwrap().finish_pages(flag(arg)),
            step => panic!("Unknown step {step}"),
        }
        self.reconcile();
    }

    fn snapshot(&mut self, width: usize) -> Value {
        let overlay = self.tui.has_overlay();
        let actual_width = if overlay { width * 75 / 100 } else { width };
        let lines = self.tui.focused_component().map(|component| {
            component
                .borrow_mut()
                .render(actual_width)
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        });
        let value = self.completed.borrow();
        let events = std::mem::take(&mut *self.events.borrow_mut());
        json!({"lines": lines, "completed": value.is_some(), "value": &*value, "events": events, "secret": self.dialogs.secret_input_active(), "overlay": overlay})
    }

    fn close(mut self) {
        self.dialogs.dispose(&mut self.tui);
        self.reconcile();
        assert!(self.timers.is_empty());
        assert!(
            self.progress
                .is_none_or(|progress| progress.timer().is_none())
        );
        assert!(self.session.is_none_or(|session| !session.is_open()));
        self.tui.stop(false).unwrap();
    }
}

struct Leaf {
    finish: DialogFinish<String>,
    events: Events,
    keys: String,
}
impl Component for Leaf {
    fn render(&mut self, width: usize) -> Lines {
        Text::new(format!("Custom: {}", self.keys), 1, 0, None).render(width)
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn handle_input(&mut self, data: &str) {
        if data == "\r" {
            (self.finish)(Some(self.keys.clone()));
        } else {
            self.keys.push_str(data);
        }
    }
}
impl Drop for Leaf {
    fn drop(&mut self) {
        self.events.borrow_mut().push(json!(["disposed"]));
    }
}

fn done<T: 'static>(
    completed: &Completion,
    value: impl FnOnce(T) -> Value + 'static,
) -> DialogCallback<T> {
    let completed = completed.clone();
    Box::new(move |result| {
        *completed.borrow_mut() = Some(match result {
            Ok(result) => result.map_or(Value::Null, value),
            Err(error) => json!({"error": error.to_string()}),
        });
    })
}

fn job(inputs: &Value, options: &Value) -> SetupJob {
    serde_json::from_value(inputs["jobs"][string(&options["job"])].clone()).unwrap()
}
fn summaries(entries: &Value) -> Vec<SessionSummary> {
    serde_json::from_value(entries.clone()).unwrap()
}
fn items(entries: &Value) -> Vec<SelectItem> {
    array(entries)
        .iter()
        .map(|item| SelectItem {
            value: string(&item["value"]).into(),
            label: string(&item["label"]).into(),
            description: item["description"].as_str().map(str::to_owned),
        })
        .collect()
}

fn session_result(selection: SessionSelection) -> Value {
    let action = match selection.action {
        SessionAction::Resume => "resume",
        SessionAction::Rename => "rename",
        SessionAction::Delete => "delete",
    };
    json!({"session": selection.session, "action": action})
}
fn parse_filter(value: &str) -> TreeFilter {
    match value {
        "noTools" => TreeFilter::NoTools,
        "userOnly" => TreeFilter::UserOnly,
        "labeledOnly" => TreeFilter::LabeledOnly,
        "all" => TreeFilter::All,
        _ => TreeFilter::Default,
    }
}
fn tree_result(selection: TreeSelection) -> Value {
    match selection {
        TreeSelection::Select { entry_id } => json!({"action": "select", "entryId": entry_id}),
        TreeSelection::Label {
            entry_id,
            label,
            view,
        } => {
            let filter = match view.filter {
                TreeFilter::Default => "default",
                TreeFilter::NoTools => "noTools",
                TreeFilter::UserOnly => "userOnly",
                TreeFilter::LabeledOnly => "labeledOnly",
                TreeFilter::All => "all",
            };
            json!({"action": "label", "entryId": entry_id, "label": label, "view": {"filter": filter, "query": view.query, "folded": view.folded, "showLabelTimestamps": view.show_label_timestamps}})
        }
    }
}
fn label_date(timestamp: u64) -> Option<LabelDate> {
    let date = OffsetDateTime::from_unix_timestamp_nanos(i128::from(timestamp) * 1_000_000).ok()?;
    Some(LabelDate {
        year: date.year(),
        month: u8::from(date.month()),
        day: date.day(),
        hour: date.hour(),
        minute: date.minute(),
    })
}

#[test]
fn open_tracks_ordinary_and_secret_dialogs_until_disposal() {
    let themes = Rc::new(
        bundled_client_themes(ThemeOptions {
            mode: TerminalColorMode::Ansi256,
            attributes: true,
        })
        .unwrap(),
    );
    let mut fixture = Fixture::new(100, "felan-dark", themes, 40);
    assert!(!fixture.dialogs.open());
    let ordinary = fixture
        .dialogs
        .input(
            &mut fixture.tui,
            "Ordinary",
            "",
            DialogOptions::default(),
            Box::new(|_| {}),
        )
        .unwrap();
    assert!(fixture.dialogs.open());
    assert!(!fixture.dialogs.secret_input_active());
    let secret = fixture
        .dialogs
        .input(
            &mut fixture.tui,
            "Secret",
            "",
            DialogOptions {
                secret: true,
                ..Default::default()
            },
            Box::new(|_| {}),
        )
        .unwrap();
    assert!(fixture.dialogs.open());
    assert!(fixture.dialogs.secret_input_active());
    fixture.dialogs.cancel(&mut fixture.tui, ordinary);
    assert!(fixture.dialogs.open());
    fixture.dialogs.cancel(&mut fixture.tui, secret);
    assert!(!fixture.dialogs.open());
    fixture
        .dialogs
        .input(
            &mut fixture.tui,
            "Pending",
            "",
            DialogOptions::default(),
            Box::new(|_| {}),
        )
        .unwrap();
    fixture.dialogs.dispose(&mut fixture.tui);
    assert!(!fixture.dialogs.open());
}

#[test]
fn recorded_ui() {
    let inputs = felan_json::parse(INPUTS).unwrap();
    let themes = Rc::new(
        bundled_client_themes(ThemeOptions {
            mode: TerminalColorMode::Ansi256,
            attributes: true,
        })
        .unwrap(),
    );
    let cases: HashMap<_, _> = array(&inputs["cases"])
        .iter()
        .map(|case| (string(&case["name"]), case))
        .collect();
    let filter = std::env::var("FELAN_DIALOG_CASE").unwrap_or_default();
    let mut count = 0;
    let mut matching = 0;
    let mut frames = 0;
    let mut matching_frames = 0;
    let mut failures = BTreeMap::<String, String>::new();
    let mut surrogate_differences = 0;
    for row in RECORDINGS.lines() {
        let recorded = felan_json::parse(row).unwrap();
        let name = string(&recorded["case"]);
        if !name.starts_with(&filter) {
            continue;
        }
        count += 1;
        let case = cases[name];
        let theme = string(&recorded["theme"]);
        let width = recorded["width"].as_u64().unwrap() as usize;
        let height = case["options"]["height"].as_u64().unwrap_or(22) as usize;
        let mut fixture = Fixture::new(width, theme, themes.clone(), height);
        fixture.open(case, &inputs);
        let mut matched = true;
        let steps = array(&case["steps"]);
        let expected = array(&recorded["expected"]);
        assert_eq!(steps.len() + 1, expected.len(), "{name}");
        for (index, expected) in expected.iter().enumerate() {
            frames += 1;
            if let Some(step) = index.checked_sub(1).map(|i| &steps[i]) {
                fixture.step(step, &inputs);
            }
            let actual = fixture.snapshot(width);
            if json_text(&actual) == json_text(expected) {
                matching_frames += 1;
            } else {
                matched = false;
                if name == "tree-search-utf16" && index == 2 {
                    let mut terminal = expected.clone();
                    let line = &mut terminal["lines"][if width == 40 { 8 } else { 5 }];
                    let raw = line["utf16"].as_array().unwrap();
                    assert_eq!(
                        raw.iter()
                            .filter(|unit| unit.as_u64() == Some(0xd83e))
                            .count(),
                        1
                    );
                    *line = line["terminalUtf8"].clone();
                    assert_eq!(
                        json_text(&actual),
                        json_text(&terminal),
                        "{name} {theme}/{width} terminal encoding"
                    );
                    surrogate_differences += 1;
                    continue;
                }
                failures.entry(name.into()).or_insert_with(|| {
                    let differences: Vec<_> = ["completed", "value", "events", "secret", "overlay"]
                        .into_iter()
                        .filter(|key| actual[key] != expected[key])
                        .map(|key| {
                            format!("{key}: actual {} expected {}", actual[key], expected[key])
                        })
                        .collect();
                    let (a, e) = (array(&actual["lines"]), array(&expected["lines"]));
                    let line = (0..a.len().max(e.len())).find(|&at| a.get(at) != e.get(at));
                    format!(
                        "{name} {theme}/{width} step {index}; {}\n{}",
                        differences.join("; "),
                        line.map_or_else(String::new, |at| format!(
                            "line {at}, actual [{}] {:?}\nexpected [{}] {:?}",
                            a.len(),
                            a.get(at),
                            e.len(),
                            e.get(at)
                        ))
                    )
                });
            }
        }
        if matched {
            matching += 1;
        }
        fixture.close();
    }
    println!("{matching}/{count} UI runs and {matching_frames}/{frames} steps matched");
    println!("{surrogate_differences} steps matched the original terminal encoding only");
    assert!(count > 0);
    assert!(
        failures.is_empty(),
        "{}\n",
        failures.values().cloned().collect::<Vec<_>>().join("\n")
    );
}
