use felan_json::{parse, to_string};
use felan_models::{Context, Model, build_request};
use felan_tools::definitions;
use serde_json::{Value, json};
fn model(options: &Value) -> Model {
    let mut model = json!({"id":"script","name":"script","api":"openai-completions","provider":"script","baseUrl":"http://localhost/v1","reasoning":false,"input":["text"],"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":16000,"maxTokens":1000});
    if let Some(obj) = options.as_object() {
        for (k, v) in obj {
            model[k] = v.clone();
        }
    }
    serde_json::from_value(model).unwrap()
}
fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn provider_definitions_match_s01() {
    let input = repository_text("migration/session-cases/reference/s01/provider-requests.jsonl");
    let declarations: Vec<_> = definitions()
        .iter()
        .map(|d| d.declaration.clone())
        .collect();
    let request = build_request(
        &model(&Value::Null),
        &Context {
            tools: Some(declarations),
            ..Default::default()
        },
        &Default::default(),
    )
    .unwrap();
    let names = ["read", "edit", "write", "grep", "find", "ls"];
    for line in input.lines() {
        let row = parse(line).unwrap();
        let body = parse(row["body"].as_str().unwrap()).unwrap();
        let tools = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| names.contains(&d["function"]["name"].as_str().unwrap()))
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(tools.len(), names.len());
        assert_eq!(
            to_string(&request["tools"]),
            to_string(&Value::Array(tools))
        );
    }
}
#[cfg(unix)]
mod replay {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use felan_runtime::{CancellationToken, HostAgentRuntime, HostAgentRuntimeOptions};
    use felan_tools::create_runtime_coding_tools_with_model;
    use std::{fs, os::unix::fs::symlink, path::Path, sync::Arc};
    async fn run_step(rt: Arc<HostAgentRuntime>, step: &Value, cwd: &Path, tmp: &Path) -> Value {
        let options = step.get(2).unwrap_or(&Value::Null);
        let tools = create_runtime_coding_tools_with_model(
            rt,
            options.get("model").map(|m| Arc::new(model(m))),
        );
        let t = tools
            .iter()
            .find(|t| t.label() == step[0].as_str().unwrap())
            .unwrap();
        let prepared = t.prepare_arguments(step[1].clone()).unwrap();
        let args = parse(&to_string(&prepared).replace("$ROOT", cwd.to_str().unwrap())).unwrap();
        let signal = CancellationToken::new();
        if options["aborted"] == true {
            signal.cancel();
        }
        match t
            .execute("id", args, &signal, &|_| panic!("unexpected update"))
            .await
        {
            Ok(result) => json!({"prepared":prepared,"result":result}),
            Err(e) => {
                json!({"prepared":prepared,"error":e.replace(cwd.to_str().unwrap(),"$ROOT").replace(tmp.to_str().unwrap(),"$TMP")})
            }
        }
    }
    #[tokio::test]
    async fn pi_fixture_matrix() {
        let suite = parse(include_str!("oracle.json")).unwrap();
        let mut failures = Vec::new();
        for (i, case) in suite["cases"].as_array().unwrap().iter().enumerate() {
            let tmp = tempfile::tempdir_in("/tmp").unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let cwd = root.join("workspace");
            let session = root.join("session");
            let agent = root.join("agent");
            for p in [&session, &agent, &cwd.join("empty-dir")] {
                fs::create_dir_all(p).unwrap();
            }
            for f in suite["tree"].as_array().unwrap() {
                let path = cwd.join(f["path"].as_str().unwrap());
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                let bytes = if let Some(s) = f["text"].as_str() {
                    s.repeat(f["repeat"].as_u64().unwrap() as usize)
                        .into_bytes()
                } else {
                    STANDARD.decode(f["base64"].as_str().unwrap()).unwrap()
                };
                fs::write(path, bytes).unwrap();
            }
            symlink("notes", cwd.join("alias")).unwrap();
            symlink("loop", cwd.join("loop")).unwrap();
            if let Some(n) = case["longNames"].as_u64().filter(|n| *n != 0) {
                let names = cwd.join("longnames");
                fs::create_dir(&names).unwrap();
                for i in 0..n {
                    fs::write(names.join(format!("{i:03}{}", "x".repeat(232))), []).unwrap();
                }
            }
            let rt = Arc::new(
                HostAgentRuntime::new(&cwd, HostAgentRuntimeOptions::new(session, agent)).unwrap(),
            );
            let mut outcomes = Vec::new();
            let steps = case["steps"].as_array().unwrap();
            let calls = steps.iter().map(|s| run_step(rt.clone(), s, &cwd, &root));
            if case["concurrent"] == true {
                outcomes = futures::future::join_all(calls).await;
            } else {
                for call in calls {
                    outcomes.push(call.await);
                }
            }
            let actual = to_string(&Value::Array(outcomes));
            let expected = to_string(&case["outputs"]);
            if expected != actual {
                let pos = expected
                    .bytes()
                    .zip(actual.bytes())
                    .take_while(|(a, b)| a == b)
                    .count();
                let sample = |s: &str| {
                    String::from_utf8_lossy(
                        &s.as_bytes()[pos.saturating_sub(30)..s.len().min(pos + 160)],
                    )
                    .into_owned()
                };
                failures.push(format!(
                    "case {i} {steps:?} differs at byte {pos}:\nexpected: {}\n  actual: {}",
                    sample(&expected),
                    sample(&actual)
                ));
            }
            for (name, expected) in case["after"].as_object().unwrap() {
                let actual = fs::read(cwd.join(name))
                    .map(|b| STANDARD.encode(b))
                    .unwrap_or_default();
                if expected != &actual {
                    failures.push(format!("case {i}: bytes of {name} differ"));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
