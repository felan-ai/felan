#![cfg(unix)]
use felan_agent::{AgentHooks, Clock};
use felan_engine::{AgentSession, SessionOptions};
use felan_extension::{ExtensionTool, ToolExposure, ToolMetadata, hooks as h};
use felan_models::ModelRegistry;
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use felan_session::Transcript;
use futures::FutureExt;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

struct Fixed;
impl Clock for Fixed {
    fn timestamp(&self) -> i64 {
        0
    }
    fn monotonic_ms(&self) -> f64 {
        8.
    }
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn nested_pipeline_matches_pi() {
    let output = match std::process::Command::new("node")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/nested.mjs"))
        .output()
    {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected = std::str::from_utf8(&output.stdout).unwrap().trim();
    if expected.starts_with("SKIP:") {
        eprintln!("{expected}");
        return;
    }
    let tmp =
        std::path::Path::new("/tmp").join(format!("felan-nested-test-{}", std::process::id()));
    std::fs::create_dir(&tmp).unwrap();
    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
    let _dir = Dir(tmp.clone());
    let rt = HostAgentRuntime::new(
        &tmp,
        HostAgentRuntimeOptions::new(tmp.join("session"), tmp.join("agent")),
    )
    .unwrap();
    let mut t = Transcript::in_memory(&tmp).unwrap();
    t.append_message(json!({"role":"assistant","content":[],"stopReason":"toolUse"}))
        .unwrap();
    let mut opts = SessionOptions::new(
        Arc::new(rt),
        t,
        Arc::new(ModelRegistry::load(tmp.join("agent"))),
    );
    opts.clock = Some(Arc::new(Fixed));
    let handle = opts.actions.clone();
    let group = opts.runner.add_group("nested").unwrap();
    let hooks = Arc::new(Mutex::new(Vec::new()));
    let trace = hooks.clone();
    group
        .on::<h::ToolCall>(move |e, _| {
            trace.lock().unwrap().push(json!([
                "before",
                e.tool.parent_tool_call_id,
                e.input["word"]
            ]));
            e.input.insert("word".into(), "mutated".into());
            async { Ok(None) }.boxed()
        })
        .unwrap();
    let trace = hooks.clone();
    group
        .on::<h::ToolResult>(move |e, _| {
            trace.lock().unwrap().push(json!([
                "after",
                e.tool.parent_tool_call_id,
                e.input["word"]
            ]));
            async { Ok(None) }.boxed()
        })
        .unwrap();
    group.register_tool(Arc::new(ExtensionTool{
        declaration:serde_json::from_value(json!({"name":"child","description":"Probe","parameters":{"type":"object","properties":{"word":{"type":"string"}}}})).unwrap(),
        label:"child".into(),mode:None,replay:None,output_schema:None,prepare:None,host:Arc::new(handle.clone()),
        execute:Arc::new(|id,args,_,update,ctx|{assert_eq!(ctx.tool_call_id.as_deref(),Some(id));update([("content".into(),json!([]))].into_iter().collect());async move{Ok([("content".into(),json!([{"type":"text","text":args["word"]}])),("details".into(),json!({}))].into_iter().collect())}.boxed()}),
    }),ToolMetadata {exposure:ToolExposure::Deferred,..Default::default()}).unwrap();
    let session = AgentSession::create(opts).await.unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let copy = events.clone();
    session.subscribe(Arc::new(move |e| copy.lock().unwrap().push(e.clone())));
    let mut ctx = session.context();
    ctx.tool_call_id = Some("parent".into());
    assert!(
        ctx.callable_tools()
            .unwrap()
            .iter()
            .any(|t| t.name == "child")
    );
    assert!(!session.active_tools().iter().any(|n| n == "child"));
    let mut results = vec![];
    for name in ["child", "missing"] {
        results.push(
            ctx.execute_tool(name, json!({"word":"original"}), Default::default())
                .await
                .unwrap(),
        );
    }
    let mut m = json!({"toolCallId":"parent"});
    handle.annotate_tool_message(&mut m);
    let actual = json!({"events":*events.lock().unwrap(),"hooks":*hooks.lock().unwrap(),"results":results,"nestedCalls":m["nestedCalls"]});
    assert_eq!(felan_json::to_string(&actual), expected);
    assert!(session.read_transcript(|t| {
        t.entries()
            .all(|e| e["message"]["role"] != Value::String("toolResult".into()))
    }));
}
