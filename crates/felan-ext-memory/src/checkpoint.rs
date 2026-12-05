use icu_collator::{Collator, CollatorBorrowed};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use crate::contracts::SessionCheckpoint;

pub const MEMORY_CONTEXT_CUSTOM_TYPE: &str = "felan-memory-context";

pub fn create_session_checkpoint<'a>(
    session_id: &str,
    session_file: Option<&str>,
    leaf_id: Option<&str>,
    branch: impl IntoIterator<Item = &'a Value>,
) -> Option<SessionCheckpoint> {
    let session_file = session_file.filter(|file| !file.is_empty())?;
    let branch = visible_entries(branch.into_iter().collect());
    let mut digester = ActiveBranchDigester::new();
    for entry in branch {
        digester.push(&entry);
    }
    Some(SessionCheckpoint {
        session_id: session_id.into(),
        session_file: session_file.into(),
        leaf_id: leaf_id.map(str::to_owned),
        transcript_digest: digester.finish(),
    })
}

pub fn is_memory_context_entry(value: &Value) -> bool {
    value["type"] == "custom_message" && value["customType"] == MEMORY_CONTEXT_CUSTOM_TYPE
}

fn visible_parent(
    by_id: &HashMap<&str, &Value>,
    start: &str,
    is_hidden: impl Fn(&str) -> bool,
) -> Option<String> {
    let mut current = start;
    let mut seen = HashSet::new();
    while is_hidden(current) {
        if !seen.insert(current) {
            return None;
        }
        current = by_id.get(current)?["parentId"].as_str()?;
    }
    Some(current.into())
}

pub fn remove_memory_context_entries(entries: &[Value]) -> Vec<Value> {
    visible_entries(entries.iter().collect())
        .into_iter()
        .map(Cow::into_owned)
        .collect()
}

fn visible_entries(entries: Vec<&Value>) -> Vec<Cow<'_, Value>> {
    let hidden = entries
        .iter()
        .filter(|entry| is_memory_context_entry(entry))
        .filter_map(|entry| entry["id"].as_str())
        .collect::<HashSet<_>>();
    let by_id = if hidden.is_empty() {
        HashMap::new()
    } else {
        entries
            .iter()
            .copied()
            .filter_map(|entry| Some((entry["id"].as_str()?, entry)))
            .collect()
    };
    entries
        .into_iter()
        .filter(|entry| entry.is_object() && !is_memory_context_entry(entry))
        .map(|entry| {
            if let Some(parent) = entry["parentId"].as_str().filter(|id| hidden.contains(id)) {
                let mut normalized = entry.clone();
                normalized["parentId"] = visible_parent(&by_id, parent, |id| hidden.contains(id))
                    .map_or(Value::Null, Value::String);
                Cow::Owned(normalized)
            } else {
                Cow::Borrowed(entry)
            }
        })
        .collect()
}

pub fn visible_memory_context_leaf_id(entries: &[Value], leaf_id: Option<&str>) -> Option<String> {
    let by_id: HashMap<_, _> = entries
        .iter()
        .filter_map(|entry| Some((entry["id"].as_str()?, entry)))
        .collect();
    visible_parent(&by_id, leaf_id?, |id| {
        by_id
            .get(id)
            .is_some_and(|entry| is_memory_context_entry(entry))
    })
}

pub fn digest_active_branch(branch: &[Value]) -> String {
    let mut digester = ActiveBranchDigester::new();
    for entry in branch {
        digester.push(entry);
    }
    digester.finish()
}

pub struct ActiveBranchDigester {
    hash: Option<Sha256>,
    started: bool,
}

impl ActiveBranchDigester {
    pub fn new() -> Self {
        Self {
            hash: Some(Sha256::new_with_prefix(b"[")),
            started: false,
        }
    }

    pub fn update(&mut self, entry: &Value) -> Result<(), String> {
        if self.hash.is_none() {
            return Err("Active branch digest is already finalized".into());
        }
        self.push(entry);
        Ok(())
    }

    pub fn digest(&mut self) -> Result<String, String> {
        self.hash
            .take()
            .map(Self::close)
            .ok_or_else(|| "Active branch digest is already finalized".into())
    }

    fn push(&mut self, entry: &Value) {
        if let Some(hash) = &mut self.hash {
            if self.started {
                hash.update(b",");
            }
            self.started = true;
            write_canonical_json(entry, |part| hash.update(part.as_bytes()));
        }
    }

    fn close(mut hash: Sha256) -> String {
        hash.update(b"]");
        hex::encode(hash.finalize())
    }

    fn finish(self) -> String {
        Self::close(
            self.hash
                .expect("private digester is not finalized before finish"),
        )
    }
}

impl Default for ActiveBranchDigester {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn locale_compare(left: &str, right: &str) -> Ordering {
    static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
        Collator::try_new(Default::default(), Default::default())
            .expect("compiled ICU collation data")
    });
    COLLATOR.compare(left, right)
}

pub fn write_canonical_json(value: &Value, mut write: impl FnMut(&str)) {
    fn visit(value: &Value, write: &mut impl FnMut(&str)) {
        match value {
            Value::Array(values) => {
                write("[");
                for (i, value) in values.iter().enumerate() {
                    if i != 0 {
                        write(",");
                    }
                    visit(value, write);
                }
                write("]");
            }
            Value::Object(object) => {
                let mut entries = object.iter().collect::<Vec<_>>();
                entries.sort_by(|(left, _), (right, _)| locale_compare(left, right));
                write("{");
                let mut key = String::new();
                for (i, (name, value)) in entries.into_iter().enumerate() {
                    if i != 0 {
                        write(",");
                    }
                    key.clear();
                    felan_json::write_string(&mut key, name);
                    write(&key);
                    write(":");
                    visit(value, write);
                }
                write("}");
            }
            _ => write(&felan_json::to_string(value)),
        }
    }
    visit(value, &mut write);
}
