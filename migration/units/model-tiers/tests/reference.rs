#[path = "../../reference_tests.rs"]
mod reference_tests;

use model_tiers_rs::port::*;

#[test]
fn matches_typescript_recording() {
    reference_tests::replay(include_str!("../cases.jsonl"), |name, args| match name {
        "parseModelReference" => parse_model_reference(args[0].clone())
            .map(|v| v.unwrap_or_else(model_tiers_rs::js::undefined)),
        "formatModelReference" => format_model_reference(args[0].clone()),
        "getModelFamily" => get_model_family(args[0].clone()),
        _ => panic!("unknown recorded function: {name}"),
    });
}
