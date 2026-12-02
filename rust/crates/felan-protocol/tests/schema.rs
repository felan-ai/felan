use felan_protocol::{parse_schema, to_string};
#[test]
fn overlapping_properties_and_unique_items() {
    let cases = felan_json::parse(include_str!("schema-cases.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let value = felan_json::parse(input).unwrap();
        let schema = serde_json::from_value(case["schema"].clone()).unwrap();
        let result = parse_schema(&schema, &value);
        if let Some(error) = case.get("error") {
            let actual = result.unwrap_err();
            assert_eq!(actual.message, error["message"], "{input}");
            assert_eq!(actual.code.as_ref(), error.get("code"), "{input}");
        } else {
            assert_eq!(
                to_string(&result.unwrap()),
                to_string(&case["value"]),
                "{input}"
            )
        }
    }
}
