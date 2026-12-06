use felan_compaction::{
    CompactionSettings, Reason, SummaryModel, begin_compaction, collect_branch_entries, compact,
    finish_branch_navigation, generate_branch_summary, resolve_branch_target,
};
use felan_models::{
    AssistantMessage, AssistantMessageEvent, AssistantMessageEventStream, Context, Model,
    StopReason, StreamFn, StreamOptions, build_request,
};
use felan_session::{SessionOptions, Sources, Transcript};
use serde_json::{Value, json};
use std::{io, path::Path, sync::Mutex};

struct Clock(u32);
impl Sources for Clock {
    fn now_ms(&mut self) -> i64 {
        1_767_225_600_000
    }
    fn session_id(&mut self) -> io::Result<String> {
        Ok("fixture".into())
    }
    fn entry_uuid(&mut self) -> String {
        self.0 += 1;
        format!("{:08x}", self.0)
    }
}
struct Script {
    requests: Mutex<Vec<String>>,
    replies: Vec<AssistantMessage>,
    abort_at: Option<usize>,
}
impl StreamFn for Script {
    fn stream(
        &self,
        model: &Model,
        ctx: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        assert_eq!(options.cache_retention.as_deref(), Some("none"));
        assert!(options.session_id.as_ref().is_some_and(|s| !s.is_empty()));
        let mut requests = self.requests.lock().unwrap();
        let i = requests.len();
        requests.push(felan_json::to_string(&build_request(model, ctx, &options)?));
        if self.abort_at == Some(i) {
            options.signal.cancel();
        }
        let message = self
            .replies
            .get(i)
            .ok_or("unexpected summarization request")?
            .clone();
        let (sender, stream) = AssistantMessageEventStream::channel();
        sender.push(match message.stop_reason {
            reason @ (StopReason::Error | StopReason::Aborted) => AssistantMessageEvent::Error {
                reason,
                error: message,
            },
            reason => AssistantMessageEvent::Done { reason, message },
        });
        Ok(stream)
    }
}

fn assert_field(case: &Value, key: &str, v: Value) {
    assert_eq!(
        felan_json::to_string(&v),
        felan_json::to_string(&case[key]),
        "{}: {key}",
        case["id"]
    );
}

async fn replay_compact(
    case: &Value,
    session: &mut Transcript,
    model: &SummaryModel<'_>,
    events: &mut Vec<Value>,
) -> Result<Value, String> {
    let options = &case["options"];
    let reason: Reason = serde_json::from_value(options["reason"].clone()).unwrap();
    let will_retry = options["willRetry"] == true;
    let settings: CompactionSettings =
        serde_json::from_value(case["settings"]["compaction"].clone()).unwrap();
    let before = session.build_session_projection();
    let preparation = begin_compaction(
        &session.get_branch(None),
        &before,
        &settings,
        reason,
        &mut |e| events.push(e),
    );
    let cut=preparation.as_ref().ok().and_then(|p|p.as_ref()).map(|p|{
        let mut cut=json!({"firstKeptEntryId":p.first_kept_entry_id,"isSplitTurn":p.is_split_turn,"tokensBefore":p.tokens_before});
        if let Some(summary)=p.previous_summary{cut["previousSummary"]=json!(summary);}
        cut
    });
    assert_field(case, "cut", json!(cut));
    let outcome = match preparation {
        Ok(None) => return Ok(json!(false)),
        Err(message) => Err(message.into()),
        Ok(Some(prepared)) => {
            compact(
                prepared,
                model,
                options["customInstructions"].as_str(),
                reason,
                &mut |e| events.push(e),
            )
            .await
        }
    };
    match outcome {
        Ok(entry) => {
            let id = entry.append_to(session).unwrap();
            events.push(reason.session_compact_event(
                session.entry(&id).unwrap(),
                will_retry,
                false,
            ));
            let end = reason.success_event(&entry, &session.build_session_projection(), will_retry);
            let result = if reason == Reason::Manual {
                end["result"].clone()
            } else {
                json!(will_retry)
            };
            events.push(end);
            Ok(result)
        }
        Err(message) => {
            events.extend(reason.failure_events(
                &message,
                model.options.signal.is_cancelled(),
                false,
            ));
            if reason == Reason::Manual {
                Err(message)
            } else {
                Ok(json!(false))
            }
        }
    }
}

async fn replay_branch(
    case: &Value,
    session: &mut Transcript,
    model: &SummaryModel<'_>,
    events: &mut Vec<Value>,
) -> Result<Value, String> {
    let opts = &case["options"];
    let target = opts["targetId"].as_str().unwrap();
    let Some(entry) = session.entry(target) else {
        assert_field(case, "cut", Value::Null);
        return Err(format!("Entry {target} not found"));
    };
    let (new_leaf, _) = resolve_branch_target(entry);
    let old_leaf = session.leaf_id();
    if Some(target) == old_leaf && new_leaf == Some(target) {
        assert_field(case, "cut", Value::Null);
        return Ok(json!({"cancelled":false}));
    }
    let path = collect_branch_entries(session, old_leaf, new_leaf);
    assert_field(
        case,
        "cut",
        json!({"commonAncestorId":path.common_ancestor_id,"entryIds":path.entries.iter().map(|e|&e["id"]).collect::<Vec<_>>()}),
    );
    let summary = if opts["summarize"] == true && !path.entries.is_empty() {
        let result = generate_branch_summary(
            &path.entries,
            model,
            case["settings"]["branchSummary"]["reserveTokens"]
                .as_u64()
                .unwrap(),
            opts["customInstructions"].as_str(),
            opts["replaceInstructions"] == true,
            &mut |e| events.push(e),
        )
        .await?;
        if result.is_none() {
            return Ok(json!({"cancelled":true,"aborted":true}));
        }
        result
    } else {
        None
    };
    let (result, event) =
        finish_branch_navigation(session, target, summary.as_ref(), opts["label"].as_str())
            .unwrap();
    events.push(event);
    Ok(result)
}

#[tokio::test]
async fn replay_pi_summaries() {
    let mut cases = 0;
    let mut bodies = 0;
    for line in include_str!("matrix.jsonl").lines() {
        let case = felan_json::parse(line).unwrap();
        let entries = case["entries"].as_array().unwrap().clone();
        let n = entries.len();
        let mut session = Transcript::in_memory_with(
            Path::new("."),
            SessionOptions::default(),
            entries,
            Box::new(Clock(n as u32)),
        )
        .unwrap();
        if let Some(leaf) = case["leafId"].as_str() {
            session.branch(leaf).unwrap();
        } else {
            session.reset_leaf();
        }
        let model = serde_json::from_value(case["model"].clone()).unwrap();
        let script = Script {
            requests: Mutex::default(),
            replies: serde_json::from_value(case["replies"].clone()).unwrap(),
            abort_at: case["options"]["abortAt"].as_u64().map(|i| i as usize),
        };
        let source = SummaryModel {
            model: &model,
            stream: &script,
            retry: serde_json::from_value(case["settings"]["retry"].clone()).unwrap(),
            options: StreamOptions {
                reasoning: case["options"]["thinkingLevel"].as_str().map(str::to_owned),
                ..Default::default()
            },
        };
        let mut events = vec![];
        let outcome = if case["kind"] == "compact" {
            replay_compact(&case, &mut session, &source, &mut events).await
        } else {
            assert_eq!(case["kind"], "branch");
            replay_branch(&case, &mut session, &source, &mut events).await
        };
        let requests = script.requests.into_inner().unwrap();
        bodies += requests.len();
        assert_field(&case, "requests", json!(requests));
        let (result, error) = match outcome {
            Ok(v) => (v, Value::Null),
            Err(message) => (Value::Null, json!({"name":"Error","message":message})),
        };
        assert_field(&case, "error", error);
        assert_field(&case, "result", result);
        assert_field(&case, "events", json!(events));
        assert_field(
            &case,
            "outputEntries",
            json!(session.entries().skip(n).collect::<Vec<_>>()),
        );
        assert_field(&case, "outputLeafId", json!(session.leaf_id()));
        cases += 1;
    }
    assert!(cases >= 40 && bodies >= 40);
    println!("{cases} Pi cases, {bodies} byte-identical request bodies");
}
