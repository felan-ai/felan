use std::{fmt, fs, io::ErrorKind, path::Path, process::Command};

use felan_catalog::{
    builtin_catalog,
    host::{
        FELAN_DEFAULT_MODEL_PER_PROVIDER, FileModelsStore, InitialModelOptions, ModelsCache,
        ModelsView, ScopedModel, felan_default_model, select_initial_model,
        select_local_classifier_model,
    },
};
use felan_models::{Model, ModelReference};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn node(mode: &str) -> Option<Value> {
    let dir = isolated_dir();
    let agent = dir.path().join("agent");
    fs::create_dir(&agent).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/host.mjs");
    let mut command = Command::new("node");
    command
        .arg(script)
        .arg(mode)
        .arg(&agent)
        .current_dir(dir.path())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir.path())
        .env("USERPROFILE", dir.path())
        .env("TMPDIR", dir.path())
        .env("TMP", dir.path())
        .env("TEMP", dir.path())
        .env("FELAN_AGENT_DIR", &agent)
        .env("PI_CODING_AGENT_DIR", &agent)
        .env("PI_OFFLINE", "1");
    if let Some(root) = std::env::var_os("SYSTEMROOT") {
        command.env("SYSTEMROOT", root);
    }
    let output = match command.output() {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("Skipping {mode} host parity: node is missing.");
            return None;
        }
        output => output.unwrap(),
    };
    if output.status.code() == Some(77) {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        return None;
    }
    assert!(
        output.status.success(),
        "{mode}: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    Some(felan_json::parse(std::str::from_utf8(&output.stdout).unwrap()).unwrap())
}

fn isolated_dir() -> tempfile::TempDir {
    let root = if cfg!(windows) {
        std::env::temp_dir()
    } else {
        "/tmp".into()
    };
    tempfile::tempdir_in(root).unwrap()
}

fn outcome(result: Result<impl Serialize, impl fmt::Display>) -> Value {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error.to_string() }),
    }
}

fn model_ref(model: &Model) -> ModelReference {
    ModelReference {
        provider: model.provider.clone(),
        id: model.id.clone(),
    }
}

fn compare(actual: &Value, expected: &Value) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected)
    );
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn scoped_and_host_discovery_and_resolution_match_original() {
    let Some(oracle) = node("listing") else {
        return;
    };
    let text = Vec::<Model>::deserialize(&oracle["text"]).unwrap();
    let images = oracle["images"].as_array().unwrap();
    let allowed = Vec::<ModelReference>::deserialize(&oracle["scope"]).unwrap();
    let scope = ModelsView::new(Some(&allowed));
    let host = ModelsView::new(None);
    let providers = oracle["providers"].as_array().unwrap();
    let cases = oracle["cases"].as_array().unwrap();
    for (provider, expected) in providers.iter().zip(cases) {
        let provider = provider.as_str();
        let actual = json!({
            "scopedText": outcome(scope.list_text(&text, provider)),
            "scopedImages": outcome(scope.list_images(images, provider)),
            "hostText": outcome(host.list_text(&text, provider)),
            "hostImages": outcome(host.list_images(images, provider)),
        });
        compare(&actual, expected);
    }
    let refs = Vec::<ModelReference>::deserialize(&oracle["references"]).unwrap();
    for (reference, expected) in refs.iter().zip(oracle["resolved"].as_array().unwrap()) {
        let actual = json!({
            "text": outcome(scope.resolve_text(&text, reference).map(model_ref)),
            "image": outcome(scope.resolve_image(images, reference)
                .map(|model| ModelReference::deserialize(model).unwrap())),
        });
        compare(&actual, expected);
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn initial_model_and_classifier_defaults_match_original() {
    let Some(oracle) = node("defaults") else {
        return;
    };
    compare(
        &json!(FELAN_DEFAULT_MODEL_PER_PROVIDER),
        &oracle["defaults"],
    );
    let text = Vec::<Model>::deserialize(&oracle["text"]).unwrap();
    for (options, expected) in oracle["options"]
        .as_array()
        .unwrap()
        .iter()
        .zip(oracle["answers"].as_array().unwrap())
    {
        let scoped = options["scopedModels"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|scoped| {
                let model = text
                    .iter()
                    .find(|model| {
                        scoped["model"]["provider"] == model.provider
                            && scoped["model"]["id"] == model.id
                    })
                    .unwrap();
                ScopedModel {
                    model,
                    thinking_level: scoped["thinkingLevel"].as_str(),
                }
            })
            .collect::<Vec<_>>();
        let default_model = options["defaultProvider"]
            .as_str()
            .zip(options["defaultModelId"].as_str())
            .map(|(provider, id)| ModelReference {
                provider: provider.into(),
                id: id.into(),
            });
        let levels = Option::deserialize(&options["modelThinkingLevels"]).unwrap();
        let available = options["available"].as_array().map_or_else(
            || text.iter().take(3).collect(),
            |indices| indices.iter().map(|i| &text[index(i)]).collect::<Vec<_>>(),
        );
        let selected = select_initial_model(
            InitialModelOptions {
                scoped_models: &scoped,
                is_continuing: options["isContinuing"] == true,
                default_model: default_model.as_ref(),
                default_thinking_level: options["defaultThinkingLevel"].as_str(),
                model_thinking_levels: levels.as_ref(),
                available_models: &available,
            },
            |reference| {
                text.iter()
                    .find(|m| m.provider == reference.provider && m.id == reference.id)
            },
            |_| options["configuredAuth"] != false,
        );
        compare(
            &json!({"model": selected.model.map(model_ref), "thinkingLevel": selected.thinking_level}),
            expected,
        );
    }

    let classifiers = oracle["classifiers"].as_array().unwrap();
    for (case, expected) in oracle["classifierCases"]
        .as_array()
        .unwrap()
        .iter()
        .zip(oracle["classifierAnswers"].as_array().unwrap())
    {
        let available = case["indices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| &classifiers[index(i)]);
        let selected =
            select_local_classifier_model(available, case["configured"].as_str().unwrap());
        let model = selected
            .model
            .map(|m| ModelReference::deserialize(m).unwrap());
        compare(
            &json!({"model": model, "warnings": selected.warnings}),
            expected,
        );
    }
}

fn index(value: &Value) -> usize {
    usize::try_from(value.as_u64().unwrap()).unwrap()
}

#[test]
fn felan_defaults_cover_builtin_chat_providers() {
    for model in builtin_catalog().models() {
        assert!(
            felan_default_model(&model.provider).is_some(),
            "{}",
            model.provider
        );
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn memory_and_file_models_store_match_original() {
    let Some(oracle) = node("cache") else { return };
    let dir = isolated_dir();
    let path = dir.path().join("agent/models-store.json");
    let file = FileModelsStore::new(&path);
    assert_eq!(json!(file.read("absent").unwrap()), oracle["missing"]);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        oracle["created"].as_str().unwrap()
    );
    fs::write(&path, oracle["seed"].as_str().unwrap()).unwrap();
    compare(&json!(file.read("fake-a").unwrap()), &oracle["fromBom"]);
    let other_instance = FileModelsStore::new(&path);
    file.write("2", oracle["one"].clone()).unwrap();
    other_instance.write("12", oracle["two"].clone()).unwrap();
    file.delete("fake-a").unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        oracle["after"].as_str().unwrap()
    );
    assert!(other_instance.read("fake-a").unwrap().is_none());

    let mut memory = ModelsCache::default();
    memory.write("2", oracle["one"].clone());
    memory.write("12", oracle["two"].clone());
    memory.delete("fake-a");
    compare(
        &json!([memory.get("2"), memory.get("12"), memory.get("fake-a")]),
        &oracle["memoryResults"],
    );
}
