use felan_agent::*;
use felan_models::{
    AssistantMessageEvent, AssistantMessageEventStream, Context, Model, StreamOptions,
};
use futures::{FutureExt, StreamExt};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;
struct Reply(AssistantMessageEvent);
impl StreamFn for Reply {
    fn stream(
        &self,
        _: &Model,
        _: &Context,
        _: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        let (s, rx) = AssistantMessageEventStream::channel();
        s.push(self.0.clone());
        Ok(rx)
    }
}
#[tokio::test]
async fn settlement_and_low_level_streams() {
    let f = felan_json::parse(include_str!("lifecycle.json")).unwrap();
    let reply = Arc::new(Reply(
        serde_json::from_value(f["terminal"].clone()).unwrap(),
    ));
    set_default_stream_fn(Some(reply));
    let agent = Agent::new(AgentOptions::default()).unwrap();
    let actions = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(Notify::new());
    let arrived = Arc::new(Notify::new());
    let first: AgentListener = {
        let agent = agent.clone();
        let actions = actions.clone();
        let gate = gate.clone();
        let arrived = arrived.clone();
        Arc::new(move |e, s| {
            let a = agent.clone();
            let actions = actions.clone();
            let gate = gate.clone();
            let arrived = arrived.clone();
            async move {
                if matches!(e, AgentEvent::AgentEnd { .. }) {
                    actions.lock().unwrap().push(json!([
                        "first",
                        a.state().is_streaming,
                        s.is_cancelled()
                    ]));
                    arrived.notify_one();
                    gate.notified().await;
                    actions.lock().unwrap().push(json!([
                        "release",
                        a.state().is_streaming,
                        s.is_cancelled()
                    ]));
                }
                Ok(())
            }
            .boxed()
        })
    };
    agent.subscribe(first.clone());
    let id = agent.subscribe(first);
    let id2 = agent.subscribe({
        let a = agent.clone();
        let actions = actions.clone();
        Arc::new(move |e, _| {
            if matches!(e, AgentEvent::AgentEnd { .. }) {
                actions
                    .lock()
                    .unwrap()
                    .push(json!(["second", a.state().is_streaming]));
            }
            futures::future::ready(Ok(())).boxed()
        })
    });
    let task = tokio::spawn({
        let a = agent.clone();
        let p = f["prompt"].clone();
        async move { a.prompt_messages(vec![p]).await }
    });
    arrived.notified().await;
    let mut idle = Box::pin(agent.wait_for_idle());
    for result in [
        agent.prompt("next", vec![]).await,
        agent.continue_run().await,
        agent.reset(),
    ] {
        actions.lock().unwrap().push(json!(result.err()));
    }
    agent.abort();
    actions.lock().unwrap().push(json!([
        "waiting",
        idle.as_mut().now_or_never().is_some(),
        agent.state().is_streaming,
        agent.signal().unwrap().is_cancelled()
    ]));
    gate.notify_one();
    task.await.unwrap().unwrap();
    idle.await;
    actions.lock().unwrap().push(json!([
        "idle",
        true,
        agent.state().is_streaming,
        agent.signal().is_some()
    ]));
    agent.unsubscribe(id);
    agent.unsubscribe(id2);
    assert_eq!(json!(*actions.lock().unwrap()), f["actions"]);
    for case in f["low"].as_array().unwrap() {
        let c = AgentContext {
            messages: case["initial"].as_array().unwrap().clone(),
            tools: vec![],
        };
        let config = AgentOptions::default().config;
        let signal = CancellationToken::new();
        if case["op"] == "continue" && case.get("error").is_none() {
            let mut input = c.clone();
            run_agent_loop_continue(
                &mut input,
                config.clone(),
                Arc::new(|_| futures::future::ready(Ok(())).boxed()),
                signal.clone(),
            )
            .await
            .unwrap();
            assert_eq!(
                felan_json::to_string(&json!(input.messages)),
                felan_json::to_string(&case["messages"])
            );
        }
        let run = if case["op"] == "prompt" {
            Ok(agent_loop(vec![f["prompt"].clone()], c, config, signal))
        } else {
            agent_loop_continue(c, config, signal)
        };
        match run {
            Err(e) => assert_eq!(e, case["error"]),
            Ok(mut stream) => {
                let mut events = vec![];
                while let Some(e) = stream.next().await {
                    events.push(e);
                }
                let result = stream.result().await.unwrap();
                for (items, key) in [(json!(events), "events"), (json!(result), "result")] {
                    assert_eq!(
                        felan_json::to_string(&items),
                        felan_json::to_string(&case[key])
                    );
                }
            }
        }
    }
    set_default_stream_fn(None);
}
