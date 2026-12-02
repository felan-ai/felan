use serde_json::Value;

pub fn replay(lines: &str, call: impl Fn(&str, &[Value]) -> Result<Value, String>) {
    assert!(!lines.is_empty());
    for (index, line) in lines.lines().enumerate() {
        let case = felan_json::parse(line).expect("valid recorded JSON");
        let function = case["fn"].as_str().expect("recorded function");
        let args = case["args"].as_array().expect("recorded arguments");
        let expected = match case["error"].as_str() {
            Some(message) if case["error_type"] == "Error" => Err(message.to_owned()),
            Some(message) => Err(format!(
                "{}: {message}",
                case["error_type"].as_str().unwrap()
            )),
            None => Ok(felan_json::to_string(&case["ok"])),
        };
        let actual = call(function, args).map(|value| felan_json::to_string(&value));
        assert_eq!(actual, expected, "{function} at cases.jsonl:{}", index + 1);
    }
}
