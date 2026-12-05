use felan_compaction::{AutoCheck, AutoDecision, CompactionSettings, check_auto_compaction};
use felan_session::{Leaf, build_session_projection};
use serde_json::{Value, json};

#[test]
fn replay_pi_auto_checks() {
    let mut cases = 0;
    for line in include_str!("decisions.jsonl").lines() {
        let c = felan_json::parse(line).unwrap();
        let branch = c["entries"].as_array().unwrap();
        let projection = build_session_projection(branch, Leaf::Last);
        let check = AutoCheck {
            assistant: &serde_json::from_value(c["assistant"].clone()).unwrap(),
            entry_id: c["assistantEntryId"].as_str(),
            message_max_tokens: c["maxTokens"].as_f64().filter(|_| c["sameModel"] == true),
            context_window: c["contextWindow"].as_f64().unwrap(),
            skip_aborted: c["skipAborted"] == true,
            recovery_attempted: c["recoveryAttempted"] == true,
            agent_messages: c["messages"].as_array().unwrap_or(&projection.messages),
        };
        let settings = serde_json::from_value(c["settings"].clone()).unwrap();
        let branch = branch.iter().collect::<Vec<_>>();
        let actual = match check_auto_compaction(&check, &settings, &branch, &projection) {
            AutoDecision::None => json!({"kind":"none"}),
            AutoDecision::Compact { reason, will_retry } => {
                json!({"kind":"compact","reason":reason,"willRetry":will_retry})
            }
            AutoDecision::RecoveryFailed { event } => {
                json!({"kind":"recoveryFailed","event":event})
            }
        };
        assert_eq!(actual, c["expected"], "{}", c["id"]);
        cases += 1;
    }
    println!("{cases} automatic compaction decisions");
}

#[test]
fn replay_pi_settings() {
    let mut cases = 0;
    for line in include_str!("settings.jsonl").lines() {
        let c = felan_json::parse(line).unwrap();
        let model: Option<felan_models::ModelReference> =
            serde_json::from_value(c["model"].clone()).unwrap();
        let (result, error) =
            match CompactionSettings::resolve(&c["settings"]["compaction"], model.as_ref()) {
                Ok(s) => (json!(s), Value::Null),
                Err(message) => (Value::Null, json!({"name":"Error","message":message})),
            };
        assert_eq!(result, c["result"], "{}", c["id"]);
        assert_eq!(error, c["error"], "{}", c["id"]);
        cases += 1;
    }
    println!("{cases} compaction settings cases");
}
