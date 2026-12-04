mod comparison;

use felan_json::parse;
use serde_json::Value;

pub fn string(value: &Value) -> &str {
    value.as_str().unwrap()
}
pub fn unsigned(value: &Value) -> usize {
    value.as_u64().unwrap() as usize
}
pub fn number(value: &Value) -> f64 {
    value.as_f64().unwrap()
}
pub fn boolean(value: &Value) -> bool {
    value.as_bool().unwrap_or(false)
}

pub fn replay(
    name: &str,
    recording: &str,
    differences: &str,
    mut run: impl FnMut(&str, &Value) -> Value,
) {
    let mut comparison = comparison::Comparison::new(name, differences);
    for (i, row) in recording.lines().enumerate() {
        let row = parse(row).unwrap();
        let operation = string(&row[0]);
        let id = (i + 1).to_string();
        comparison.check(&id, operation, &run(operation, &row[1]), &row[2]);
    }
    comparison.finish();
}
