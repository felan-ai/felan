use serde_json::Value;
use time::{Date, OffsetDateTime, format_description::well_known::Rfc3339};

use crate::text;

pub(crate) fn read_dashboard(data: &Value, valid: impl Fn(&Value) -> bool) -> Option<Value> {
    let raw = data["dashboard"]
        .as_str()
        .filter(|s| s.len() <= 512 * 1024)?;
    let value = felan_json::parse(raw).ok()?;
    valid(&value).then_some(value)
}

pub(crate) fn bounded_text(v: &Value, max: usize) -> bool {
    v.as_str()
        .is_some_and(|s| s.len() <= max && !s.contains(char::is_control))
}

pub(crate) fn signed(v: &Value) -> bool {
    v.as_f64()
        .is_some_and(|n| n.abs() <= 9_007_199_254_740_991.0 && n.fract() == 0.0)
}
pub(crate) fn count(v: &Value) -> bool {
    signed(v) && v.as_f64().is_some_and(|n| n >= 0.0)
}
pub(crate) fn shape(v: &Value, fields: &[&str], extra: &[&str]) -> bool {
    v.as_object().is_some_and(|r| {
        fields.iter().all(|f| r.contains_key(*f))
            && r.keys()
                .all(|k| fields.contains(&k.as_str()) || extra.contains(&k.as_str()))
    })
}
pub(crate) fn list(v: &Value, valid: impl Fn(&Value) -> bool) -> bool {
    v.as_array().is_some_and(|rows| rows.iter().all(valid))
}
pub(crate) fn instant(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 24
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18, 20, 21, 22]
            .iter()
            .all(|i| b[*i].is_ascii_digit())
        && b[10] == b'T'
        && b[19] == b'.'
        && b[23] == b'Z'
        && b[17..19] != *b"60"
        && OffsetDateTime::parse(s, &Rfc3339).is_ok()
}
pub(crate) fn day(v: &Value) -> bool {
    date(text(v))
}
pub(crate) fn date(s: &str) -> bool {
    const DATE: &[time::format_description::FormatItem<'static>] =
        time::macros::format_description!("[year]-[month]-[day]");
    s.len() == 10
        && s.as_bytes().iter().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
        && Date::parse(s, DATE).is_ok()
}
