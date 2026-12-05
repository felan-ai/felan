use super::*;
use async_trait::async_trait;
use felan_agent::CancellationToken;
use felan_extension::hooks::{CompactionPreparation, CompactionSettings};
use felan_runtime::{ClassifierEvaluation, Error};
use std::sync::Mutex;

struct FakeClassifier<'a> {
    input: &'a Value,
    calls: Mutex<Vec<Value>>,
    signal: CancellationToken,
}

#[async_trait]
impl Classifier for FakeClassifier<'_> {
    async fn classify(
        &self,
        state: &Value,
        questions: &ClassifierQuestions,
        signal: Option<&CancellationToken>,
    ) -> felan_runtime::Result<ClassifierEvaluation> {
        assert!(signal.is_some_and(|s| !s.is_cancelled()));
        self.calls
            .lock()
            .unwrap()
            .push(json!({"state":state,"questions":questions,"signal":true}));
        if self.input["abort"] == true {
            signal.unwrap().cancel();
            assert!(self.signal.is_cancelled());
        }
        if let Some(error) = self.input["error"].as_str() {
            return Err(Error::message(error));
        }
        Ok(serde_json::from_value(self.input["evaluation"].clone()).unwrap())
    }
}

#[tokio::test]
async fn pruning_matches_typescript() {
    let records = felan_json::parse(include_str!("../prune_cases.json")).unwrap();
    for case in records.as_array().unwrap() {
        let context = &case["context"];
        let event = SessionBeforeCompact {
            preparation: CompactionPreparation {
                first_kept_entry_id: "kept".into(),
                messages_to_summarize: Vec::new(),
                turn_prefix_messages: Vec::new(),
                is_split_turn: false,
                tokens_before: 100.,
                previous_summary: context["previousSummary"].as_str().map(str::to_owned),
                file_ops: Default::default(),
                settings: CompactionSettings {
                    enabled: true,
                    reserve_tokens: 0.,
                    keep_recent_tokens: 0.,
                },
            },
            branch_entries: Vec::new(),
            custom_instructions: context["customInstructions"].as_str().map(str::to_owned),
            reason: serde_json::from_value(context["trigger"].clone()).unwrap(),
            will_retry: false,
            signal: CancellationToken::new(),
        };
        let classifier = FakeClassifier {
            input: case,
            calls: Mutex::default(),
            signal: event.signal.clone(),
        };
        let replay = prune(&case["evidence"], &case["span"], &classifier, &event).await;
        let name = &case["name"];
        if let Some(error) = case["expectedError"].as_str() {
            assert_eq!(replay.unwrap_err(), error, "{name}");
        } else {
            assert_eq!(
                felan_json::to_string(&replay.unwrap()),
                felan_json::to_string(&case["expected"]),
                "{name}"
            );
        }
        assert_eq!(
            felan_json::to_string(&json!(classifier.calls.into_inner().unwrap())),
            felan_json::to_string(&case["requests"]),
            "{name}"
        );
    }
}
