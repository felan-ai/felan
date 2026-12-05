use felan_protocol::{JsonLineDecoder, JsonValue};
#[test]
fn exceptional_frames() {
    let cases = felan_json::parse(include_str!("exceptional-frames.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let text = case["frame"].as_str().unwrap();
        let mut d = JsonLineDecoder::new();
        let out = d.push(format!("{text}\n").as_bytes());
        if let Some(err) = case.get("error") {
            let actual = out.unwrap_err();
            assert_eq!(actual.message, err["message"], "{text}");
            assert_eq!(actual.code.as_ref(), err.get("code"), "{text}");
        } else {
            assert_eq!(JsonValue::Array(out.unwrap()), case["value"], "{text}")
        }
    }
}
