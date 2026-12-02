use crate::{
    analytics::compute_analytics,
    data::{insights_text, range_days, range_label},
    date::{DAY_MS, iso, millis},
    parser::{array, entries, merge, number, slice, text},
};
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::collections::HashSet;

pub(crate) const PAGE_SIZE: usize = 40;
pub(crate) struct LoadedSession {
    pub root_id: String,
    pub session: Value,
}
pub(crate) struct View {
    pub range: String,
    pub query: String,
    pub page: usize,
    pub notice: Option<Value>,
}

pub(crate) fn range_options(initial: &str) -> Vec<String> {
    let mut ids = vec!["7d", "30d", "90d", "all"];
    if !ids.contains(&initial) {
        ids.push(initial);
    }
    ids.sort_by_key(|id| range_days(id).unwrap_or(i64::MAX));
    ids.into_iter().map(str::to_owned).collect()
}

pub(crate) fn without_shared_entries(mut loaded: Vec<LoadedSession>) -> Vec<LoadedSession> {
    let mut seen = HashSet::new();
    let mut removed = HashSet::new();
    let mut order = (0..loaded.len()).collect::<Vec<_>>();
    order.sort_by_cached_key(|i| millis(text(&loaded[*i].session["startTime"])));
    for i in order {
        if let Some(activity) = loaded[i]
            .session
            .get_mut("activity")
            .and_then(Value::as_array_mut)
        {
            let before = activity.len();
            activity.retain(|entry| {
                entry["entryKey"]
                    .as_str()
                    .is_none_or(|key| seen.insert(key.to_owned()))
            });
            if before > 0 && activity.is_empty() {
                removed.insert(i);
            }
        }
    }
    loaded
        .into_iter()
        .enumerate()
        .filter_map(|(i, entry)| (!removed.contains(&i)).then_some(entry))
        .collect()
}

pub(crate) fn sessions_for_range(loaded: &[LoadedSession], range: &str, now: &str) -> Vec<Value> {
    let Some(end) = millis(now) else {
        return Vec::new();
    };
    let start = range_days(range).map(|d| end - d * DAY_MS);
    let mut groups = IndexMap::<&str, Vec<Value>>::new();
    for entry in loaded {
        if let Some(part) = slice(&entry.session, start, end) {
            groups.entry(&entry.root_id).or_default().push(part);
        }
    }
    groups
        .into_iter()
        .filter_map(|(id, parts)| merge(parts, id))
        .collect()
}

pub(crate) fn build_dashboard(
    loaded: &[LoadedSession],
    path: &str,
    now: &str,
    view: &View,
) -> Value {
    let analytics = compute_analytics(sessions_for_range(loaded, &view.range, now), now);
    let query = insights_text(&view.query, 1024);
    let needle = query.to_lowercase();
    let sessions = array(&analytics["sessions"]);
    let matches = sessions
        .iter()
        .rev()
        .filter(|s| {
            needle.is_empty()
                || [text(&s["projectName"]), text(&s["startTime"])]
                    .into_iter()
                    .chain(entries(&s["models"]).map(|(m, _)| m.as_str()))
                    .any(|s| s.to_lowercase().contains(&needle))
        })
        .collect::<Vec<_>>();
    let page_count = matches.len().div_ceil(PAGE_SIZE).max(1);
    let page = view.page.min(page_count - 1);
    let rows = matches.iter().skip(page*PAGE_SIZE).take(PAGE_SIZE).map(|s| json!({
        "start":s["startTime"],"project":insights_text(text(&s["projectName"]),256),"messages":s["messageCount"],"tokens":s["tokenUsage"]["total"],"durationMinutes":s["duration"],"cost":s["cost"]["total"],
        "models":entries(&s["models"]).map(|(name,_)|insights_text(name,256)).collect::<Vec<_>>()
    })).collect::<Vec<_>>();
    let named = |value: &Value| {
        array(value)
            .iter()
            .map(|e| json!({"name":insights_text(text(&e["name"]),256),"count":e["count"]}))
            .collect::<Vec<_>>()
    };
    let mut range = json!({"id":view.range,"label":range_label(&view.range)});
    if let Some(days) = range_days(&view.range) {
        range["from"] = json!(millis(now).and_then(|ms| iso(ms - days * DAY_MS)));
    }
    range["to"] = json!(now);
    let mut result = json!({"generatedAt":now,"range":range,"loadedSessions":loaded.iter().map(|e|e.root_id.as_str()).collect::<HashSet<_>>().len(),"reportPath":path});
    if let Some(notice) = &view.notice {
        result["notice"] = notice.clone();
    }
    result["totals"] = json!({"sessions":analytics["totalSessions"],"messages":analytics["totalMessages"],"userMessages":sessions.iter().map(|s|number(&s["userMessageCount"])).sum::<f64>(),
        "tokens":analytics["totalTokens"],"cost":analytics["totalCost"],"durationMinutes":analytics["totalDuration"],"avgSessionMinutes":analytics["avgSessionDuration"],
        "avgMessagesPerSession":analytics["avgMessagesPerSession"],"multiModelSessions":analytics["modelSwitchCount"]});
    result["daily"] = analytics["dailyStats"].clone();
    result["hourly"] = json!(
        array(&analytics["hourlyDistribution"])
            .iter()
            .map(|e| &e["count"])
            .collect::<Vec<_>>()
    );
    result["tools"] = json!(named(&analytics["topTools"]));
    result["models"] = json!(array(&analytics["modelEfficiency"]["models"]).iter().map(|m|json!({"name":insights_text(text(&m["model"]),256),"sessions":m["sessions"],"messages":m["messages"],"tokens":m["tokens"],"cost":m["cost"],"avgSessionMinutes":m["avgSessionDuration"],"toolErrorsPerSession":m["toolErrorRate"]})).collect::<Vec<_>>());
    result["projects"] = json!(array(&analytics["projectStats"]).iter().map(|p|json!({"name":insights_text(text(&p["name"]),256),"sessions":p["sessions"],"messages":p["messages"],"tokens":p["tokens"],"cost":p["cost"],"durationMinutes":p["duration"]})).collect::<Vec<_>>());
    result["thinkingLevels"] = json!(named(&analytics["thinkingLevelDistribution"]));
    result["stopReasons"] = json!(named(&analytics["stopReasonDistribution"]));
    let rage = &analytics["rageStats"];
    result["rage"] = json!({"total":rage["total"],"messagesWithSwears":rage["messagesWithSwears"],"byModel":named(&rage["byModel"]),"byHour":array(&rage["byHour"]).iter().map(|e|&e["count"]).collect::<Vec<_>>(),"byProject":named(&rage["byProject"]),
        "topWords":array(&rage["topWords"]).iter().map(|e|json!({"word":insights_text(text(&e["word"]),256),"group":insights_text(text(&e["group"]),256),"count":e["count"]})).collect::<Vec<_>>()});
    result["sessions"] = json!({"query":query,"page":page,"pageCount":page_count,"matched":matches.len(),"rows":rows});
    result
}
