use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use felan_tui_dialogs::keybindings::parse_client_keybindings;
use felan_tui_forms::{ShortcutOverride, normalize_ask_user_shortcut};
use felan_tui_input::SharedKeybindings;
use felan_tui_view::theme::theme_setting;
use serde_json::{Map, Value, json};

const SETTINGS_LIMIT: usize = 256 * 1024;

pub(crate) fn apply_keybindings(keys: &SharedKeybindings, values: &Value) -> Result<(), String> {
    let bindings = parse_client_keybindings(&values["keybindings"])?;
    keys.write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .set_user_bindings(bindings);
    Ok(())
}

#[derive(Clone)]
pub struct ClientPreferences {
    values: Value,
    presentation_overrides: Value,
    effective: Option<Value>,
    pub warnings: Vec<String>,
}

impl Default for ClientPreferences {
    fn default() -> Self {
        Self {
            values: json!({"presentation":{"askUser":{"displayMode":"inline","singleSelectLayout":"auto","overlayToggleKey":"alt+o","commentToggleKey":"ctrl+g"},"tasks":{"displayMode":"inline"},"promptHistory":{"displayMode":"inline"},"contextView":{"displayMode":"inline"},"powerline":{"style":"minimal","charset":"text","autoWrap":true,"padding":1,"lines":[{"segments":{"directory":{"enabled":true,"style":"fish"},"git":{"enabled":true,"showSha":false},"savings":{"enabled":true,"align":"right"}}},{"segments":{"context":{"enabled":true,"displayStyle":"text","showTokensOnly":true},"session":{"enabled":true,"type":"cost"},"subscription":{"enabled":true,"showProviderName":false,"showReset":true},"model":{"enabled":true,"align":"right"}}},{"segments":{"status":{"enabled":true}}}]}},
            "theme":"felan-dark", "hideThinking":false,"showImages":true,"imageWidthCells":60,"outputPad":1,"toolDisplay":"grouped","keybindings":{},"hardwareCursor":false,"clearOnShrink":false,"terminalProgress":false,"editorPadding":1,"autocompleteMaxVisible":5,"mermaid":"streaming","quietStartup":false,"fullscreenScrollbar":"auto","fullscreenCopyOnSelect":true,"fullscreenWheelScrollLines":"auto"}),
            presentation_overrides: Value::Null,
            effective: None,
            warnings: Vec::new(),
        }
    }
}

impl ClientPreferences {
    pub fn values(&self) -> &Value {
        self.effective.as_ref().unwrap_or(&self.values)
    }

    pub(crate) fn with_presentation_overrides(mut self, overrides: Value) -> Result<Self, String> {
        if overrides.as_object().is_none_or(Map::is_empty) {
            self.effective = None;
            self.presentation_overrides = Value::Null;
            return Ok(self);
        }
        validate_presentation(&overrides)?;
        let mut effective = self.values.clone();
        merge_presentation(&mut effective["presentation"], &overrides);
        self.effective = Some(effective);
        self.presentation_overrides = overrides;
        Ok(self)
    }

    pub async fn load(root: Option<PathBuf>) -> Result<Self, String> {
        let Some(root) = root else {
            return Ok(Self::default());
        };
        tokio::task::spawn_blocking(move || read(&root).map(|(values, _)| values))
            .await
            .map_err(|error| error.to_string())?
    }

    pub async fn update(&self, root: Option<PathBuf>, patch: Value) -> Result<Self, String> {
        let patch = patch
            .as_object()
            .ok_or("Expected a client settings object.")?;
        if patch.is_empty() {
            return Err("Expected at least one client setting.".into());
        }
        for (key, value) in patch {
            validate(key, value)?;
        }
        let mut next = if let Some(root) = root {
            let mut patch = patch.clone();
            if let Some(groups) = patch.get_mut("presentation").and_then(Value::as_object_mut) {
                for (id, fields) in groups {
                    if let Some(fields) = fields.as_object_mut() {
                        fields.retain(|key, value| {
                            self.values["presentation"][id].get(key) != Some(value)
                        });
                    }
                }
            }
            tokio::task::spawn_blocking(move || write(&root, patch))
                .await
                .map_err(|error| error.to_string())??
        } else {
            let mut next = self.clone();
            apply_patch(&mut next.values, patch.clone());
            next
        };
        if next.warnings.is_empty() {
            next.warnings.clone_from(&self.warnings);
        }
        next.with_presentation_overrides(self.presentation_overrides.clone())
    }
}

fn validate(key: &str, value: &Value) -> Result<(), String> {
    let in_range = |min, max| value.as_u64().is_some_and(|n| (min..=max).contains(&n));
    let one_of = |choices: &[&str]| value.as_str().is_some_and(|s| choices.contains(&s));
    let ok = match key {
        "theme" => return theme_setting(value.as_str().unwrap_or_default()).map(|_| ()),
        "keybindings" => return parse_client_keybindings(value).map(|_| ()),
        "presentation" => return validate_presentation(value),
        "hideThinking"
        | "showImages"
        | "hardwareCursor"
        | "clearOnShrink"
        | "terminalProgress"
        | "fullscreenCopyOnSelect" => value.is_boolean(),
        "quietStartup" => value.is_boolean() || value == "header",
        "imageWidthCells" => in_range(1, 4096),
        "outputPad" => in_range(0, 16),
        "editorPadding" => in_range(0, 3),
        "autocompleteMaxVisible" => in_range(3, 20),
        "toolDisplay" => one_of(&["grouped", "full"]),
        "mermaid" => one_of(&["off", "final", "streaming"]),
        "fullscreenScrollbar" => one_of(&["auto", "always", "hidden"]),
        "fullscreenWheelScrollLines" => value == "auto" || in_range(1, 100),
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("Invalid client setting: {key}"))
    }
}

fn validate_presentation(value: &Value) -> Result<(), String> {
    let fields = value
        .as_object()
        .ok_or("Expected a presentation preferences object.")?;
    for (name, entry) in fields {
        if !matches!(
            name.as_str(),
            "askUser" | "tasks" | "promptHistory" | "contextView" | "powerline"
        ) {
            return Err(format!("Unknown presentation preference: {name}"));
        }
        let entry = entry
            .as_object()
            .ok_or("Expected a presentation preferences object.")?;
        if name == "powerline" {
            for (key, value) in entry {
                let valid = match key.as_str() {
                    "style" => matches!(value.as_str(), Some("minimal" | "powerline" | "capsule")),
                    "charset" => matches!(value.as_str(), Some("text" | "unicode")),
                    "autoWrap" => value.is_boolean(),
                    "padding" => value.as_f64().is_some_and(|n| (0.0..=4096.0).contains(&n)),
                    "lines" => {
                        felan_tui_panels::powerline::Config::new(Default::default(), value).is_ok()
                    }
                    _ => false,
                };
                if !valid {
                    return Err(format!("Invalid presentation preference: {name}.{key}"));
                }
            }
            continue;
        }
        for (key, value) in entry {
            let valid = match key.as_str() {
                "displayMode" => matches!(value.as_str(), Some("inline" | "overlay")),
                "singleSelectLayout" if name == "askUser" => {
                    matches!(value.as_str(), Some("auto" | "list"))
                }
                "overlayToggleKey" | "commentToggleKey" if name == "askUser" => {
                    if let Some(key) = value.as_str().filter(|key| {
                        key.encode_utf16().count() <= 128
                            && !key.bytes().any(|c| c.is_ascii_control())
                    }) {
                        if normalize_ask_user_shortcut(Some(Some(key))) == ShortcutOverride::Inherit
                        {
                            return Err("Invalid ask-user shortcut.".into());
                        }
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if !valid {
                return Err(format!("Invalid presentation preference: {name}.{key}"));
            }
        }
    }
    Ok(())
}

fn read(root: &Path) -> Result<(ClientPreferences, Value), String> {
    let mut defaults = ClientPreferences::default();
    let Some(root) = directory(root, false)? else {
        return Ok((defaults, json!({})));
    };
    let document = if let Some(local) = directory(&root.join("tui"), false)? {
        load_json(&local.join("settings.json"), SETTINGS_LIMIT)?.unwrap_or_else(|| json!({}))
    } else {
        json!({})
    };
    let fields = document
        .as_object()
        .ok_or("Client settings must be an object.")?;
    let legacy = match load_json(&root.join("settings.json"), SETTINGS_LIMIT) {
        Ok(Some(legacy)) if legacy.is_object() => legacy,
        Ok(None) => Value::Null,
        _ => {
            legacy_warning(&mut defaults);
            Value::Null
        }
    };
    for (key, raw) in [
        ("theme", &legacy["theme"]),
        ("hideThinking", &legacy["hideThinkingBlock"]),
        ("showImages", &legacy["terminal"]["showImages"]),
        ("imageWidthCells", &legacy["terminal"]["imageWidthCells"]),
        ("outputPad", &legacy["outputPad"]),
        ("toolDisplay", &legacy["felanTui"]["toolDisplay"]),
        ("mermaid", &legacy["markdown"]["mermaid"]),
        ("hardwareCursor", &legacy["showHardwareCursor"]),
        ("editorPadding", &legacy["editorPaddingX"]),
        ("autocompleteMaxVisible", &legacy["autocompleteMaxVisible"]),
        ("clearOnShrink", &legacy["terminal"]["clearOnShrink"]),
        (
            "terminalProgress",
            &legacy["terminal"]["showTerminalProgress"],
        ),
        ("quietStartup", &legacy["quietStartup"]),
        ("fullscreenScrollbar", &legacy["fullscreenScrollbar"]),
        ("fullscreenCopyOnSelect", &legacy["fullscreenCopyOnSelect"]),
        (
            "fullscreenWheelScrollLines",
            &legacy["fullscreenWheelScrollLines"],
        ),
    ] {
        if fields.contains_key(key) || raw.is_null() {
            continue;
        }
        if validate(key, raw).is_ok() {
            defaults.values[key] = raw.clone();
        } else {
            legacy_warning(&mut defaults);
        }
    }
    if !fields.contains_key("keybindings") {
        let standalone = match load_json(&root.join("keybindings.json"), 64 * 1024) {
            Ok(value) => value,
            Err(_) => {
                legacy_warning(&mut defaults);
                None
            }
        };
        let inline = legacy["felanTui"].get("keybindings");
        for input in standalone.iter().chain(inline) {
            let Some(input) = input.as_object() else {
                legacy_warning(&mut defaults);
                continue;
            };
            for (key, value) in input {
                let mut bindings = defaults.values["keybindings"].clone();
                bindings[key] = value.clone();
                if validate("keybindings", &bindings).is_ok() {
                    defaults.values["keybindings"] = bindings;
                } else {
                    legacy_warning(&mut defaults);
                }
            }
        }
    }
    for name in [
        "askUser",
        "tasks",
        "promptHistory",
        "contextView",
        "powerline",
    ] {
        let extensions = &legacy["extensionConfig"];
        let source = if name == "contextView" {
            extensions.get("context-view").unwrap_or(&extensions[name])
        } else {
            &extensions[name]
        };
        if let Some(fields) = source.as_object() {
            for (key, value) in fields {
                if defaults.values["presentation"][name].get(key).is_none()
                    || document["presentation"][name].get(key).is_some()
                {
                    continue;
                }
                let mut value = value.clone();
                if name == "powerline"
                    && key == "lines"
                    && let Some(lines) = value.as_array_mut()
                {
                    for line in lines {
                        if let Some(segments) = line["segments"].as_object_mut() {
                            for segment in segments.values_mut().filter_map(Value::as_object_mut) {
                                for old in [
                                    "showWorkingTree",
                                    "showStashCount",
                                    "periodDays",
                                    "maxWindows",
                                ] {
                                    segment.shift_remove(old);
                                }
                            }
                        }
                    }
                }
                if validate_presentation(&json!({name:{key:value}})).is_ok() {
                    defaults.values["presentation"][name][key] = value;
                } else {
                    legacy_warning(&mut defaults);
                }
            }
        }
    }
    for (key, value) in fields {
        if key == "presentation" || defaults.values.get(key).is_some() {
            validate(key, value)?;
            if key == "presentation" {
                merge_presentation(&mut defaults.values[key], value);
            } else {
                defaults.values[key] = value.clone();
            }
        }
    }
    Ok((defaults, document))
}

fn legacy_warning(values: &mut ClientPreferences) {
    if values.warnings.is_empty() {
        values.warnings.push(
            "Invalid legacy display preferences were skipped; valid preferences were retained."
                .into(),
        );
    }
}

fn merge_presentation(destination: &mut Value, patch: &Value) {
    for (id, fields) in patch.as_object().into_iter().flatten() {
        if let (Some(group), Some(fields)) = (destination[id].as_object_mut(), fields.as_object()) {
            group.extend(fields.clone());
        }
    }
}

fn apply_patch(values: &mut Value, patch: Map<String, Value>) {
    for (key, value) in patch {
        if key == "presentation" {
            merge_presentation(&mut values[key], &value);
        } else {
            values[key] = value;
        }
    }
}

fn write(root: &Path, patch: Map<String, Value>) -> Result<ClientPreferences, String> {
    let root = directory(root, true)?.ok_or("Client configuration directory changed.")?;
    let local =
        directory(&root.join("tui"), true)?.ok_or("Client configuration directory changed.")?;
    let (mut current, mut document) = read(&root)?;
    apply_patch(&mut current.values, patch);
    if let (Some(target), Some(values)) = (document.as_object_mut(), current.values.as_object()) {
        target.extend(values.clone());
    }
    let contents = felan_json::to_string_pretty(&document) + "\n";
    if contents.len() > SETTINGS_LIMIT {
        return Err("Client settings exceed their size limit.".into());
    }
    let persist = || -> io::Result<()> {
        let mut temporary = tempfile::Builder::new()
            .prefix(".settings-")
            .suffix(".tmp")
            .tempfile_in(&local)?;
        temporary.write_all(contents.as_bytes())?;
        temporary.as_file().sync_all()?;
        if directory(&root.join("tui"), false).ok().flatten().as_ref() != Some(&local) {
            return Err(io::Error::other("Client configuration directory changed."));
        }
        temporary.persist(local.join("settings.json"))?;
        #[cfg(unix)]
        File::open(&local)?.sync_all()?;
        Ok(())
    };
    persist().map_err(|error| error.to_string())?;
    Ok(current)
}

fn directory(path: &Path, create: bool) -> Result<Option<PathBuf>, String> {
    if create {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(path) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error.to_string()),
        }
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if safe_directory(&meta) => fs::canonicalize(path)
            .map(Some)
            .map_err(|error| error.to_string()),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !create => Ok(None),
        Err(error) => Err(error.to_string()),
        _ => Err("Unsafe client configuration directory.".into()),
    }
}

fn safe_directory(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.is_dir() && meta.uid() == nix::unistd::getuid().as_raw() && meta.mode() & 0o022 == 0
    }
    #[cfg(not(unix))]
    meta.is_dir()
}

pub(crate) fn load_text(path: &Path, limit: usize) -> Result<Option<String>, String> {
    let before = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => meta,
        Ok(_) => return Err("Unsafe client configuration file.".into()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.to_string()),
    };
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK).bits());
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.to_string()),
    };
    let after = file.metadata().map_err(|err| err.to_string())?;
    if !after.is_file() || after.len() > limit as u64 {
        return Err("Unsafe or oversized client configuration file.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if after.uid() != nix::unistd::getuid().as_raw()
            || after.nlink() != 1
            || before.dev() != after.dev()
            || before.ino() != after.ino()
        {
            return Err("Unsafe or oversized client configuration file.".into());
        }
    }
    #[cfg(not(unix))]
    let _ = before;
    let mut content = String::new();
    file.take((limit + 1) as u64)
        .read_to_string(&mut content)
        .map_err(|err| err.to_string())?;
    if content.len() > limit {
        return Err("Client configuration file exceeds its size limit.".into());
    }
    Ok(Some(content))
}

fn load_json(path: &Path, limit: usize) -> Result<Option<Value>, String> {
    load_text(path, limit)?
        .map(|text| {
            let json = text.strip_prefix('\u{feff}').unwrap_or(&text);
            felan_json::parse(json).map_err(|err| err.to_string())
        })
        .transpose()
}

pub async fn theme_files(
    root: Option<PathBuf>,
) -> Result<Vec<(String, Result<Option<String>, String>)>, String> {
    let Some(root) = root else {
        return Ok(Vec::new());
    };
    tokio::task::spawn_blocking(move || {
        let Some(root) = directory(&root, false)? else {
            return Ok(Vec::new());
        };
        let Some(path) = directory(&root.join("themes"), false)? else {
            return Ok(Vec::new());
        };
        fs::read_dir(path)
            .map_err(|error| error.to_string())?
            .take(257)
            .map(|row| {
                let row = row.map_err(|error| error.to_string())?;
                let name = row.file_name().to_string_lossy().into_owned();
                let result = if name.ends_with(".json") {
                    load_text(&row.path(), 256 * 1024)
                } else {
                    Ok(None)
                };
                Ok((name, result))
            })
            .collect()
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, RwLock};

    use felan_tui_dialogs::keybindings::create_client_keybindings;

    use super::*;

    #[tokio::test]
    async fn saved_preferences_and_live_keys_match_original() {
        let recorded = felan_json::parse(include_str!("../cases/mounts.json")).unwrap();
        let cases = recorded["preferences"].as_array().unwrap();
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let root = tempfile::tempdir().unwrap();
            let path = || Some(root.path().to_owned());
            if let Some(legacy) = case.get("legacy") {
                fs::write(
                    root.path().join("settings.json"),
                    felan_json::to_string(legacy),
                )
                .unwrap();
            }
            let store = ClientPreferences::load(path())
                .await
                .unwrap()
                .with_presentation_overrides(case["overrides"].clone())
                .unwrap();
            let keys = Arc::new(RwLock::new(create_client_keybindings(Default::default())));
            let listener_keys = keys.clone();
            let inspect = || json!(listener_keys.read().unwrap().get_keys("app.tools.inspect"));
            apply_keybindings(&keys, store.values()).unwrap();
            assert_eq!(inspect(), case["beforeKeys"], "{name}");
            if let Some(external) = case.get("external") {
                ClientPreferences::load(path())
                    .await
                    .unwrap()
                    .update(path(), json!({"presentation":external}))
                    .await
                    .unwrap();
            }
            let updated = store.update(path(), case["patch"].clone()).await;
            assert_eq!(json!(updated.is_ok()), case["accepted"], "{name}");
            let active = match updated {
                Ok(next) => next,
                Err(error) => {
                    assert_eq!(
                        json!(format!("Client preferences: {error}")),
                        case["notice"],
                        "{name}"
                    );
                    store
                }
            };
            apply_keybindings(&keys, active.values()).unwrap();
            assert_eq!(inspect(), case["afterKeys"], "{name}");
            assert_eq!(active.values()["presentation"], case["effective"], "{name}");
            let persisted = match fs::read_to_string(root.path().join("tui/settings.json")) {
                Ok(text) => felan_json::parse(&text).unwrap(),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Value::Null,
                Err(error) => panic!("{name}: {error}"),
            };
            assert_eq!(persisted, case["persisted"], "{name}");
        }
        println!("{} preference update cases matched", cases.len());
    }
}
