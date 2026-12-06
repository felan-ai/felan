use std::cmp::Ordering;
use std::sync::{Arc, LazyLock, RwLock};

use indexmap::IndexMap;

use crate::keys::{BindingKey, KeyContext, KeyId};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeybindingValue {
    One(KeyId),
    Many(Vec<KeyId>),
}

impl KeybindingValue {
    pub fn as_slice(&self) -> &[KeyId] {
        match self {
            Self::One(key) => std::slice::from_ref(key),
            Self::Many(keys) => keys,
        }
    }
}

impl From<&str> for KeybindingValue {
    fn from(key: &str) -> Self {
        Self::One(key.into())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeybindingDefinition {
    pub default_keys: KeybindingValue,
    pub description: Option<String>,
}

pub type KeybindingDefinitions = IndexMap<String, KeybindingDefinition>;
pub type KeybindingsConfig = IndexMap<String, KeybindingValue>;

macro_rules! defaults {
    ($($id:literal => $keys:tt, $description:literal;)+) => {
        IndexMap::from([$((
            $id.into(),
            KeybindingDefinition { default_keys: defaults!(@keys $keys), description: Some($description.into()) }
        )),+])
    };
    (@keys [$($key:literal),*]) => { KeybindingValue::Many(vec![$($key.into()),*]) };
    (@keys $key:literal) => { KeybindingValue::One($key.into()) };
}

pub static TUI_KEYBINDINGS: LazyLock<KeybindingDefinitions> = LazyLock::new(|| {
    defaults! {
        "tui.editor.cursorUp" => "up", "Move cursor up";
        "tui.editor.cursorDown" => "down", "Move cursor down";
        "tui.editor.historyPrevious" => [], "Select previous prompt history entry";
        "tui.editor.historyNext" => [], "Select next prompt history entry";
        "tui.editor.cursorLeft" => ["left", "ctrl+b"], "Move cursor left";
        "tui.editor.cursorRight" => ["right", "ctrl+f"], "Move cursor right";
        "tui.editor.cursorWordLeft" => ["alt+left", "ctrl+left", "alt+b"], "Move cursor word left";
        "tui.editor.cursorWordRight" => ["alt+right", "ctrl+right", "alt+f"], "Move cursor word right";
        "tui.editor.cursorLineStart" => ["home", "ctrl+a"], "Move to line start";
        "tui.editor.cursorLineEnd" => ["end", "ctrl+e"], "Move to line end";
        "tui.editor.jumpForward" => "ctrl+]", "Jump forward to character";
        "tui.editor.jumpBackward" => "ctrl+alt+]", "Jump backward to character";
        "tui.editor.pageUp" => ["pageUp", "ctrl+pageUp"], "Page up";
        "tui.editor.pageDown" => ["pageDown", "ctrl+pageDown"], "Page down";
        "tui.editor.deleteCharBackward" => ["backspace", "shift+backspace"], "Delete character backward";
        "tui.editor.deleteCharForward" => ["delete", "shift+delete", "ctrl+d"], "Delete character forward";
        "tui.editor.deleteWordBackward" => ["ctrl+w", "alt+backspace"], "Delete word backward";
        "tui.editor.deleteWordForward" => ["alt+d", "alt+delete"], "Delete word forward";
        "tui.editor.deleteToLineStart" => "ctrl+u", "Delete to line start";
        "tui.editor.deleteToLineEnd" => "ctrl+k", "Delete to line end";
        "tui.editor.yank" => "ctrl+y", "Yank";
        "tui.editor.yankPop" => "alt+y", "Yank pop";
        "tui.editor.undo" => "ctrl+-", "Undo";
        "tui.input.newLine" => ["shift+enter", "ctrl+j"], "Insert newline";
        "tui.input.submit" => "enter", "Submit input";
        "tui.input.tab" => "tab", "Tab / autocomplete";
        "tui.input.copy" => "ctrl+c", "Copy selection";
        "tui.select.up" => "up", "Move selection up";
        "tui.select.down" => "down", "Move selection down";
        "tui.select.pageUp" => "pageUp", "Selection page up";
        "tui.select.pageDown" => "pageDown", "Selection page down";
        "tui.select.confirm" => "enter", "Confirm selection";
        "tui.select.cancel" => ["escape", "ctrl+c"], "Cancel selection";
        "tui.altScreen.pageUp" => "pageUp", "Scroll viewport up one page";
        "tui.altScreen.pageDown" => "pageDown", "Scroll viewport down one page";
        "tui.altScreen.halfPageUp" => [], "Scroll viewport up half a page";
        "tui.altScreen.halfPageDown" => [], "Scroll viewport down half a page";
        "tui.altScreen.lineUp" => [], "Scroll viewport up one line";
        "tui.altScreen.lineDown" => [], "Scroll viewport down one line";
        "tui.altScreen.previousPrompt" => ["ctrl+shift+up", "ctrl+up"], "Jump to previous semantic prompt";
        "tui.altScreen.nextPrompt" => ["ctrl+shift+down", "ctrl+down"], "Jump to next semantic prompt";
        "tui.altScreen.search" => "ctrl+shift+f", "Search the primary scroll view";
        "tui.altScreen.searchNext" => ["enter", "ctrl+g"], "Select the next search match";
        "tui.altScreen.searchPrevious" => ["shift+enter", "ctrl+shift+g"], "Select the previous search match";
        "tui.altScreen.searchClose" => "escape", "Close transcript search";
        "tui.altScreen.top" => "ctrl+home", "Scroll viewport to top";
        "tui.altScreen.bottom" => "ctrl+end", "Scroll viewport to bottom";
    }
});

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeybindingConflict {
    pub key: KeyId,
    pub keybindings: Vec<String>,
}

#[derive(Debug)]
struct ResolvedKeys {
    names: Vec<KeyId>,
    parsed: Vec<BindingKey>,
}

#[derive(Debug)]
pub struct KeybindingsManager {
    definitions: KeybindingDefinitions,
    user_bindings: KeybindingsConfig,
    keys_by_id: IndexMap<String, ResolvedKeys>,
    conflicts: Vec<KeybindingConflict>,
}

impl Default for KeybindingsManager {
    fn default() -> Self {
        Self::new(TUI_KEYBINDINGS.clone(), KeybindingsConfig::new())
    }
}

impl KeybindingsManager {
    pub fn new(
        mut definitions: KeybindingDefinitions,
        mut user_bindings: KeybindingsConfig,
    ) -> Self {
        order_keys(&mut definitions);
        order_keys(&mut user_bindings);
        let mut manager = Self {
            definitions,
            user_bindings,
            keys_by_id: IndexMap::new(),
            conflicts: Vec::new(),
        };
        manager.rebuild();
        manager
    }

    fn rebuild(&mut self) {
        self.conflicts.clear();
        let mut claims: IndexMap<&str, Vec<&str>> = IndexMap::new();
        for (binding, keys) in &self.user_bindings {
            if self.definitions.contains_key(binding) {
                for key in normalized(keys) {
                    claims.entry(key).or_default().push(binding);
                }
            }
        }
        for (key, claimants) in claims {
            if claimants.len() > 1 {
                self.conflicts.push(KeybindingConflict {
                    key: key.into(),
                    keybindings: claimants.into_iter().map(str::to_owned).collect(),
                });
            }
        }
        self.keys_by_id.clear();
        for (id, definition) in &self.definitions {
            let keys = self
                .user_bindings
                .get(id)
                .unwrap_or(&definition.default_keys);
            let names: Vec<_> = normalized(keys).map(str::to_owned).collect();
            let parsed = names
                .iter()
                .filter_map(|key| BindingKey::parse(key))
                .collect();
            self.keys_by_id
                .insert(id.clone(), ResolvedKeys { names, parsed });
        }
    }

    pub fn matches(&self, data: &[u8], id: &str) -> bool {
        self.matches_with(data, id, KeyContext::for_input(data))
    }

    pub fn matches_with(&self, data: &[u8], id: &str, context: KeyContext) -> bool {
        self.keys_by_id.get(id).is_some_and(|keys| {
            keys.parsed
                .iter()
                .any(|&key| context.matches_binding(data, key))
        })
    }

    pub fn get_keys(&self, id: &str) -> &[KeyId] {
        self.keys_by_id.get(id).map_or(&[], |keys| &keys.names)
    }

    pub fn get_definition(&self, id: &str) -> Option<&KeybindingDefinition> {
        self.definitions.get(id)
    }

    pub fn get_conflicts(&self) -> &[KeybindingConflict] {
        &self.conflicts
    }

    pub fn set_user_bindings(&mut self, mut bindings: KeybindingsConfig) {
        order_keys(&mut bindings);
        self.user_bindings = bindings;
        self.rebuild();
    }

    pub fn get_user_bindings(&self) -> &KeybindingsConfig {
        &self.user_bindings
    }

    pub fn get_resolved_bindings(&self) -> KeybindingsConfig {
        self.keys_by_id
            .iter()
            .map(|(id, keys)| {
                let value = match keys.names.as_slice() {
                    [key] => KeybindingValue::One(key.clone()),
                    keys => KeybindingValue::Many(keys.to_vec()),
                };
                (id.clone(), value)
            })
            .collect()
    }
}

fn normalized(value: &KeybindingValue) -> impl Iterator<Item = &str> {
    let keys = value.as_slice();
    keys.iter()
        .enumerate()
        .filter_map(|(i, key)| (!keys[..i].contains(key)).then_some(key.as_str()))
}

fn order_keys<T>(map: &mut IndexMap<String, T>) {
    fn array_index(key: &str) -> Option<u32> {
        if key.is_empty()
            || (key.len() > 1 && key.starts_with('0'))
            || !key.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        key.parse::<u32>().ok().filter(|&n| n < u32::MAX)
    }

    if map.keys().any(|key| array_index(key).is_some()) {
        map.sort_by(|a, _, b, _| match (array_index(a), array_index(b)) {
            (Some(a), Some(b)) => a.cmp(&b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        });
    }
}

pub type SharedKeybindings = Arc<RwLock<KeybindingsManager>>;

static GLOBAL_KEYBINDINGS: LazyLock<RwLock<SharedKeybindings>> =
    LazyLock::new(|| RwLock::new(Arc::new(RwLock::new(KeybindingsManager::default()))));

pub fn get_keybindings() -> SharedKeybindings {
    Arc::clone(
        &GLOBAL_KEYBINDINGS
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

pub fn set_keybindings(keybindings: SharedKeybindings) {
    *GLOBAL_KEYBINDINGS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = keybindings;
}

pub fn get_select_page_index(
    keybindings: &KeybindingsManager,
    data: &[u8],
    selected_index: f64,
    item_count: f64,
    page_size: f64,
) -> Option<f64> {
    let direction = if keybindings.matches(data, "tui.select.pageUp") {
        -1.0
    } else if keybindings.matches(data, "tui.select.pageDown") {
        1.0
    } else {
        return None;
    };
    let next = selected_index + direction * page_size;
    Some(if item_count.is_nan() || next.is_nan() {
        f64::NAN
    } else {
        (item_count - 1.0).min(next).max(0.0)
    })
}
