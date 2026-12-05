use felan_client::reducer::{RecoveryCause, SessionAction, SessionState};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn signature(state: &SessionState) -> String {
    let data = json!([
        state.session,
        state.snapshot_bytes,
        state.status,
        state.buffered,
        state.buffered_bytes,
        state.buffer_generation,
        state.discarded_revision,
        state.recovery_attempts,
        state.recovered_streams,
        state.snapshot,
        state.recovery_cause,
    ]);
    Sha256::digest(felan_json::to_string(&data).as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn action(mut value: Value) -> SessionAction {
    if let Some(fill) = value["fill"].take().as_array() {
        for entry in fill {
            let mut text = entry["char"]
                .as_str()
                .unwrap()
                .repeat(entry["count"].as_u64().unwrap() as usize);
            text.push_str(entry["suffix"].as_str().unwrap_or_default());
            if entry["field"] == "title" {
                value["snapshot"]["title"] = Value::String(text);
            } else {
                value["snapshot"]["activeStreams"][entry["field"].as_u64().unwrap() as usize]["text"] =
                    Value::String(text);
            }
        }
    }
    match value["type"].as_str().unwrap() {
        "snapshot" => SessionAction::Snapshot {
            snapshot: value["snapshot"].take(),
            buffer_generation: value["bufferGeneration"].as_u64().unwrap_or_default(),
        },
        "update" => SessionAction::Update(value["update"].take()),
        "recovery_started" => SessionAction::RecoveryStarted,
        "disconnected" => SessionAction::Disconnected,
        "resync" => SessionAction::Resync {
            cause: RecoveryCause::InvalidUpdate,
            discarded_revision: value["discardedRevision"].as_u64(),
        },
        other => panic!("Unknown action {other}"),
    }
}

#[test]
fn recorded_reducer_states_match_byte_for_byte() {
    let mut cases = 0;
    let mut steps = 0;
    let mut failures = Vec::new();
    for line in include_str!("../recordings/reducer.jsonl").lines() {
        let mut case = felan_json::parse(line).unwrap();
        let mut state = SessionState::new(case["session"].as_str().unwrap());
        let actions = std::mem::take(case["actions"].as_array_mut().unwrap());
        let expected = case["hashes"].as_array().unwrap();
        assert_eq!(actions.len(), expected.len());
        for (index, (step, want)) in actions.into_iter().zip(expected).enumerate() {
            let description = format!("{} {}", step["type"], step["update"]["change"]["type"]);
            let actual = match state.reduce(action(step)) {
                Ok(()) => signature(&state),
                Err(error) => format!("error: {error}"),
            };
            if actual != *want {
                failures.push(format!("{} step {index} {description}: expected {want}, got {actual}; status {:?}, bytes {}, revision {}", case["name"], state.status, state.snapshot_bytes, state.snapshot.as_ref().map_or(&Value::Null, |v| &v["revision"])));
                break;
            }
            steps += 1;
        }
        cases += 1;
    }
    assert!(
        failures.is_empty(),
        "{}\n{} of {cases} cases match.",
        failures.join("\n"),
        cases - failures.len()
    );
    eprintln!("{cases} reducer cases and {steps} reducer steps match.");
}
