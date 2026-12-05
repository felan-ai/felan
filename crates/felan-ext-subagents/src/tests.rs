mod host;
mod pending;
use super::*;
use felan_extension::{
    automation::*,
    hooks::{self, BeforeAgentStart, PromptOptions, Trigger},
    *,
};
use host::Host;
use std::{io::ErrorKind, path::Path, process::Command};

static TOOLS: LazyLock<Value> =
    LazyLock::new(|| felan_json::parse(include_str!("../tests/tools.json")).unwrap());
fn same(actual: &Value, expected: &Value, case: &Value) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected),
        "case: {case}"
    );
}
struct Empty;
#[async_trait]
impl Extension for Empty {
    fn name(&self) -> &str {
        SubagentsExtension.name()
    }
    fn service_requirements(&self) -> services::Requirements {
        SubagentsExtension.service_requirements()
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        register(init, vec![])
    }
}
async fn loaded(h: &Arc<Host>, routing: bool) -> Result<Runner> {
    let mut runner = Runner::new(|e| panic!("unexpected hook failure: {e:?}"));
    let mut binding = Binding::new(h.clone(), h.clone());
    binding.agent_dir = "agent".into();
    binding.services.set(&SESSIONS_SERVICE, h.clone())?;
    if h.c["savings"] == true {
        binding.automation.savings = Some(h.clone());
    }
    if routing && h.c["static"] != true {
        binding.automation.turn_classification = Some(h.clone());
    }
    let ext: &dyn Extension = if h.c["empty"] == true {
        &Empty
    } else {
        &SubagentsExtension
    };
    assert!(matches!(
        runner.load(ext, &[], binding).await?,
        LoadResult::Loaded
    ));
    Ok(runner)
}
fn registration(r: &Runner) -> Value {
    assert!(r.commands().is_empty() && r.shortcuts(&Default::default()).keys.is_empty());
    let hooks: Vec<_> = [
        (r.has_handlers::<hooks::SessionStart>(), "session_start"),
        (
            r.has_handlers::<hooks::SessionShutdown>(),
            "session_shutdown",
        ),
        (r.has_handlers::<BeforeAgentStart>(), "before_agent_start"),
    ]
    .into_iter()
    .filter_map(|(has, name)| has.then_some(name))
    .collect();
    let tools:Vec<_>=r.tools().values().map(|t| {let d=t.tool.declaration();let mut v=json!({"name":d.name,"label":t.tool.label(),"description":d.description,"parameters":d.parameters});if let Some(s)=&t.metadata.prompt_snippet{v["promptSnippet"]=s.clone().into();}assert!(t.metadata.prompt_guidelines.is_empty());assert!(d.constrained_sampling.is_none());v}).collect();
    let capabilities: Vec<_> = r
        .capabilities()
        .iter()
        .map(|c| json!({"id":c.id,"instructions":c.instructions}))
        .collect();
    json!({"tools":tools,"capabilities":capabilities,"hooks":hooks})
}
#[tokio::test]
async fn definitions_and_registrations() {
    let fixture = felan_json::parse(include_str!("../tests/catalog.json")).unwrap();
    for row in fixture.as_array().unwrap() {
        let c = &row["c"];
        let h = Host::new(c);
        let defs = catalog::discover(&*h, "agent").await;
        same(&json!(*h.io.lock().unwrap()), &row["io"], c);
        if let Some(e) = row["error"].as_str() {
            assert_eq!(defs.err().unwrap(), e);
            assert_eq!(loaded(&h, false).await.err().unwrap(), e);
            continue;
        }
        same(&json!(defs.unwrap()), &row["definitions"], c);
        let r = loaded(&h, false).await.unwrap();
        same(&registration(&r), &row["registration"], c);
    }
    let c = json!({"empty":true});
    let runner = loaded(&Host::new(&c), false).await.unwrap();
    same(&registration(&runner), &REGISTRATION, &c);
}
#[tokio::test]
async fn recorded_tool_calls() {
    let temp = tempfile::Builder::new()
        .prefix("felan-subagents-")
        .tempdir_in("/tmp")
        .unwrap();
    for row in TOOLS["cases"].as_array().unwrap() {
        let c = &row["c"];
        let h = Host::new(c);
        let r = loaded(&h, false).await.unwrap();
        h.models(&r, temp.path());
        if c["savings"] == true {
            same(&registration(&r)["hooks"], &row["hooks"], c);
            r.notify(
                &mut hooks::SessionStart {
                    reason: hooks::StartReason::Startup,
                    previous_session_file: None,
                },
                &h.context(),
            )
            .await;
        }
        let t = r.tools();
        let out = t[c["tool"].as_str().unwrap()]
            .tool
            .execute("call", c["args"].clone(), &h.signal, &|_| {
                panic!("unexpected update")
            })
            .await
            .unwrap();
        if c["savings"] == true {
            r.notify(
                &mut hooks::SessionShutdown {
                    reason: hooks::ShutdownReason::Quit,
                    target_session_file: None,
                },
                &h.context(),
            )
            .await;
            same(&json!(*h.saved.lock().unwrap()), &row["saved"], c);
        }
        same(&Value::Object(out), &row["result"], c);
        same(&json!(*h.calls.lock().unwrap()), &row["calls"], c);
        same(&json!(*h.logs.lock().unwrap()), &row["logs"], c);
    }
}
#[tokio::test]
async fn recorded_routing_hooks() {
    let rows = felan_json::parse(include_str!("../tests/routing.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let c = &row["c"];
        let h = Host::new(c);
        let r = loaded(&h, true).await.unwrap();
        let ctx = h.context();
        let mut hooks = vec![];
        if r.has_handlers::<BeforeAgentStart>() {
            hooks.push("before_agent_start");
        }
        assert!(
            !r.has_handlers::<hooks::SessionShutdown>() && !r.has_handlers::<hooks::SessionStart>()
        );
        same(&json!(hooks), &row["hooks"], c);
        let contribution = h.contribution.lock().unwrap().take();
        assert_eq!(
            contribution.as_ref().map(|x| x.id()),
            row["contribution"].as_str()
        );
        let request = ClassificationRequest {
            prompt: "Survey".into(),
            image_count: c["imageCount"].as_u64().unwrap_or(0) as usize,
        };
        if c["abort"] == "before" {
            h.signal.cancel();
        }
        if let Some(contribution) = contribution {
            match contribution
                .prepare(
                    &request,
                    &SessionEvidence {
                        conversation: vec![],
                        tool_activity: vec![],
                    },
                    &ctx,
                    &h.signal,
                )
                .await
            {
                Ok(prepared) => {
                    h.prepared
                        .store(prepared.is_some(), std::sync::atomic::Ordering::Relaxed);
                    assert!(row.get("error").is_none());
                    let value = prepared.map(|p| json!({"questions":p.questions,"state":p.state}));
                    assert_eq!(value.is_some(), row.get("prepared").is_some());
                    if let Some(v) = value {
                        same(&v, &row["prepared"], c);
                    }
                }
                Err(e) => assert_eq!(e, row["error"].as_str().unwrap()),
            }
        }
        let mut opts = PromptOptions::default();
        opts.sections.insert("other".into(), "Keep".into());
        let trig = if c["custom"] == true {
            Trigger::Custom {
                message: json!({"role":"custom"}),
            }
        } else {
            Trigger::User {
                prompt: request.prompt,
                images: Some(
                    (0..request.image_count)
                        .map(|_| {
                            serde_json::from_value(
                                json!({"type":"image","data":"", "mimeType":"image/png"}),
                            )
                            .unwrap()
                        })
                        .collect(),
                ),
            }
        };
        let mut e = BeforeAgentStart::new(trig, opts, Arc::new(|_| Ok(String::new())));
        assert!(r.before_agent_start(&mut e, &ctx).await.is_empty());
        assert!(row.get("reply").is_none());
        same(&json!(e.options().sections), &row["sections"], c);
        same(&json!(*h.calls.lock().unwrap()), &row["calls"], c);
        same(&json!(*h.logs.lock().unwrap()), &row["logs"], c);
    }
}
#[tokio::test]
async fn package_and_service_contract() {
    assert_eq!(SubagentsExtension.name(), "@felan-ai/ext-subagents");
    assert_eq!(env!("CARGO_PKG_LICENSE"), "MIT");
    assert!(env!("CARGO_PKG_REPOSITORY").contains("felan-ai/felan"));
    assert!(include_str!("../NOTICE").contains("7e72e509fe45a5a87c4c2e176cb711de994a8c1d"));
    assert!(include_str!("../LICENSE").contains("MIT License"));
    let requirements = SubagentsExtension.service_requirements();
    assert_eq!(requirements.required, [SESSIONS_SERVICE.key()]);
    assert!(requirements.optional.is_empty());
    assert!(SubagentsExtension.config_definition().is_none());
    let h = Host::new(&json!({}));
    let mut r = Runner::new(|_| {});
    assert!(matches!(
        r.load(&SubagentsExtension, &[], Binding::new(h.clone(), h))
            .await
            .unwrap(),
        LoadResult::MissingService(_)
    ));
    assert!(r.tools().is_empty());
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_node_oracle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    match Command::new("node")
        .arg(root.join("tests/generate.mjs"))
        .current_dir(root)
        .status()
    {
        Ok(s) => assert!(s.success(), "live oracle failed: {s}"),
        Err(e) if e.kind() == ErrorKind::NotFound => eprintln!("SKIP: Node is unavailable"),
        Err(e) => panic!("could not check TypeScript oracle: {e}"),
    };
}
