use super::{diagnostic, presentation, summary::*};
use felan_extension::hooks::*;
use serde_json::{Value, json};
fn fixture() -> Value {
    felan_json::parse(include_str!("../tests/summary.json")).unwrap()
}
fn vals(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}
fn same(a: Value, b: &Value, name: &str) {
    assert_eq!(
        felan_json::to_string(&a),
        felan_json::to_string(b),
        "{name}"
    );
}
fn event(p: &Value, branch: &Value, ops: &Value) -> SessionBeforeCompact {
    let strings = |k: &str| {
        vals(&ops[k])
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    SessionBeforeCompact {
        preparation: CompactionPreparation {
            first_kept_entry_id: p["firstKeptEntryId"].as_str().unwrap_or("").into(),
            messages_to_summarize: vals(&p["messagesToSummarize"]),
            turn_prefix_messages: vals(&p["turnPrefixMessages"]),
            is_split_turn: false,
            tokens_before: 1.,
            previous_summary: p["previousSummary"].as_str().map(str::to_owned),
            file_ops: FileOperations {
                read: strings("read"),
                written: strings("written"),
                edited: strings("edited"),
            },
            settings: CompactionSettings {
                enabled: true,
                reserve_tokens: 16384.,
                keep_recent_tokens: 20000.,
            },
        },
        branch_entries: vals(branch),
        custom_instructions: None,
        reason: CompactReason::Manual,
        will_retry: false,
        signal: Default::default(),
    }
}
#[test]
fn recorded_evidence_continuity_and_split_prefix() {
    for c in vals(&fixture()["summary"]) {
        let name = c["name"].as_str().unwrap();
        let e = event(
            &c["event"]["preparation"],
            &c["event"]["branchEntries"],
            &Value::Null,
        );
        let span = prepare_span(&e);
        same(span.snapshot(), &c["span"], name);
        let evidence = extract_evidence(&span);
        same(evidence.clone(), &c["evidence"], name);
        let prior = latest_continuity(&e.branch_entries);
        same(json!(prior), &c["prior"], name);
        let continuity = merge_continuity(prior.as_ref(), &evidence);
        same(continuity.clone(), &c["continuity"], name);
        same(json!(render_continuity(&continuity)), &c["rendered"], name);
        same(
            json!(render_prefix(
                &span,
                &evidence,
                e.preparation.turn_prefix_messages.len()
            )),
            &c["prefix"],
            name,
        );
    }
}
#[test]
fn recorded_file_lists() {
    for c in vals(&fixture()["files"]) {
        let e = event(&Value::Null, &c["entries"], &c["ops"]);
        let lists = file_lists(&e);
        same(lists.clone(), &c["lists"], "collected");
        same(
            json!(format_file_lists(&lists)),
            &c["formatted"],
            "formatted",
        );
        same(
            json!(strip_file_lists(c["markup"].as_str().unwrap())),
            &c["stripped"],
            "stripped",
        );
    }
}
#[test]
fn recorded_presentation_and_diagnostics() {
    let f = fixture();
    for c in vals(&f["presentation"]) {
        let result = match c["op"].as_str().unwrap() {
            "parse" => presentation::parse(&c["input"]),
            "entry" => presentation::for_entry(&c["input"]),
            "message" => Ok(json!(presentation::method_for_message(
                &vals(&c["entries"]),
                &c["message"]
            ))),
            _ => unreachable!(),
        };
        if let Some(e) = c["error"].as_str() {
            assert_eq!(result.unwrap_err(), e);
        } else {
            same(result.unwrap(), &c["result"], "presentation");
        }
    }
    for c in vals(&f["diagnostics"]) {
        same(diagnostic::build(&c["input"]), &c["result"], "diagnostic");
        assert_eq!(diagnostic::WARNING, c["text"]);
    }
}

#[test]
fn recorded_positive_evidence_and_untrusted_text_limit() {
    let f = fixture();
    for row in vals(&f["resolutions"]) {
        same(
            merge_resolutions(
                Some(&f["oldFailure"]),
                &f["summary"][1]["evidence"],
                &vals(&row["resolutions"]),
            ),
            &row["result"],
            "resolutions",
        );
    }
    let e = event(
        &f["summary"][2]["event"]["preparation"],
        &f["summary"][2]["event"]["branchEntries"],
        &Value::Null,
    );
    same(
        extract_limited(&prepare_span(&e), 20),
        &f["bounded"],
        "text byte bound",
    );
}
