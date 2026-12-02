use felan_extension::hooks::{CompactReason, SessionBeforeCompact};
use felan_runtime::{Classifier, ClassifierAnswer, ClassifierQuestion, ClassifierQuestions};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const CHOICES: [(&str, &str); 3] = [
    (
        "exact_contents",
        "Specific values in this output (paths, names, numbers, error text, code) are needed to continue or to answer follow-up questions, and no later assistant message, edit, or checkpoint records them.",
    ),
    (
        "outcome_only",
        "It matters that this was done and roughly what it found, so the agent does not repeat or contradict it, but the exact contents are not needed.",
    ),
    (
        "obsolete",
        "It was acted on and its outcome is recorded elsewhere, or a later change superseded it, or it is unrelated to the goal. Nothing is lost if it disappears.",
    ),
];
const STATE_CONTEXT: &str = "A coding-agent session is being compacted. A summarizer will write a checkpoint (goal, constraints, progress, decisions, next steps, critical context) from `history`, and the agent continues from that checkpoint. Items with an id may be dropped or shortened before the summarizer sees them. The agent can re-run any tool afterwards.";
const TINY_BYTES: usize = 90;

struct Group<'a> {
    key: &'a str,
    id: String,
    call: Option<&'a Value>,
    results: Vec<&'a Value>,
    items: Vec<&'a Value>,
    bytes: usize,
}

impl<'a> Group<'a> {
    fn tool_name(&self) -> Option<&'a str> {
        self.call
            .and_then(|call| call["toolName"].as_str())
            .or_else(|| self.results[0]["toolName"].as_str())
    }
}

pub(crate) async fn prune(
    evidence: &Value,
    span: &Value,
    classifier: &dyn Classifier,
    event: &SessionBeforeCompact,
) -> Result<Value, String> {
    let protected: HashSet<_> = array(&span["sources"])
        .iter()
        .filter(|s| s["section"] == "turn_prefix")
        .map(|s| text(s, "sourceId"))
        .collect();
    let items = array(&evidence["items"]);
    let mut groups = collect_groups(items, &protected);
    let mut bulky: Vec<_> = (0..groups.len())
        .filter(|&i| groups[i].bytes >= TINY_BYTES)
        .collect();
    bulky.sort_by_key(|&i| std::cmp::Reverse(groups[i].bytes));
    let skipped = |reason| json!({"status":"skipped","reason":reason});
    if bulky.is_empty() {
        return Ok(output(
            evidence.clone(),
            skipped("no-candidates"),
            debug_event(event.reason, !protected.is_empty(), &groups, 0),
        ));
    }

    let state = build_state(items, &protected, &mut groups, event);
    let mut debug = debug_event(event.reason, !protected.is_empty(), &groups, bulky.len());
    let questions: ClassifierQuestions = bulky.iter().map(|&i| {
        let id = &groups[i].id;
        (id.clone(), ClassifierQuestion::Choice {
            instructions: format!("History item {id}: what does the continuing agent need from it, given the trigger and goal?"),
            criteria: CHOICES.into_iter().map(|(key, value)| (key.into(), value.into())).collect(),
        })
    }).collect();
    let evaluation = classifier
        .classify(&state, &questions, Some(&event.signal))
        .await;
    debug["state"] = state;
    debug["criteria"] = CHOICES
        .into_iter()
        .map(|(key, value)| (key.into(), json!(value)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    debug["questions"] = questions
        .into_iter()
        .filter_map(|(id, question)| match question {
            ClassifierQuestion::Choice { instructions, .. } => {
                Some((id, json!({"instructions":instructions})))
            }
            _ => None,
        })
        .collect::<serde_json::Map<_, _>>()
        .into();
    let evaluation = match evaluation {
        Ok(result) => result,
        Err(error) if event.signal.is_cancelled() => return Err(error.to_string()),
        Err(error) => {
            debug["error"] = error.to_string().into();
            return Ok(output(
                evidence.clone(),
                skipped("classifier-failed"),
                debug,
            ));
        }
    };

    let mut actions = vec![Action::Keep; groups.len()];
    let mut decisions = Vec::with_capacity(bulky.len());
    for i in bulky {
        let group = &groups[i];
        let (action, decision) = decide(group, evaluation.answers.get(&group.id));
        actions[i] = action;
        decisions.push(decision);
    }
    let mut dropped_ids = HashSet::new();
    let mut shortened_text = HashMap::new();
    let (mut kept, mut shortened, mut dropped) = (0, 0, 0);
    for (group, action) in groups.iter().zip(actions) {
        match action {
            Action::Keep => kept += 1,
            Action::Shorten => {
                shortened += 1;
                shortened_text.extend(
                    group
                        .results
                        .iter()
                        .map(|item| (text(item, "id"), shorten(text(item, "text")))),
                );
            }
            Action::Drop => {
                dropped += 1;
                dropped_ids.extend(group.items.iter().map(|item| text(item, "id")));
            }
        }
    }
    let new_items = items
        .iter()
        .filter_map(|item| {
            let id = text(item, "id");
            if dropped_ids.contains(id) {
                return None;
            }
            let mut item = item.clone();
            if let Some(replacement) = shortened_text.get(id) {
                item["text"] = json!(replacement);
            }
            Some(item)
        })
        .collect();
    let evidence = evidence
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| {
            (
                key.clone(),
                if key == "items" {
                    Value::Null
                } else {
                    value.clone()
                },
            )
        })
        .collect::<serde_json::Map<_, _>>();
    let mut evidence = Value::Object(evidence);
    evidence["items"] = Value::Array(new_items);
    let mut report = json!({"status":"ran","kept":kept,"shortened":shortened,"dropped":dropped,
                            "asked":decisions.len(),"decisions":decisions});
    if let Some(metadata) = evaluation.metadata {
        report["classifier"] = serde_json::to_value(metadata).map_err(|e| e.to_string())?;
    }
    debug["answers"] = serde_json::to_value(evaluation.answers).map_err(|e| e.to_string())?;
    Ok(output(evidence, report, debug))
}

fn output(evidence: Value, report: Value, mut debug: Value) -> Value {
    debug["report"] = report.clone();
    json!({"evidence":evidence,"report":report,"debug":debug})
}

fn debug_event(
    reason: CompactReason,
    in_flight: bool,
    groups: &[Group<'_>],
    bulky: usize,
) -> Value {
    let leftovers: Vec<_> = groups.iter().filter(|g| g.bytes < TINY_BYTES).take(128).map(|g| {
        let mut v = json!({"id":if g.id.is_empty() {g.key} else {&g.id},"bytes":g.bytes,"action":"keep","reason":"tiny"});
        if let Some(name) = g.tool_name() {
            v["toolName"] = name.into();
        }
        v
    }).collect();
    let tiny = groups.len() - bulky;
    json!({"trigger":reason,"inFlight":in_flight,"candidates":groups.len(),"bulky":bulky,
           "tiny":tiny,"leftover":tiny,"leftovers":leftovers,"report":null})
}

fn collect_groups<'a>(items: &'a [Value], protected: &HashSet<&str>) -> Vec<Group<'a>> {
    let mut indices = HashMap::new();
    let mut groups = Vec::new();
    for item in items {
        if protected.contains(text(item, "sourceId"))
            || matches!(text(item, "status"), "failed" | "partial")
        {
            continue;
        }
        let kind = text(item, "kind");
        if !matches!(kind, "tool-call" | "observation" | "command" | "test") {
            continue;
        }
        let key = item["toolCallId"]
            .as_str()
            .unwrap_or_else(|| text(item, "id"));
        let index = *indices.entry(key).or_insert_with(|| {
            groups.push(Group {
                key,
                id: String::new(),
                call: None,
                results: Vec::new(),
                items: Vec::new(),
                bytes: 0,
            });
            groups.len() - 1
        });
        let group = &mut groups[index];
        group.items.push(item);
        if kind == "tool-call" {
            group.call = Some(item);
        } else {
            group.bytes += text(item, "text").len();
            group.results.push(item);
        }
    }
    groups.retain(|group| !group.results.is_empty());
    groups
}

fn build_state(
    items: &[Value],
    protected: &HashSet<&str>,
    groups: &mut [Group<'_>],
    event: &SessionBeforeCompact,
) -> Value {
    let by_item: HashMap<_, _> = groups
        .iter()
        .enumerate()
        .flat_map(|(i, group)| group.items.iter().map(move |item| (text(item, "id"), i)))
        .collect();
    let mut next = 1;
    let mut history = Vec::new();
    let mut current = Vec::new();
    for item in items {
        if protected.contains(text(item, "sourceId")) {
            current.push(history_entry(item));
        } else if let Some(&i) = by_item.get(text(item, "id")) {
            let group = &mut groups[i];
            if !group.id.is_empty() {
                continue;
            }
            group.id = format!("e{next}");
            next += 1;
            let first = group.results[0];
            let call = group
                .call
                .map(|item| text(item, "text"))
                .or_else(|| first["toolName"].as_str())
                .unwrap_or(group.key);
            let chars: usize = group
                .results
                .iter()
                .map(|r| utf16_len(text(r, "text")))
                .sum();
            let head = clip(text(first, "text"), 120);
            let kind = text(first, "kind");
            history.push(json!({"id":group.id,"call":call,"result":format!("{kind}, {chars} chars: {head}")}));
        } else {
            history.push(history_entry(item));
        }
    }
    let mut goals: Vec<_> = items
        .iter()
        .rev()
        .filter(|item| item["kind"] == "request" && !protected.contains(text(item, "sourceId")))
        .map(|item| clip(text(item, "text"), 500))
        .filter(|item| !item.is_empty())
        .take(3)
        .collect();
    goals.reverse();
    let focus = clip(
        event.custom_instructions.as_deref().unwrap_or_default(),
        1_024,
    );
    let previous = clip(
        event
            .preparation
            .previous_summary
            .as_deref()
            .unwrap_or_default(),
        2_048,
    );
    let trigger = trigger_sentence(event.reason, !current.is_empty(), !focus.is_empty());
    let mut state = json!({"context":STATE_CONTEXT,"trigger":trigger,"goal":goals,"history":history,"current_turn":current});
    if !focus.is_empty() {
        state["focus"] = focus.into();
    }
    if !previous.is_empty() {
        state["previous_checkpoint"] = previous.into();
    }
    fit_state(&mut state);
    state
}

fn history_entry(item: &Value) -> Value {
    let value = text(item, "text");
    match text(item, "kind") {
        "request" => json!({"role":"user","text":clip(value,500)}),
        "report" => json!({"role":"assistant","text":clip(value,400)}),
        kind => json!({"kind":kind,"text":clip(value,400)}),
    }
}

fn fit_state(state: &mut Value) {
    let mut limit = 400;
    while felan_json::to_string(state).len() > 64 * 1_024 {
        let mut changed = false;
        for field in ["previous_checkpoint", "focus"] {
            let value = text(state, field);
            if utf16_len(value) > limit {
                state[field] = clip(value, limit).into();
                changed = true;
            }
        }
        if let Some(goals) = state["goal"].as_array_mut() {
            for goal in goals {
                *goal = clip(goal.as_str().unwrap_or_default(), limit).into();
            }
        }
        for section in ["history", "current_turn"] {
            for entry in state[section].as_array_mut().into_iter().flatten() {
                if entry.get("call").is_some() {
                    let call = text(entry, "call");
                    let result = text(entry, "result");
                    if utf16_len(call) > limit || utf16_len(result) > limit {
                        let call = clip(call, limit.min(120));
                        entry["result"] = clip(result, limit).into();
                        entry["call"] = call.into();
                        changed = true;
                    }
                } else if utf16_len(text(entry, "text")) > limit {
                    entry["text"] = clip(text(entry, "text"), limit).into();
                    changed = true;
                }
            }
        }
        if changed {
            limit = (limit / 2).max(40);
        } else if let Some(history) = state["history"].as_array_mut()
            && let Some(index) = history.iter().position(|entry| entry.get("id").is_none())
        {
            history.remove(index);
        } else {
            break;
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Keep,
    Shorten,
    Drop,
}

fn decide(group: &Group<'_>, answer: Option<&ClassifierAnswer>) -> (Action, Value) {
    let mut decision = json!({"id": group.id});
    if let Some(name) = group.tool_name() {
        decision["toolName"] = name.into();
    }
    let Some(ClassifierAnswer::Choice { choice, probabilities, confidence }) = answer.filter(|a|
        matches!(a, ClassifierAnswer::Choice {choice, ..} if CHOICES.iter().any(|(key, _)| key == choice))
    ) else {
        decision["action"] = "keep".into();
        decision["reason"] = "missing".into();
        return (Action::Keep, decision);
    };
    let unit = |n: f64| (0. ..=1.).contains(&n);
    let bounded: serde_json::Map<_, _> = CHOICES
        .into_iter()
        .filter_map(|(key, _)| {
            probabilities
                .as_ref()?
                .get(key)
                .copied()
                .filter(|&n| unit(n))
                .map(|n| (key.into(), json!(n)))
        })
        .collect();
    let confidence = confidence.filter(|&n| unit(n));
    let (action, name) = if choice == "exact_contents"
        || bounded
            .get("exact_contents")
            .and_then(Value::as_f64)
            .is_some_and(|n| n >= 0.35)
    {
        (Action::Keep, "keep")
    } else if choice == "obsolete"
        && confidence.is_some_and(|n| n >= 0.6)
        && !group
            .results
            .iter()
            .any(|item| matches!(text(item, "kind"), "command" | "test"))
    {
        (Action::Drop, "drop")
    } else {
        (Action::Shorten, "shorten")
    };
    decision["action"] = name.into();
    decision["reason"] = choice.as_str().into();
    decision["choice"] = choice.as_str().into();
    if let Some(confidence) = confidence {
        decision["confidence"] = json!(confidence);
    }
    if !bounded.is_empty() {
        decision["probabilities"] = bounded.into();
    }
    (action, decision)
}

fn trigger_sentence(reason: CompactReason, in_flight: bool, focus: bool) -> &'static str {
    match reason {
        CompactReason::Manual if focus => {
            "Manual compaction: the user will continue with follow-up requests about this work, using the stated focus."
        }
        CompactReason::Manual => {
            "Manual compaction: the user will continue with follow-up requests about this work."
        }
        _ if in_flight => {
            "Mid-turn overflow: the agent resumes the unfinished task in current_turn immediately. Judge older items by whether finishing that task needs them."
        }
        _ => {
            "End-of-turn: the agent finished; the user will continue with follow-up requests about this work. Outcomes matter; consumed observations mostly do not."
        }
    }
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn prefix(value: &str, units: usize) -> String {
    String::from_utf16_lossy(&value.encode_utf16().take(units).collect::<Vec<_>>())
}

fn clip(value: &str, limit: usize) -> String {
    let value = value.trim_matches(crate::recall::space);
    if utf16_len(value) <= limit {
        return value.into();
    }
    format!("{}…", prefix(value, limit.saturating_sub(1)))
}

fn shorten(value: &str) -> String {
    let len = utf16_len(value);
    if len <= 300 {
        return value.into();
    }
    format!(
        "{}\n[jev: shortened {} characters]",
        prefix(value, 300),
        len - 300
    )
}

#[cfg(test)]
#[path = "../tests/prune_replay/mod.rs"]
mod replay;
