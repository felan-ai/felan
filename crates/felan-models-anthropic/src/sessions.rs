use felan_models::Model;
use indexmap::{IndexMap, IndexSet};
use serde_json::{Value, json};
use std::sync::Mutex;

const MAX_ENTRIES: usize = 10_000;

#[derive(Clone, PartialEq)]
struct Cursor {
    count: usize,
    fingerprint: (u32, u32),
    reply_id: String,
}
#[derive(Default)]
pub(crate) struct Sessions {
    threads: Mutex<IndexMap<String, Option<Cursor>>>,
    strict: Mutex<IndexSet<String>>,
}
fn normalize(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(normalize),
        Value::Object(map) => {
            map.shift_remove("cache_control");
            for (key, value) in map {
                if key == "content" && value.is_string() {
                    *value = json!([{"type":"text","text":value.take()}]);
                } else {
                    normalize(value);
                }
            }
        }
        _ => {}
    }
}
fn fingerprint<'a>(
    model: &Model,
    params: &Value,
    messages: impl Iterator<Item = &'a Value>,
) -> (u32, u32) {
    let mut keys = vec![json!(model.provider), json!(model.base_url)];
    keys.extend(
        [
            "model",
            "system",
            "tools",
            "thinking",
            "output_config",
            "tool_choice",
            "betas",
            "fallbacks",
        ]
        .map(|key| params[key].clone()),
    );
    let (mut h1, mut h2) = (0xdeadbeef_u32, 0x41c6ce57_u32);
    let mut add = |s: &str| {
        for ch in s.encode_utf16() {
            h1 = (h1 ^ u32::from(ch)).wrapping_mul(2654435761);
            h2 = (h2 ^ u32::from(ch)).wrapping_mul(1597334677);
        }
    };
    add(&felan_json::to_string(&Value::Array(keys)));
    add("[");
    for (i, msg) in messages.enumerate() {
        if i != 0 {
            add(",");
        }
        let mut msg = msg.clone();
        normalize(&mut msg);
        add(&felan_json::to_string(&msg));
    }
    add("]");
    (h1, h2)
}
impl Sessions {
    pub(crate) fn clear(&self, id: Option<&str>) {
        let mut threads = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut strict = self
            .strict
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(id) = id.filter(|s| !s.is_empty()) {
            threads.shift_remove(id);
            strict.shift_remove(id);
        } else {
            threads.clear();
            strict.clear();
        }
    }
    pub(crate) fn strict_exceeded(&self, id: Option<&str>) -> bool {
        id.is_some_and(|id| {
            self.strict
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains(id)
        })
    }
    pub(crate) fn mark_strict(&self, id: Option<&str>) {
        if let Some(id) = id {
            let mut set = self
                .strict
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            set.insert(id.into());
            if set.len() > MAX_ENTRIES {
                set.shift_remove_index(0);
            }
        }
    }
    fn set(&self, id: &str, value: Option<Cursor>) {
        let mut threads = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        threads.shift_remove(id);
        threads.insert(id.into(), value);
        if threads.len() > MAX_ENTRIES {
            threads.shift_remove_index(0);
        }
    }
    pub(crate) fn disable_threads(&self, id: &str) {
        self.set(id, None);
    }
    pub(crate) fn prepare(&self, model: &Model, id: &str, params: &Value) -> Option<Value> {
        let get = || {
            self.threads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let cursor = get().get(id).cloned();
        if cursor == Some(None) {
            return None;
        }
        if let Some(Some(ref cursor)) = cursor
            && let Some(msgs) = params["messages"].as_array()
            && msgs.len() > cursor.count
            && fingerprint(model, params, msgs[..cursor.count].iter()) == cursor.fingerprint
        {
            let mut threads = get();
            if threads.get(id).and_then(Option::as_ref) == Some(cursor) {
                threads.shift_remove(id);
                drop(threads);
                let mut body = json!({});
                for (key, v) in params.as_object().into_iter().flatten() {
                    match key.as_str() {
                        "system" | "tools" => {}
                        "messages" => body[key] = json!(&msgs[cursor.count..]),
                        _ => body[key] = v.clone(),
                    };
                }
                body["thread"] = json!({"type":"continue","previous_message_id":cursor.reply_id});
                return Some(body);
            }
        }
        Some(Self::create_thread(params))
    }
    pub(crate) fn create_thread(params: &Value) -> Value {
        let mut body = params.clone();
        body["thread"] = json!({"type":"create"});
        body
    }
    pub(crate) fn record(
        &self,
        model: &Model,
        id: &str,
        params: &Value,
        reply_id: &str,
        reply: &[Value],
    ) {
        if let Some(msgs) = params["messages"].as_array() {
            self.set(
                id,
                Some(Cursor {
                    count: msgs.len() + reply.len(),
                    fingerprint: fingerprint(model, params, msgs.iter().chain(reply)),
                    reply_id: reply_id.into(),
                }),
            );
        }
    }
}
