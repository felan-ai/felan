pub use felan_json::order_keys;
use serde::Serialize;
use serde_json::{Map, Value};

fn index(k: &str) -> Option<u32> {
    let b = k.as_bytes();
    if !matches!(b.first(), Some(b'0'..=b'9')) || b.len() > 10 || b.len() > 1 && b[0] == b'0' {
        return None;
    }
    k.parse::<u32>().ok().filter(|n| *n != u32::MAX)
}
fn keys_ordered(o: &Map<String, Value>) -> bool {
    let mut previous = None;
    let mut named = false;
    for key in o.keys() {
        if let Some(i) = index(key) {
            if named || previous.is_some_and(|p| p >= i) {
                return false;
            }
            previous = Some(i)
        } else {
            named = true
        }
    }
    true
}
pub(super) fn visit_fields<E>(
    o: &Map<String, Value>,
    mut f: impl FnMut(&String, &Value) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    if keys_ordered(o) {
        for (k, v) in o {
            f(k, v)?
        }
    } else {
        let mut fields: Vec<_> = o.iter().collect();
        fields.sort_by_key(|(k, _)| index(k).unwrap_or(u32::MAX));
        for (k, v) in fields {
            f(k, v)?
        }
    }
    Ok(())
}
fn ordered(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().all(ordered),
        Value::Object(o) => keys_ordered(o) && o.values().all(ordered),
        _ => true,
    }
}
pub fn to_string(v: &Value) -> String {
    if ordered(v) {
        felan_json::to_string(v)
    } else {
        let mut v = v.clone();
        order_keys(&mut v);
        felan_json::to_string(&v)
    }
}
pub fn serialize<T: Serialize>(v: &T) -> serde_json::Result<String> {
    let mut v = serde_json::to_value(v)?;
    order_keys(&mut v);
    Ok(felan_json::to_string(&v))
}
