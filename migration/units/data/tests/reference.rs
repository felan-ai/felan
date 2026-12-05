#[path = "../../reference_tests.rs"]
mod reference_tests;

use data_rs::port::*;

#[test]
fn matches_typescript_recording() {
    reference_tests::replay(include_str!("../cases.jsonl"), |name, args| match name {
        "parseTaskViewAction" => parse_task_view_action(args[0].clone()),
        "parseTaskViewRequest" => parse_task_view_request(args[0].clone()),
        _ => panic!("unknown recorded function: {name}"),
    });
}
