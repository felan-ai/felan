use crate::{
    date::{hour, millis},
    parser::{add, array, entries, number, text},
};
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

type Records = IndexMap<String, Value>;
fn named(records: Records) -> Vec<Value> {
    sorted(
        records
            .into_iter()
            .map(|(name, count)| json!({"name":name,"count":count}))
            .collect(),
        "count",
    )
}
fn sorted(mut items: Vec<Value>, key: &str) -> Vec<Value> {
    items.sort_by(|a, b| number(&b[key]).total_cmp(&number(&a[key])));
    items
}
fn day(ts: &Value) -> &str {
    text(ts).split('T').next().unwrap_or_default()
}
fn inc(map: &mut Records, name: &str, count: f64) {
    let total = map.entry(name.into()).or_insert(json!(0));
    *total = json!(number(total) + count);
}
fn hours(counts: [usize; 24]) -> Vec<Value> {
    counts
        .into_iter()
        .enumerate()
        .map(|(hour, count)| json!({"hour":hour,"count":count}))
        .collect()
}
fn round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// Adds from positive zero, as the original's `reduce((sum, value) => sum + value, 0)` does.
/// `Iterator::sum` of no floats is negative zero, which the report prints as "-0".
pub(crate) fn sum(values: impl Iterator<Item = f64>) -> f64 {
    values.fold(0.0, |total, value| total + value)
}

pub(crate) fn compute_analytics(mut sessions: Vec<Value>, now: &str) -> Value {
    sessions.sort_by_cached_key(|s| millis(text(&s["startTime"])));
    let total = sessions.len();
    let messages = sum(sessions.iter().map(|s| number(&s["messageCount"])));
    let tokens = sum(sessions.iter().map(|s| number(&s["tokenUsage"]["total"])));
    let cost = sum(sessions.iter().map(|s| number(&s["cost"]["total"])));
    let duration = sum(sessions.iter().map(|s| number(&s["duration"])));
    let mut days = BTreeMap::<String, Value>::new();
    let (mut projects, mut models, mut efficiency, mut tools, mut thinking, mut stops) = (
        Records::new(),
        Records::new(),
        Records::new(),
        Records::new(),
        Records::new(),
        Records::new(),
    );
    let mut by_hour = [0; 24];
    let mut switch_count = 0;
    for session in &sessions {
        let mut active_dates = HashSet::new();
        let mut daily = |date: &str, messages: f64, tokens: f64, cost: f64| {
            let item = days.entry(date.into()).or_insert_with(
                || json!({"date":date,"sessions":0,"messages":0,"tokens":0,"cost":0}),
            );
            if active_dates.insert(date.to_owned()) {
                add(item, "sessions", 1.);
            }
            for (key, n) in [("messages", messages), ("tokens", tokens), ("cost", cost)] {
                add(item, key, n);
            }
        };
        let activity = array(&session["activity"]);
        if activity.is_empty() {
            daily(
                day(&session["startTime"]),
                number(&session["userMessageCount"]) + number(&session["assistantMessageCount"]),
                number(&session["tokenUsage"]["total"]),
                number(&session["cost"]["total"]),
            );
        } else {
            for item in activity {
                daily(
                    day(&item["timestamp"]),
                    number(&item["userMessageCount"]) + number(&item["assistantMessageCount"]),
                    number(&item["tokenUsage"]["total"]),
                    number(&item["cost"]["total"]),
                );
            }
        }
        let name = text(&session["projectName"]);
        let row = projects.entry(name.into()).or_insert_with(
            || json!({"name":name,"sessions":0,"messages":0,"tokens":0,"cost":0,"duration":0}),
        );
        for (key, n) in [
            ("sessions", 1.),
            ("messages", number(&session["messageCount"])),
            ("tokens", number(&session["tokenUsage"]["total"])),
            ("cost", number(&session["cost"]["total"])),
            ("duration", number(&session["duration"])),
        ] {
            add(row, key, n);
        }
        if session["models"]
            .as_object()
            .is_some_and(|models| models.len() > 1)
        {
            switch_count += 1;
        }
        for (name, stat) in entries(&session["models"]) {
            let row = models.entry(name.clone()).or_insert_with(
                || json!({"name":name,"count":0,"tokens":0,"cost":0,"avgDuration":0}),
            );
            for key in ["count", "tokens", "cost"] {
                add(row, key, number(&stat[key]));
            }
            if number(&stat["tokens"]) > 0. {
                let row = efficiency.entry(name.clone()).or_insert_with(||json!({"tokens":0,"cost":0,"messages":0,"sessions":0,"duration":0,"toolErrors":0}));
                for (key, n) in [
                    ("tokens", number(&stat["tokens"])),
                    ("cost", number(&stat["cost"])),
                    ("messages", number(&stat["count"])),
                    ("sessions", 1.),
                    ("duration", number(&session["duration"])),
                    ("toolErrors", number(&stat["toolErrors"])),
                ] {
                    add(row, key, n);
                }
            }
        }
        for (key, map) in [
            ("toolUsage", &mut tools),
            ("thinkingLevels", &mut thinking),
            ("stopReasons", &mut stops),
        ] {
            for (name, n) in entries(&session[key]) {
                inc(map, name, number(n));
            }
        }
        if let Some(time) = millis(text(&session["startTime"])) {
            by_hour[usize::from(hour(time))] += 1;
        }
    }
    let mut result = json!({
        "totalSessions":total,"totalMessages":messages,"totalTokens":tokens,"totalCost":cost,"totalDuration":duration,
        "avgSessionDuration":round(duration / total.max(1) as f64),"avgMessagesPerSession":round(messages / total.max(1) as f64),
        "dateRange":{"start":sessions.first().map_or("",|s|day(&s["startTime"])),"end":sessions.last().map_or("",|s|day(&s["endTime"]))},
        "dailyStats":days.into_values().collect::<Vec<_>>(),"projectStats":sorted(projects.into_values().collect(),"messages"),
        "modelStats":sorted(models.into_values().filter(|m|number(&m["tokens"])>0.).collect(),"tokens"),
        "topTools":named(tools).into_iter().take(10).collect::<Vec<_>>(),"thinkingLevelDistribution":named(thinking),
        "stopReasonDistribution":named(stops),"hourlyDistribution":hours(by_hour),"modelSwitchCount":switch_count,"rageStats":rage(&sessions)
    });
    if total > 0 {
        let efficiency = efficiency.into_iter().map(|(model,s)|{
            let (tokens,cost,messages,sessions)=(number(&s["tokens"]),number(&s["cost"]),number(&s["messages"]),number(&s["sessions"]));
            json!({"model":model,"tokens":tokens,"cost":cost,"costPerToken":cost/tokens,"costPerMessage":if messages>0. {cost/messages} else {0.},
                "messages":messages,"sessions":sessions,"avgSessionDuration":round(number(&s["duration"])/sessions),"toolErrorRate":number(&s["toolErrors"])/sessions})
        }).collect();
        result["modelEfficiency"] = json!({"generatedAt":now,"models":sorted(efficiency,"cost")});
    }
    for session in &mut sessions {
        if let Some(fields) = session.as_object_mut() {
            let exposed = [
                "id",
                "cwd",
                "projectName",
                "startTime",
                "endTime",
                "duration",
                "messageCount",
                "userMessageCount",
                "assistantMessageCount",
                "toolCallCount",
                "tokenUsage",
                "cost",
                "models",
                "providers",
                "thinkingLevels",
                "toolUsage",
                "stopReasons",
                "toolCallErrors",
                "hasError",
                "rageHits",
                "metadata",
                "activity",
                "agentSessionCount",
            ];
            *fields = exposed
                .into_iter()
                .filter_map(|key| fields.swap_remove(key).map(|value| (key.into(), value)))
                .collect();
        }
    }
    result["sessions"] = Value::Array(sessions);
    result
}

fn rage(sessions: &[Value]) -> Value {
    let (mut by_model, mut by_project, mut words) =
        (Records::new(), Records::new(), Records::new());
    let mut by_hour = [0; 24];
    let (mut total, mut messages) = (0, 0);
    for session in sessions {
        let mut seen = HashSet::new();
        for hit in array(&session["rageHits"]) {
            total += 1;
            if seen.insert(felan_json::to_string(&hit["msgIndex"])) {
                messages += 1;
            }
            inc(&mut by_model, text(&hit["model"]), 1.);
            let hour = number(&hit["hour"]);
            if (0. ..24.).contains(&hour) {
                by_hour[hour as usize] += 1;
            }
            inc(&mut by_project, text(&session["projectName"]), 1.);
            let word = text(&hit["word"]);
            let row = words
                .entry(word.into())
                .or_insert_with(|| json!({"word":word,"group":hit["group"],"count":0}));
            add(row, "count", 1.);
        }
    }
    json!({"total":total,"messagesWithSwears":messages,"byModel":named(by_model),"byHour":hours(by_hour),"byProject":named(by_project),"topWords":sorted(words.into_values().collect(),"count").into_iter().take(20).collect::<Vec<_>>()})
}
