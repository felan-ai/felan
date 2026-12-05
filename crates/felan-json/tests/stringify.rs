use serde_json::Value;

#[test]
fn matches_javascript_for_every_fixture() {
    let fixtures = include_str!("fixtures/stringify.jsonl");
    let mut checked = 0;
    for line in fixtures.lines() {
        let case: Value = serde_json::from_str(line).expect("fixture line is JSON");
        let source = case["source"].as_str().expect("source");
        let value = felan_json::parse(source).expect("source parses");
        assert_eq!(
            felan_json::to_string(&value),
            case["compact"].as_str().expect("compact"),
            "compact form of {source}"
        );
        assert_eq!(
            felan_json::to_string_pretty(&value),
            case["pretty"].as_str().expect("pretty"),
            "pretty form of {source}"
        );
        assert_eq!(
            felan_json::encoded_len(&value),
            case["compact"].as_str().expect("compact").len(),
            "UTF-8 length of {source}"
        );
        checked += 1;
    }
    assert_eq!(checked, 37);
}

#[test]
fn rejects_numbers_outside_the_double_range() {
    assert!(felan_json::parse("1e400").is_err());
}

#[test]
fn orders_keys_built_in_rust() {
    let mut value =
        serde_json::json!({ "b": 1, "10": 2, "9": 3, "01": 4, "4294967295": 5, "4294967294": 6 });
    felan_json::order_keys(&mut value);
    assert_eq!(
        felan_json::to_string(&value),
        r#"{"9":3,"10":2,"4294967294":6,"b":1,"01":4,"4294967295":5}"#
    );
}

#[test]
fn serializes_struct_fields_in_declaration_order() {
    #[derive(serde::Serialize)]
    struct Frame {
        v: u8,
        id: &'static str,
        ratio: f64,
    }
    let text = felan_json::serialize(&Frame {
        v: 1,
        id: "a",
        ratio: 2.0,
    })
    .expect("serializes");
    assert_eq!(text, r#"{"v":1,"id":"a","ratio":2}"#);
}
