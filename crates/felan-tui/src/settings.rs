use std::rc::Rc;

use felan_protocol::Operation;
use felan_tui_dialogs::{
    settings_menu::{SettingsChange, SettingsEntry},
    theme_picker::ThemePreview,
};
use serde_json::{Value, json};

use crate::{
    commands::CommandContext,
    controller::{Result, rows, string},
    interactions::choice,
};

const DISPLAY: &str = "Display only · saved defaults and this client; execution unchanged.";
const EXECUTION: &str = "Daemon defaults · new sessions or /reload; running sessions unchanged.";

impl CommandContext {
    pub(crate) async fn settings(&self) -> Result<()> {
        let controller = &self.screen.controller;
        let response = controller
            .perform(Operation::ConfigGet, json!({"scope":"global"}), None)
            .await
            .ok();
        let result = response.as_ref().map_or(&Value::Null, |v| &v["result"]);
        let local = self.preferences.borrow().values().clone();
        let values = &result["values"];
        let writable = result["writable"] == true;
        let models = controller.with_snapshot(|snapshot| {
            snapshot.map_or_else(Vec::new, |snapshot| {
                rows(&snapshot["catalog"]["models"])
                    .iter()
                    .map(|model| {
                        choice(
                            &format!("{}/{}", string(&model["provider"]), string(&model["id"])),
                            string(&model["label"]),
                            None,
                        )
                    })
                    .collect()
            })
        });
        let theme = self.local_entry(
            &local,
            None,
            "theme",
            "Theme",
            "Choose a theme or a custom light/dark pair.",
            &[],
        );
        let mut general = vec![theme];
        general.extend([
            ("hideThinking", "Hide thinking", "", &["false", "true"][..]),
            ("showImages", "Show images", "", &["true", "false"]),
            ("imageWidthCells", "Image width", "Width in cells (1–4096).", &[]),
            ("outputPad", "Output padding", "Padding in cells (0–16).", &[]),
            ("toolDisplay", "Tool display", "", &["grouped", "full"]),
            ("hardwareCursor", "Hardware cursor", "Show the terminal cursor.", &["false", "true"]),
            ("editorPadding", "Editor padding", "Horizontal padding in cells (0–3).", &["0", "1", "2", "3"]),
            ("autocompleteMaxVisible", "Autocomplete size", "Visible suggestions (3–20).", &[]),
            ("clearOnShrink", "Clear on shrink", "Clear vacated terminal rows when content shrinks.", &["false", "true"]),
            ("terminalProgress", "Terminal progress", "Report active work in supported terminal tabs.", &["false", "true"]),
            ("mermaid", "Mermaid diagrams", "Render Mermaid code blocks as Unicode diagrams.", &["off", "final", "streaming"]),
            ("quietStartup", "Quiet startup", "Hide the startup header (true), show only its title (header), or show all hints (false).", &["false", "header", "true"]),
            ("fullscreenScrollbar", "Fullscreen scrollbar", "Transcript scrollbar visibility.", &["auto", "always", "hidden"]),
            ("fullscreenCopyOnSelect", "Fullscreen copy on select", "Automatically copy selected text; when off, copy explicitly.", &["true", "false"]),
            ("fullscreenWheelScrollLines", "Fullscreen wheel scrolling", "Lines per wheel event; auto accelerates fast scrolling.", &["auto", "1", "2", "3", "5", "10"]),
        ].map(|(id, label, description, choices)| self.local_entry(&local, None, id, label, description, choices)));
        let daemon = |id, label, current, kind, description, options: &[&str]| SettingsEntry {
            id: String::from(id),
            label: String::from(label),
            current_value: current,
            description: scoped(description, EXECUTION),
            values: options.iter().map(|s| (*s).into()).collect(),
            change: Some(self.daemon_change(None, id, kind)),
            edit: options.is_empty(),
            ..Default::default()
        };
        general.extend(
            [
                (
                    "autoCompact",
                    "Auto-compact",
                    json!(true),
                    "Automatically compact context when it gets too large.",
                    &["true", "false"][..],
                ),
                (
                    "skillCommands",
                    "Skill commands",
                    json!(true),
                    "Register skills as /skill:name commands.",
                    &["true", "false"],
                ),
                (
                    "steeringMode",
                    "Steering mode",
                    json!("one-at-a-time"),
                    "Deliver queued steering messages individually or all at once.",
                    &["one-at-a-time", "all"],
                ),
                (
                    "followUpMode",
                    "Follow-up mode",
                    json!("one-at-a-time"),
                    "Deliver queued follow-up messages individually or all at once.",
                    &["one-at-a-time", "all"],
                ),
                (
                    "transport",
                    "Transport",
                    json!("auto"),
                    "Preferred transport for providers that support multiple transports.",
                    &["sse", "websocket", "websocket-cached", "auto"],
                ),
                (
                    "httpIdleTimeoutMs",
                    "HTTP idle timeout (ms)",
                    json!(300000),
                    "Maximum idle gap awaiting HTTP data; 0 disables the timeout.",
                    &[],
                ),
                (
                    "cacheWarming",
                    "Cache warming",
                    json!("off"),
                    "Off, while streaming, or also while idle when continuation is profitable.",
                    &["off", "streaming", "idle"],
                ),
                (
                    "modelThinkingLevels",
                    "Default thinking level per model (JSON)",
                    json!({}),
                    "Exact provider/model-id → level; {} clears overrides.",
                    &[],
                ),
                (
                    "imageAutoResize",
                    "Auto-resize images",
                    json!(true),
                    "Resize image input before sending to the model.",
                    &["true", "false"],
                ),
                (
                    "blockImages",
                    "Block images",
                    json!(false),
                    "Prevent images from being sent to the model.",
                    &["false", "true"],
                ),
            ]
            .map(|(id, label, fallback, description, options)| {
                let mut item = daemon(
                    id,
                    label,
                    config_text(values, id, &fallback),
                    kind(&fallback),
                    description,
                    options,
                );
                if id == "httpIdleTimeoutMs" {
                    item.description = scoped(
                        description,
                        "Daemon process default · restart the daemon to apply.",
                    );
                }
                item
            }),
        );
        general.push(self.local_entry(
            &local,
            None,
            "keybindings",
            "Keybindings (JSON)",
            "Action → key or key array; [] disables a binding.",
            &[],
        ));
        general.extend([
            SettingsEntry {
                choices: Some(models.clone()),
                edit: false,
                ..daemon(
                    "defaultModel",
                    "Default model",
                    config_text(values, "defaultModel", &json!("not set")),
                    "string",
                    "",
                    &[],
                )
            },
            daemon(
                "defaultThinking",
                "Default thinking",
                config_text(values, "defaultThinking", &json!("off")),
                "string",
                "",
                &["off", "minimal", "low", "medium", "high", "xhigh", "max"],
            ),
            daemon(
                "scopedModels",
                "Enabled models (JSON)",
                config_text(values, "scopedModels", &json!([])),
                "json",
                "",
                &[],
            ),
            section(
                "builtins",
                "Built-in extensions",
                EXECUTION,
                values["builtinExtensions"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(id, current)| SettingsEntry {
                        id: id.clone(),
                        label: id.clone(),
                        current_value: setting_text(current),
                        description: EXECUTION.into(),
                        values: vec!["true".into(), "false".into()],
                        change: Some(self.daemon_change(
                            Some(("builtinExtensions", id)),
                            id,
                            "boolean",
                        )),
                        ..Default::default()
                    })
                    .collect(),
            ),
        ]);
        if !writable {
            for entry in &mut general {
                if local.get(&entry.id).is_none() {
                    read_only(entry);
                }
            }
        }
        let mut entries = vec![section(
            "general",
            "General settings",
            &scoped(
                "Client display settings and daemon execution defaults.",
                if writable {
                    ""
                } else {
                    "Read-only or unavailable on this host."
                },
            ),
            general,
        )];
        entries.extend(self.presentation_settings(&local));
        let mut execution = vec![
            daemon(
                "codemode",
                "Code mode",
                config_text(values, "codemode", &json!("on")),
                "string",
                "",
                &["off", "on", "only"],
            ),
            SettingsEntry {
                choices: Some(
                    std::iter::once(choice("auto", "Automatic", None))
                        .chain(models)
                        .collect(),
                ),
                edit: false,
                ..daemon(
                    "classifierModel",
                    "Classifier model",
                    config_text(values, "classifierModel", &json!("auto")),
                    "string",
                    "",
                    &[],
                )
            },
        ];
        execution.extend(rows(&result["extensions"]).iter().map(|ext| {
            let id = string(&ext["id"]);
            let label = string(&ext["title"]);
            let fields = rows(&ext["fields"]);
            let children = fields
                .iter()
                .map(|field| {
                    let field_id = string(&field["id"]);
                    let description = string(&field["description"]);
                    let mut row = SettingsEntry {
                        id: field_id.into(),
                        label: string(&field["label"]).into(),
                        ..Default::default()
                    };
                    if field["sensitive"] == true {
                        row.current_value = "protected".into();
                        row.description = scoped(
                            description,
                            "Sensitive setting · not editable in this selector.",
                        );
                    } else {
                        let current = &values["extensionConfig"][id][field_id];
                        let kind = string(&field["type"]);
                        row.current_value = if current.is_null() {
                            "not set".into()
                        } else {
                            setting_text(current)
                        };
                        row.description = scoped(description, EXECUTION);
                        row.values = rows(&field["values"]).iter().map(setting_text).collect();
                        if row.values.is_empty() && kind == "boolean" {
                            row.values = vec!["true".into(), "false".into()];
                        }
                        row.edit = row.values.is_empty();
                        row.change =
                            Some(self.daemon_change(Some(("extensionConfig", id)), field_id, kind));
                    }
                    row
                })
                .collect();
            SettingsEntry {
                current_value: format!(
                    "{} setting{}",
                    fields.len(),
                    if fields.len() == 1 { "" } else { "s" }
                ),
                ..section(
                    id,
                    label,
                    &scoped(&format!("Configure {label}."), EXECUTION),
                    children,
                )
            }
        }));
        if !writable {
            for entry in &mut execution {
                read_only(entry);
            }
        }
        entries.extend(execution);
        let appearance = self.appearance.clone();
        self.screen
            .dialogs
            .run(&self.signal, |dialogs, tui, done| {
                dialogs.settings(tui, entries, Rc::new(move || appearance.get()), done)
            })
            .await?;
        Ok(())
    }

    fn presentation_settings(&self, local: &Value) -> Vec<SettingsEntry> {
        let entries = |group, fields: &[(&str, &str, &str, &[&str])]| {
            fields
                .iter()
                .map(|&(id, label, description, choices)| {
                    self.local_entry(local, Some(group), id, label, description, choices)
                })
                .collect()
        };
        [
            (
                "askUser",
                "Ask User display",
                entries(
                    "askUser",
                    &[
                        (
                            "displayMode",
                            "Display mode",
                            "Render questions inline or in a centered overlay",
                            &["overlay", "inline"],
                        ),
                        (
                            "singleSelectLayout",
                            "Single-select layout",
                            "Use a wide-terminal preview automatically or always show a list",
                            &["auto", "list"],
                        ),
                        (
                            "overlayToggleKey",
                            "Overlay toggle key",
                            "Shortcut for hiding or reopening an overlay; use off to disable",
                            &[],
                        ),
                        (
                            "commentToggleKey",
                            "Comment toggle key",
                            "Shortcut for toggling optional extra context; use off to disable",
                            &[],
                        ),
                    ],
                ),
            ),
            (
                "tasks",
                "Tasks display",
                entries(
                    "tasks",
                    &[(
                        "displayMode",
                        "Display mode",
                        "Render session tasks inline or in a centered overlay",
                        &["inline", "overlay"],
                    )],
                ),
            ),
            (
                "promptHistory",
                "Prompt History display",
                entries(
                    "promptHistory",
                    &[(
                        "displayMode",
                        "Display mode",
                        "Render prompt history inline or in a centered overlay",
                        &["inline", "overlay"],
                    )],
                ),
            ),
            (
                "contextView",
                "Context View display",
                entries(
                    "contextView",
                    &[(
                        "displayMode",
                        "Display mode",
                        "Render context usage inline or in a centered overlay",
                        &["inline", "overlay"],
                    )],
                ),
            ),
            (
                "powerline",
                "Powerline display",
                entries(
                    "powerline",
                    &[
                        (
                            "style",
                            "style",
                            "Powerline footer style",
                            &["minimal", "powerline", "capsule"],
                        ),
                        (
                            "charset",
                            "charset",
                            "Powerline footer charset",
                            &["text", "unicode"],
                        ),
                        (
                            "autoWrap",
                            "autoWrap",
                            "Wrap long powerline segments",
                            &["true", "false"],
                        ),
                        ("padding", "padding", "Horizontal segment padding", &[]),
                        (
                            "lines",
                            "lines",
                            "Ordered powerline lines and segments",
                            &[],
                        ),
                    ],
                ),
            ),
        ]
        .into_iter()
        .map(|(id, label, children)| {
            section(&format!("presentation-{id}"), label, DISPLAY, children)
        })
        .collect()
    }

    fn local_entry(
        &self,
        values: &Value,
        group: Option<&str>,
        id: &str,
        label: &str,
        description: &str,
        options: &[&str],
    ) -> SettingsEntry {
        let theme = id == "theme";
        let preview = theme.then(|| {
            let (screen, themes, preferences) = (
                self.screen.clone(),
                self.themes.clone(),
                self.preferences.clone(),
            );
            Rc::new(move |value: Option<&str>| {
                let _ = themes.borrow_mut().preview(value.map(str::to_owned));
                let (screen, preferences) = (screen.clone(), preferences.clone());
                tokio::task::spawn_local(async move {
                    let values = preferences.borrow();
                    let _ = screen.apply_preferences(values.values());
                    screen.update(values.values());
                });
            }) as ThemePreview
        });
        let current = group.map_or(&values[id], |group| &values["presentation"][group][id]);
        let (screen, themes, preferences, root) = (
            self.screen.clone(),
            self.themes.clone(),
            self.preferences.clone(),
            self.config_root.clone(),
        );
        let field = id.to_owned();
        let section = group.map(str::to_owned);
        let kind = kind(current);
        let change: SettingsChange = Rc::new(move |value, done| {
            let (screen, themes, preferences, root, id, group) = (
                screen.clone(),
                themes.clone(),
                preferences.clone(),
                root.clone(),
                field.clone(),
                section.clone(),
            );
            tokio::task::spawn_local(async move {
                let result = async {
                    if theme {
                        themes.borrow().validate(&value)?;
                    }
                    let parsed = match id.as_str() {
                        "quietStartup" if value != "header" => json!(value == "true"),
                        "fullscreenWheelScrollLines" if value != "auto" => parse("number", &value)?,
                        "quietStartup" | "fullscreenWheelScrollLines" => json!(value),
                        _ => parse(kind, &value)?,
                    };
                    let patch = match group {
                        Some(group) => json!({"presentation":{group:{id:parsed}}}),
                        None => json!({id:parsed}),
                    };
                    let old = preferences.borrow().clone();
                    let next = old.update(root, patch).await?;
                    if theme {
                        themes.borrow_mut().set_saved(value.clone())?;
                    }
                    screen.apply_preferences(next.values())?;
                    screen.controller.set_notice(
                        "Display preferences saved. Running daemon execution is unchanged.",
                    );
                    screen.update(next.values());
                    preferences.replace(next);
                    Ok::<_, String>(Some(value))
                }
                .await;
                done(result.map_err(|error| {
                    let message = format!("Client preferences: {error}");
                    screen.controller.set_notice(&message);
                    message
                }));
            });
        });
        SettingsEntry {
            id: group.map_or_else(|| id.into(), |group| format!("presentation-{group}-{id}")),
            label: label.into(),
            description: if group.is_some() && !description.ends_with('.') {
                scoped(description, DISPLAY)
            } else {
                format!("{description} {DISPLAY}")
            },
            current_value: setting_text(current),
            values: options.iter().map(|s| (*s).into()).collect(),
            edit: !theme && options.is_empty(),
            choices: theme.then(|| {
                self.themes
                    .borrow()
                    .names()
                    .into_iter()
                    .map(|name| choice(name, name, None))
                    .collect()
            }),
            preview,
            change: Some(change),
            ..Default::default()
        }
    }

    fn daemon_change(&self, group: Option<(&str, &str)>, id: &str, kind: &str) -> SettingsChange {
        let (controller, signal, id, kind) = (
            self.screen.controller.clone(),
            self.signal.clone(),
            id.to_owned(),
            kind.to_owned(),
        );
        let group = group.map(|(scope, group)| (scope.to_owned(), group.to_owned()));
        Rc::new(move |value, done| {
            let (controller, signal, id, kind, group) = (
                controller.clone(),
                signal.clone(),
                id.clone(),
                kind.clone(),
                group.clone(),
            );
            tokio::task::spawn_local(async move {
                let result = async {
                    if signal.is_cancelled() { return Err("Settings closed.".into()); }
                    let parsed = parse(&kind, &value)?;
                    let requires_restart = id == "httpIdleTimeoutMs";
                    let values = match group {
                        Some((scope, group)) if scope == "builtinExtensions" => json!({scope:{group:parsed}}),
                        Some((scope, group)) => json!({scope:{group:{id:parsed}}}),
                        None => json!({id:parsed}),
                    };
                    controller.perform(Operation::ConfigSet, json!({"scope":"global", "values":values}), None).await.map_err(|error| error.message)?;
                    controller.set_notice(if requires_restart { "HTTP idle timeout saved. Restart the daemon to apply it; running sessions are unchanged." }
                        else { "Settings saved. Apply to new sessions or use /reload; running sessions are unchanged." });
                    Ok(Some(value))
                }.await;
                done(result);
            });
        })
    }
}

fn scoped(description: &str, scope: &str) -> String {
    if description.is_empty() {
        scope.into()
    } else if scope.is_empty() {
        description.into()
    } else {
        format!("{description} {scope}")
    }
}

fn config_text(values: &Value, id: &str, fallback: &Value) -> String {
    setting_text(values.get(id).unwrap_or(fallback))
}

fn setting_text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| felan_json::to_string(value), str::to_owned)
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::Array(_) | Value::Object(_) => "json",
        _ => "string",
    }
}

fn parse(kind: &str, value: &str) -> std::result::Result<Value, String> {
    match kind {
        "boolean" => Ok(json!(value == "true")),
        "json" => felan_json::parse(value).map_err(|error| error.to_string()),
        "number" => value
            .parse::<u64>()
            .ok()
            .filter(|_| value.bytes().all(|c| c.is_ascii_digit()))
            .map(|n| json!(n))
            .ok_or_else(|| "Enter a whole number in the displayed range.".into()),
        _ => Ok(json!(value)),
    }
}

fn section(
    id: &str,
    label: &str,
    description: &str,
    children: Vec<SettingsEntry>,
) -> SettingsEntry {
    SettingsEntry {
        id: id.into(),
        label: label.into(),
        description: description.into(),
        current_value: "open".into(),
        children: Some(children),
        ..Default::default()
    }
}

fn read_only(entry: &mut SettingsEntry) {
    entry.change = None;
    entry.edit = false;
    entry.values.clear();
    entry.choices = None;
    entry
        .description
        .push_str(" Read-only or unavailable on this host.");
    for child in entry.children.iter_mut().flatten() {
        read_only(child);
    }
}
