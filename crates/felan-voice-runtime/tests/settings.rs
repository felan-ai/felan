use async_trait::async_trait;
use felan_protocol::{JsonValue as Value, VoiceModel};
use felan_voice_engine::SettingsStore;
use felan_voice_protocol::VoiceConfigValue;
use felan_voice_runtime::settings::{
    DaemonSettingsStore, apply_voice_settings_update_value, resolve_voice_settings_for,
    voice_choices, voice_language_label,
};
use felan_voice_sessions::{Attachment, SessionIo, ToolError};
use serde_json::json;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

fn cases() -> Vec<Value> {
    felan_json::parse(include_str!("cases.json")).unwrap()["cases"]
        .as_array()
        .unwrap()
        .clone()
}

fn config(input: &Value) -> Option<VoiceConfigValue> {
    input
        .get("config")
        .map(|config| serde_json::from_value(config.clone()).unwrap())
}

fn outcome<T: serde::Serialize>(result: Result<T, felan_voice_protocol::VoiceError>) -> Value {
    match result {
        Ok(value) => json!({"value":value}),
        Err(error) => json!({"error":error.0}),
    }
}

#[test]
fn recorded_settings() {
    let mut matched = 0;
    for case in cases() {
        let input = &case["input"];
        let result = match case["kind"].as_str().unwrap() {
            "settings.update" => {
                let models: Vec<VoiceModel> =
                    serde_json::from_value(input["models"].clone()).unwrap();
                outcome(apply_voice_settings_update_value(
                    config(input).as_ref(),
                    &models,
                    &input["update"],
                ))
            }
            "settings.resolve" => {
                let models =
                    serde_json::from_value::<Vec<VoiceModel>>(input["models"].clone()).unwrap();
                outcome(resolve_voice_settings_for(
                    config(input).as_ref(),
                    &models,
                    input["platform"].as_str().unwrap(),
                ))
            }
            "settings.choices" => {
                let models =
                    serde_json::from_value::<Vec<VoiceModel>>(input["models"].clone()).unwrap();
                json!({"value":voice_choices(&models)})
            }
            "settings.language" => match voice_language_label(input["id"].as_str()) {
                Some(label) => json!({"value":label}),
                None => json!({"undefined":true}),
            },
            _ => continue,
        };
        assert_eq!(result, case["expected"], "{}", case["name"]);
        matched += 1;
    }
    assert_eq!(matched, 58);
}

struct Step {
    op: &'static str,
    params: Value,
    reply: Result<Arc<Value>, ToolError>,
}

#[derive(Default)]
struct ScriptIo(Mutex<VecDeque<Step>>);

impl ScriptIo {
    fn new(steps: Vec<Step>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(steps.into())))
    }
    fn finished(&self) {
        assert!(self.0.lock().unwrap().is_empty());
    }
}

#[async_trait]
impl SessionIo for ScriptIo {
    async fn request(
        &self,
        op: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Arc<Value>, ToolError> {
        assert_eq!(session, None);
        let step = self.0.lock().unwrap().pop_front().unwrap();
        assert_eq!(op, step.op);
        assert_eq!(params, step.params);
        step.reply
    }
    async fn attach(&self, _: &str) -> Result<Arc<Value>, ToolError> {
        panic!("unexpected attach")
    }
    async fn detach(&self, _: &str) -> Result<Arc<Value>, ToolError> {
        panic!("unexpected detach")
    }
    fn snapshot(&self, _: &str) -> Option<Attachment> {
        panic!("unexpected snapshot")
    }
}

fn accepted(op: &'static str, params: Value, result: Value) -> Step {
    Step {
        op,
        params,
        reply: Ok(Arc::new(json!({"outcome":"accepted","result":result}))),
    }
}

fn get_config(voice: Option<Value>) -> Step {
    accepted(
        "config.get",
        json!({"scope":"global"}),
        match voice {
            Some(voice) => json!({"values":{"voice":voice}}),
            None => json!({"values":{}}),
        },
    )
}

#[tokio::test]
async fn load_saved_settings_does_not_query_catalog() {
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let case = cases()
        .into_iter()
        .find(|case| case["name"] == format!("{platform}-saved-unavailable"))
        .unwrap();
    let io = ScriptIo::new(vec![get_config(Some(case["input"]["config"].clone()))]);
    let store = DaemonSettingsStore::new(io.clone());
    assert_eq!(
        json!({"value":store.load().await.unwrap().unwrap()}),
        case["expected"]
    );
    io.finished();
}

#[tokio::test]
async fn load_unpinned_settings_uses_first_available_model() {
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let case = cases()
        .into_iter()
        .find(|case| case["name"] == format!("{platform}-fallback-with-options"))
        .unwrap();
    let io = ScriptIo::new(vec![
        get_config(Some(case["input"]["config"].clone())),
        accepted(
            "host.voice.models",
            json!({}),
            json!({"models":case["input"]["models"]}),
        ),
    ]);
    let store = DaemonSettingsStore::new(io.clone());
    assert_eq!(
        json!({"value":store.load().await.unwrap().unwrap()}),
        case["expected"]
    );
    io.finished();
}

#[tokio::test]
async fn save_replaces_global_voice_with_merged_settings() {
    let case = cases()
        .into_iter()
        .find(|case| case["name"] == "partial-language")
        .unwrap();
    let io = ScriptIo::new(vec![
        get_config(Some(case["input"]["config"].clone())),
        accepted(
            "host.voice.models",
            json!({}),
            json!({"models":case["input"]["models"]}),
        ),
        accepted(
            "config.set",
            json!({"scope":"global","values":{"voice":case["expected"]["value"]}}),
            json!({}),
        ),
    ]);
    DaemonSettingsStore::new(io.clone())
        .save(serde_json::from_value(case["input"]["update"].clone()).unwrap())
        .await
        .unwrap();
    io.finished();
}

#[tokio::test]
async fn choices_reads_catalog_without_config() {
    let case = cases()
        .into_iter()
        .find(|case| case["kind"] == "settings.choices")
        .unwrap();
    let io = ScriptIo::new(vec![accepted(
        "host.voice.models",
        json!({}),
        json!({"models":case["input"]["models"]}),
    )]);
    let choices = DaemonSettingsStore::new(io.clone())
        .choices()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(json!({"value":choices}), case["expected"]);
    io.finished();
}

#[tokio::test]
async fn rejected_config_preserves_full_daemon_error() {
    let message = "denied ".repeat(80);
    let io = ScriptIo::new(vec![Step {
        op: "config.get",
        params: json!({"scope":"global"}),
        reply: Ok(Arc::new(
            json!({"outcome":"rejected","error":{"message":message}}),
        )),
    }]);
    assert_eq!(
        DaemonSettingsStore::new(io.clone())
            .load()
            .await
            .unwrap_err()
            .0,
        message
    );
    io.finished();
}

#[tokio::test]
async fn invalid_saved_config_and_invalid_catalog_fail_at_boundary() {
    let io = ScriptIo::new(vec![get_config(Some(
        json!({"model":"openai/live","language":"xx"}),
    ))]);
    assert!(DaemonSettingsStore::new(io.clone()).load().await.is_err());
    io.finished();
    let io = ScriptIo::new(vec![
        get_config(None),
        accepted(
            "host.voice.models",
            json!({}),
            json!({"models":[{"provider":"openai"}]}),
        ),
    ]);
    assert!(DaemonSettingsStore::new(io.clone()).load().await.is_err());
    io.finished();
}

#[tokio::test]
async fn invalid_update_does_not_write_config() {
    let case = cases()
        .into_iter()
        .find(|case| case["name"] == "unknown-model")
        .unwrap();
    let io = ScriptIo::new(vec![
        get_config(None),
        accepted(
            "host.voice.models",
            json!({}),
            json!({"models":case["input"]["models"]}),
        ),
    ]);
    let result = DaemonSettingsStore::new(io.clone())
        .save(serde_json::from_value(case["input"]["update"].clone()).unwrap())
        .await;
    assert_eq!(outcome(result), case["expected"]);
    io.finished();
}

#[tokio::test]
async fn raw_language_errors_read_catalog_before_rejection_without_writing() {
    let cases: Vec<_> = cases()
        .into_iter()
        .filter(|case| {
            case["kind"] == "settings.update" && case["input"]["update"]["language"] == "xx"
        })
        .collect();
    assert_eq!(cases.len(), 6);
    for case in cases {
        let input = &case["input"];
        let io = ScriptIo::new(vec![
            get_config(input.get("config").cloned()),
            accepted(
                "host.voice.models",
                json!({}),
                json!({"models":input["models"]}),
            ),
        ]);
        let result = DaemonSettingsStore::new(io.clone())
            .save_value(&input["update"])
            .await;
        assert_eq!(outcome(result), case["expected"], "{}", case["name"]);
        io.finished();
    }
}
