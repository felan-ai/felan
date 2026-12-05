use crate::date::{hour, iso, millis};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, sync::LazyLock};

const TOTAL_FIELDS: [&str; 5] = [
    "userMessageCount",
    "assistantMessageCount",
    "messageCount",
    "toolCallCount",
    "toolCallErrors",
];
const SUM_FIELDS: [&str; 6] = [
    "tokenUsage",
    "cost",
    "providers",
    "thinkingLevels",
    "toolUsage",
    "stopReasons",
];
const WORD_GROUPS: [(&str, &str); 13] = [
    (
        "fuck",
        "fuck|fucking|fucked|fucker|motherfucker|clusterfuck|fuckup",
    ),
    ("shit", "bullshit|shit|shitty|shithead|shithole"),
    ("ass", "asshole|jackass|dumbass|ass"),
    ("damn", "goddamn|goddammit|dammit|damn"),
    ("bitch", "bitches|bitch"),
    ("bastard", "bastard"),
    ("piss", "pissed|piss"),
    ("dick", "dickhead|dick"),
    ("crap", "crappy|crap"),
    ("hell", "hell"),
    ("wtf", "wtf"),
    ("stfu", "stfu"),
    ("cunt", "cunt"),
];
static RAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?-u:\b({})\b)",
        WORD_GROUPS.map(|(_, words)| words).join("|")
    ))
    .expect("literal word list")
});
static GIT: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    ["commit", "push", "status", "diff"].map(|verb| {
        Regex::new(&format!(r"(?-u:\bgit)\s+{verb}(?-u:\b)")).expect("literal git pattern")
    })
});

pub(crate) fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or_default()
}
pub(crate) fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
pub(crate) fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty())
}
pub(crate) fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
pub(crate) fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}
pub(crate) fn add(value: &mut Value, key: &str, amount: f64) {
    value[key] = json!(number(&value[key]) + amount);
}
pub(crate) fn totals() -> Value {
    json!({"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0})
}
fn model_usage() -> Value {
    json!({"count":0,"tokens":0,"cost":0})
}
fn add_numbers(target: &mut Value, source: &Value) {
    for (key, value) in entries(source) {
        add(target, key, number(value));
    }
}
fn add_models(target: &mut Value, source: &Value) {
    for (model, value) in entries(source) {
        if target[model].is_null() {
            target[model] = value.clone();
        } else {
            for k in ["count", "tokens", "cost"] {
                add(&mut target[model], k, number(&value[k]));
            }
            if number(&value["toolErrors"]) != 0. {
                add(
                    &mut target[model],
                    "toolErrors",
                    number(&value["toolErrors"]),
                );
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn parse_transcript(transcript: &str, source: &str) -> Option<Value> {
    let events = transcript
        .lines()
        .filter_map(|line| felan_json::parse(line).ok())
        .collect::<Vec<_>>();
    parse_events(&events, source)
}

pub(crate) fn parse_events(events: &[Value], source: &str) -> Option<Value> {
    let mut s = json!({
        "id":"","cwd":"","projectName":"unknown","startTime":null,"endTime":null,"duration":1,"messageCount":0,
        "userMessageCount":0,"assistantMessageCount":0,"toolCallCount":0,"tokenUsage":totals(),"cost":totals(),
        "models":{},"providers":{},"thinkingLevels":{},"toolUsage":{},"stopReasons":{},"toolCallErrors":0,
        "hasError":false,"rageHits":[],"metadata":null,"activity":[]
    });
    let mut metadata = json!({"primaryModel":"","responseTimesMs":[],"avgResponseTimeMs":0});
    let mut active_hours = json!({});
    let mut language_counts = json!({});
    let mut tool_errors = json!({});
    let mut git = json!({"commits":0,"pushes":0,"statusChecks":0,"diffs":0});
    let mut files = BTreeSet::new();
    let mut interruptions = 0;
    let mut response_times = Vec::new();
    let (mut current_model, mut last_model) = ("unknown", None);
    let mut model_by_call = std::collections::HashMap::new();
    let (mut last_user, mut start, mut end) = (None, None, None);
    let mut had_timestamp = false;
    let mut activity = Vec::new();
    let mut rage = Vec::new();
    for event in events {
        let timestamp = nonempty(&event["timestamp"]);
        let time = timestamp.and_then(millis);
        if timestamp.is_some() {
            if !had_timestamp {
                start = time;
                had_timestamp = true;
            }
            end = time;
        }
        let entry = nonempty(&event["id"])
            .zip(timestamp)
            .map(|(id, ts)| format!("{id}@{ts}"));
        match text(&event["type"]) {
            "session" | "session_info" => {
                for key in ["id", "cwd"] {
                    if let Some(value) = nonempty(&event[key]) {
                        s[key] = json!(value);
                    }
                }
            }
            "model_change" => {
                if let Some(value) = nonempty(&event["modelId"]) {
                    current_model = value;
                }
            }
            "thinking_level_change" => {
                if let Some(level) = nonempty(&event["thinkingLevel"]) {
                    add(&mut s["thinkingLevels"], level, 1.);
                    if timestamp.is_some() {
                        let mut item =
                            json!({"timestamp":time.and_then(iso),"thinkingLevels":{(level):1}});
                        if let Some(entry) = entry {
                            item["entryKey"] = json!(entry);
                        }
                        activity.push(item);
                    }
                }
            }
            "interrupt" | "user_interrupt" | "abort" => interruptions += 1,
            "message" => {
                let ts = if timestamp.is_some() {
                    time.and_then(iso)
                } else {
                    iso(0)
                };
                if timestamp.is_some() {
                    add(
                        &mut active_hours,
                        &time
                            .map(hour)
                            .map_or_else(|| "NaN".into(), |h| h.to_string()),
                        1.,
                    );
                }
                let msg = &event["message"];
                if msg.is_null() {
                    continue;
                }
                let mut item = json!({"timestamp":ts});
                if let Some(entry) = entry {
                    item["entryKey"] = json!(entry);
                }
                let role = text(&msg["role"]);
                let model = nonempty(&msg["model"]);
                if role == "user" {
                    add(&mut s, "userMessageCount", 1.);
                    item["userMessageCount"] = json!(1);
                    last_user = time;
                    let content = array(&msg["content"])
                        .iter()
                        .filter(|c| c["type"] == "text")
                        .filter_map(|c| nonempty(&c["text"]))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let hits = detect_rage(&content).map(|(word,group)| json!({"word":word,"group":group,"hour":time.map_or(-1,|t|i32::from(hour(t))),"model":current_model,"msgIndex":s["userMessageCount"]})).collect::<Vec<_>>();
                    if !hits.is_empty() {
                        rage.extend(hits.iter().cloned());
                        item["rageHits"] = json!(hits);
                    }
                } else if role == "assistant" {
                    add(&mut s, "assistantMessageCount", 1.);
                    item["assistantMessageCount"] = json!(1);
                    if let Some(model) = model {
                        last_model = Some(model);
                        if s["models"][model].is_null() {
                            s["models"][model] = model_usage();
                        }
                        add(&mut s["models"][model], "count", 1.);
                        item["models"] = json!({(model):{"count":1,"tokens":0,"cost":0}});
                    }
                    if let Some(provider) = nonempty(&msg["provider"]) {
                        add(&mut s["providers"], provider, 1.);
                        item["providers"] = json!({(provider):1});
                    }
                    if let (Some(t), Some(user)) = (time, last_user) {
                        response_times.push((t - user).max(0));
                        last_user = None;
                    }
                    if let Some(usage) = msg.get("usage").filter(|usage| !usage.is_null()) {
                        let mut tokens = totals();
                        let mut cost = totals();
                        let mut sum = 0.;
                        for k in ["input", "output", "cacheRead", "cacheWrite"] {
                            let n = number(&usage[k]);
                            sum += n;
                            tokens[k] = json!(n);
                            cost[k] = json!(number(&usage["cost"][k]));
                        }
                        let total = usage["totalTokens"].as_f64().unwrap_or(sum);
                        let total_cost = number(&usage["cost"]["total"]);
                        tokens["total"] = json!(total);
                        cost["total"] = json!(total_cost);
                        add_numbers(&mut s["tokenUsage"], &tokens);
                        add_numbers(&mut s["cost"], &cost);
                        item["tokenUsage"] = tokens;
                        item["cost"] = cost;
                        if let Some(model) = model {
                            add(&mut s["models"][model], "tokens", total);
                            add(&mut s["models"][model], "cost", total_cost);
                            item["models"] =
                                json!({(model):{"count":1,"tokens":total,"cost":total_cost}});
                        }
                    }
                    if let Some(stop) = nonempty(&msg["stopReason"]) {
                        add(&mut s["stopReasons"], stop, 1.);
                        item["stopReasons"] = json!({(stop):1});
                        if stop.to_lowercase().contains("interrupt") {
                            interruptions += 1;
                        }
                    }
                }
                let caller = if role == "assistant" { model } else { None }
                    .or(last_model)
                    .unwrap_or(current_model);
                let mut message_tools = json!({});
                let mut tool_count = 0;
                for part in array(&msg["content"]) {
                    if part["type"] == "toolCall"
                        && let Some(name) = nonempty(&part["name"])
                    {
                        tool_count += 1;
                        add(&mut message_tools, name, 1.);
                        add(&mut s["toolUsage"], name, 1.);
                        if role == "assistant"
                            && let (Some(id), Some(model)) = (nonempty(&part["id"]), model)
                        {
                            model_by_call.insert(id, model);
                        }
                        tool_signals(name, part, &mut files, &mut language_counts, &mut git);
                    }
                    if part["type"] == "toolResult" && part["isError"] == true {
                        record_error(
                            &mut s,
                            &mut item,
                            &mut tool_errors,
                            nonempty(&part["name"]),
                            caller,
                        );
                    }
                }
                if tool_count != 0 {
                    item["toolCallCount"] = json!(tool_count);
                    item["toolUsage"] = message_tools;
                    add(&mut s, "toolCallCount", f64::from(tool_count));
                }
                if role == "toolResult" && msg["isError"] == true {
                    let model = nonempty(&msg["toolCallId"])
                        .and_then(|id| model_by_call.get(id).copied())
                        .unwrap_or(caller);
                    record_error(
                        &mut s,
                        &mut item,
                        &mut tool_errors,
                        nonempty(&msg["toolName"]),
                        model,
                    );
                }
                if let Some(calls) = msg["toolCalls"].as_array() {
                    add(&mut s, "toolCallCount", calls.len() as f64);
                    add(&mut item, "toolCallCount", calls.len() as f64);
                    for call in calls {
                        if let Some(name) = nonempty(&call["name"]) {
                            add(&mut item["toolUsage"], name, 1.);
                            add(&mut s["toolUsage"], name, 1.);
                            tool_signals(name, call, &mut files, &mut language_counts, &mut git);
                        }
                    }
                }
                for result in array(&msg["toolResults"]) {
                    if result["isError"] == true {
                        record_error(
                            &mut s,
                            &mut item,
                            &mut tool_errors,
                            nonempty(&result["name"]),
                            caller,
                        );
                    }
                }
                activity.push(item);
            }
            _ => {}
        }
    }
    if !had_timestamp {
        return None;
    }
    if s["id"] == "" {
        let name = basename(source);
        let end = name.len().saturating_sub(6);
        s["id"] = json!(if name
            .get(end..)
            .is_some_and(|ext| ext.eq_ignore_ascii_case(".jsonl"))
        {
            &name[..end]
        } else {
            name
        });
    }
    if let Some(cwd) = nonempty(&s["cwd"]) {
        s["projectName"] = json!(basename(cwd));
    }
    s["startTime"] = json!(start.and_then(iso));
    s["endTime"] = json!(end.and_then(iso));
    s["duration"] = json!(start.zip(end).map(|(a, b)| duration(a, b)));
    s["messageCount"] = json!(number(&s["userMessageCount"]) + number(&s["assistantMessageCount"]));
    s["hasError"] = json!(number(&s["toolCallErrors"]) > 0.);
    felan_json::order_keys(&mut s["models"]);
    let mut model_scores = entries(&s["models"]).collect::<Vec<_>>();
    model_scores.sort_by(|(_, a), (_, b)| {
        number(&b["tokens"])
            .total_cmp(&number(&a["tokens"]))
            .then(number(&b["count"]).total_cmp(&number(&a["count"])))
    });
    metadata["primaryModel"] = json!(
        model_scores
            .first()
            .map_or(current_model, |(model, _)| model.as_str())
    );
    metadata["responseTimesMs"] = json!(response_times);
    if let Some(first) = response_times.first() {
        metadata["avgResponseTimeMs"] = json!(
            (response_times.iter().sum::<i64>() as f64 / response_times.len() as f64 + 0.5).floor()
        );
        metadata["firstResponseTimeMs"] = json!(first);
    }
    let mut files = files.into_iter().collect::<Vec<_>>();
    files.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    metadata["activityByHour"] = active_hours;
    metadata["filesMentioned"] = json!(files);
    metadata["languageCounts"] = language_counts;
    metadata["gitActivity"] = git;
    metadata["toolErrorsByName"] = tool_errors;
    metadata["userInterruptions"] = json!(interruptions);
    s["metadata"] = metadata;
    s["activity"] = json!(activity);
    s["rageHits"] = json!(rage);
    felan_json::order_keys(&mut s);
    Some(s)
}

fn record_error(
    session: &mut Value,
    item: &mut Value,
    errors: &mut Value,
    tool: Option<&str>,
    model: &str,
) {
    add(session, "toolCallErrors", 1.);
    add(item, "toolCallErrors", 1.);
    add(errors, tool.unwrap_or("unknown"), 1.);
    for scope in [session, item] {
        if scope["models"][model].is_null() {
            scope["models"][model] = model_usage();
        }
        add(&mut scope["models"][model], "toolErrors", 1.);
    }
}
fn basename(value: &str) -> &str {
    value
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(value)
}
fn duration(start: i64, end: i64) -> f64 {
    (((end - start) as f64 / 60000.) + 0.5).floor().max(1.)
}
pub(crate) fn detect_rage(text: &str) -> impl Iterator<Item = (String, &'static str)> {
    let lower = text.to_lowercase();
    RAGE.find_iter(&lower)
        .filter_map(|m| {
            let word = m.as_str();
            let group = WORD_GROUPS
                .into_iter()
                .find(|(_, words)| words.split('|').any(|w| w == word))?
                .0;
            Some((word.to_owned(), group))
        })
        .collect::<Vec<_>>()
        .into_iter()
}
fn tool_signals(
    name: &str,
    tool: &Value,
    files: &mut BTreeSet<String>,
    counts: &mut Value,
    git: &mut Value,
) {
    for arg in ["input", "args", "arguments"] {
        let value = &tool[arg];
        collect_files(value, "", files, counts);
        if name.eq_ignore_ascii_case("bash")
            && let Some(command) = value["command"].as_str()
        {
            for (pattern, key) in GIT
                .iter()
                .zip(["commits", "pushes", "statusChecks", "diffs"])
            {
                if pattern.is_match(command) {
                    add(git, key, 1.);
                }
            }
        }
    }
}
fn collect_files(value: &Value, key: &str, files: &mut BTreeSet<String>, counts: &mut Value) {
    match value {
        Value::String(s)
            if [
                "path",
                "file",
                "files",
                "filepath",
                "file_path",
                "notebook_path",
                "outputpath",
                "output_path",
            ]
            .iter()
            .any(|k| k.eq_ignore_ascii_case(key))
                && !s.contains('\n')
                && s.encode_utf16().count() <= 500 =>
        {
            let trimmed = s.trim();
            if let Some(ext) = Path::new(trimmed).extension().and_then(|s| s.to_str()) {
                files.insert(trimmed.into());
                let ext = ext.to_ascii_lowercase();
                let lang = match ext.as_str() {
                    "ts" | "tsx" => "TypeScript",
                    "js" | "jsx" => "JavaScript",
                    "json" => "JSON",
                    "md" => "Markdown",
                    "py" => "Python",
                    "go" => "Go",
                    "rs" => "Rust",
                    "css" => "CSS",
                    "html" => "HTML",
                    "sql" => "SQL",
                    _ => return,
                };
                add(counts, lang, 1.);
            }
        }
        Value::Array(values) => {
            for item in values {
                collect_files(item, key, files, counts);
            }
        }
        Value::Object(props) => {
            for (key, val) in props {
                if key != "command" {
                    collect_files(val, key, files, counts);
                }
            }
        }
        _ => {}
    }
}

pub(crate) fn slice(session: &Value, start: Option<i64>, end: i64) -> Option<Value> {
    let activity = array(&session["activity"])
        .iter()
        .filter(|item| {
            nonempty(&item["timestamp"])
                .and_then(millis)
                .is_some_and(|t| start.is_none_or(|s| t >= s) && t < end)
        })
        .collect::<Vec<_>>();
    let first = &activity.first()?["timestamp"];
    let last = &activity.last()?["timestamp"];
    let mut sliced = Value::Object(
        entries(session)
            .map(|(key, value)| {
                (
                    key.clone(),
                    if key == "activity" {
                        Value::Null
                    } else {
                        value.clone()
                    },
                )
            })
            .collect(),
    );
    sliced["startTime"] = first.clone();
    sliced["endTime"] = last.clone();
    sliced["duration"] = json!(duration(millis(text(first))?, millis(text(last))?));
    for key in TOTAL_FIELDS {
        sliced[key] = json!(0);
    }
    sliced["tokenUsage"] = totals();
    sliced["cost"] = totals();
    for key in [
        "models",
        "providers",
        "thinkingLevels",
        "toolUsage",
        "stopReasons",
    ] {
        sliced[key] = json!({});
    }
    let mut rage = Vec::new();
    for item in &activity {
        for key in TOTAL_FIELDS {
            if key != "messageCount" {
                add(&mut sliced, key, number(&item[key]));
            }
        }
        add(
            &mut sliced,
            "messageCount",
            number(&item["userMessageCount"]) + number(&item["assistantMessageCount"]),
        );
        for key in SUM_FIELDS {
            add_numbers(&mut sliced[key], &item[key]);
        }
        add_models(&mut sliced["models"], &item["models"]);
        rage.extend(array(&item["rageHits"]).iter().cloned());
    }
    sliced["hasError"] = json!(number(&sliced["toolCallErrors"]) > 0.);
    sliced["rageHits"] = json!(rage);
    sliced["activity"] = json!(activity);
    felan_json::order_keys(&mut sliced);
    Some(sliced)
}

pub(crate) fn merge(sessions: Vec<Value>, id: &str) -> Option<Value> {
    let mut sessions = sessions.into_iter();
    let mut merged = sessions.next()?;
    merged["id"] = json!(id);
    merged["agentSessionCount"] = json!(merged["agentSessionCount"].as_f64().unwrap_or(1.));
    let combine = sessions.len() > 0;
    for session in sessions {
        add(
            &mut merged,
            "agentSessionCount",
            session["agentSessionCount"].as_f64().unwrap_or(1.),
        );
        let start = millis(text(&merged["startTime"]))?.min(millis(text(&session["startTime"]))?);
        let end = millis(text(&merged["endTime"]))?.max(millis(text(&session["endTime"]))?);
        merged["startTime"] = json!(iso(start));
        merged["endTime"] = json!(iso(end));
        merged["duration"] = json!(duration(start, end));
        for key in TOTAL_FIELDS {
            add(&mut merged, key, number(&session[key]));
        }
        for key in SUM_FIELDS {
            add_numbers(&mut merged[key], &session[key]);
        }
        add_models(&mut merged["models"], &session["models"]);
        if session["hasError"] == true {
            merged["hasError"] = json!(true);
        }
        for key in ["rageHits", "activity"] {
            if let Some(array) = merged[key].as_array_mut() {
                array.extend(self::array(&session[key]).iter().cloned());
            }
        }
    }
    if combine && let Some(activity) = merged["activity"].as_array_mut() {
        activity.sort_by_cached_key(|a| millis(text(&a["timestamp"])));
    }
    felan_json::order_keys(&mut merged);
    Some(merged)
}

#[cfg(test)]
pub(crate) fn wordlist() -> impl Iterator<Item = (&'static str, &'static str)> {
    WORD_GROUPS
        .into_iter()
        .flat_map(|(group, words)| words.split('|').map(move |word| (word, group)))
}
