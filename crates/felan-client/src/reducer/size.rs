use super::{StreamAction, byte_len, completion_marker, counter, items, string, trim, upsert};
use felan_json::encoded_string_len;
use felan_protocol::{code_point_length, limits};
use serde_json::{Value, json};

fn collection_len(parts: impl IntoIterator<Item = usize>) -> usize {
    let mut parts = parts.into_iter();
    let Some(first) = parts.next() else { return 2 };
    2 + first + parts.map(|len| 1 + len).sum::<usize>()
}

fn object_len(object: &Value, fields: &[(&str, usize)]) -> usize {
    let unchanged = object
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| !fields.iter().any(|(field, _)| key == field))
        .map(|(key, value)| encoded_string_len(key) + 1 + byte_len(value));
    let changed = fields
        .iter()
        .map(|(key, len)| encoded_string_len(key) + 1 + len);
    collection_len(unchanged.chain(changed))
}

fn retained_len(rows: &Value, key: &str, not: &Value) -> usize {
    collection_len(
        items(rows)
            .iter()
            .filter(|row| row[key] != *not)
            .map(byte_len),
    )
}

fn stream_len(snapshot: &Value, update: &Value, action: StreamAction) -> usize {
    let stream = &update["stream"];
    let active = items(&snapshot["activeStreams"]);
    match action {
        StreamAction::CompletionOnly => {
            let marker = completion_marker(stream, "lost");
            let mut complete: Vec<_> = items(&snapshot["completionOnlyStreams"]).iter().collect();
            upsert(&mut complete, &marker, "id");
            object_len(
                snapshot,
                &[
                    (
                        "activeStreams",
                        retained_len(&snapshot["activeStreams"], "id", &stream["id"]),
                    ),
                    (
                        "completionOnlyStreams",
                        collection_len(complete.into_iter().map(byte_len)),
                    ),
                ],
            )
        }
        StreamAction::Text { position, append } => {
            let delta = string(&update["text"]);
            let prefix = position
                .filter(|_| append)
                .map_or("", |i| string(&active[i]["text"]));
            let offset = json!(counter(&stream["offset"]) + code_point_length(delta) as u64);
            let text_len = encoded_string_len(prefix) + encoded_string_len(delta) - 2;
            let row = object_len(stream, &[("offset", byte_len(&offset)), ("text", text_len)]);
            let rows = active
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    if Some(i) == position {
                        row
                    } else {
                        byte_len(v)
                    }
                })
                .chain(position.is_none().then_some(row));
            object_len(snapshot, &[("activeStreams", collection_len(rows))])
        }
    }
}

pub(super) fn after_update(
    snapshot: &Value,
    update: &Value,
    action: Option<StreamAction>,
) -> usize {
    if let Some(action) = action {
        return stream_len(snapshot, update, action);
    }
    let change = &update["change"];
    let kind = string(&change["type"]);
    let revision = byte_len(&update["rev"]);
    let mut fields = Vec::with_capacity(8);
    fields.push(("revision", revision));
    let history = if kind == "branch.updated" {
        &change["history"]
    } else {
        &snapshot["history"]
    };
    let history_len = if kind == "message.completed" {
        let mut entries: Vec<_> = items(&history["entries"]).iter().collect();
        upsert(&mut entries, &change["message"], "id");
        let kept = &entries[entries.len().saturating_sub(limits::PAGE_ENTRIES)..];
        object_len(
            history,
            &[
                ("revision", revision),
                (
                    "entries",
                    collection_len(kept.iter().copied().map(byte_len)),
                ),
            ],
        )
    } else {
        object_len(history, &[("revision", revision)])
    };
    fields.push(("history", history_len));

    for key in ["tools", "processes", "children"] {
        let old = items(&snapshot[key]);
        let item = match (key, kind) {
            ("tools", "tool.updated") => Some((&change["tool"], "id")),
            ("processes", "process.updated") => Some((&change["process"], "id")),
            ("children", "child.updated") => Some((&change["child"], "session")),
            _ => None,
        };
        if item.is_none() && old.len() <= limits::PAGE_ENTRIES {
            continue;
        }
        let mut rows: Vec<_> = old.iter().collect();
        if let Some((item, id)) = item {
            if key == "processes" {
                rows.retain(|previous| previous[id] != item[id]);
                rows.push(item);
            } else {
                upsert(&mut rows, item, id);
            }
        }
        trim(&mut rows, key);
        fields.push((key, collection_len(rows.into_iter().map(byte_len))));
    }

    match kind {
        "message.completed" => {
            for key in ["activeStreams", "completionOnlyStreams"] {
                fields.push((
                    key,
                    retained_len(&snapshot[key], "message", &change["message"]["id"]),
                ));
            }
        }
        "branch.updated" => {
            fields.push(("activeStreams", 2));
            fields.push(("completionOnlyStreams", 2));
        }
        "stream.completion_only" => {
            let stream = &change["stream"];
            let marker = completion_marker(stream, string(&stream["reason"]));
            let mut complete: Vec<_> = items(&snapshot["completionOnlyStreams"]).iter().collect();
            upsert(&mut complete, &marker, "id");
            fields.push((
                "activeStreams",
                retained_len(&snapshot["activeStreams"], "id", &stream["id"]),
            ));
            fields.push((
                "completionOnlyStreams",
                collection_len(complete.into_iter().map(byte_len)),
            ));
        }
        "interaction.requested" | "presentation.updated" => {
            let (key, value) = if kind == "interaction.requested" {
                ("interactions", &change["interaction"])
            } else {
                ("presentation", &change["presentation"])
            };
            let mut rows: Vec<_> = items(&snapshot[key]).iter().collect();
            upsert(&mut rows, value, "id");
            fields.push((key, collection_len(rows.into_iter().map(byte_len))));
        }
        "interaction.resolved" => fields.push((
            "interactions",
            retained_len(
                &snapshot["interactions"],
                "id",
                &change["interaction"]["id"],
            ),
        )),
        "presentation.removed" => fields.push((
            "presentation",
            retained_len(&snapshot["presentation"], "id", &change["id"]),
        )),
        _ => {}
    }
    fields.extend(
        super::replacement_fields(kind)
            .iter()
            .map(|&(field, key)| (field, byte_len(&change[key]))),
    );
    object_len(snapshot, &fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_matches_a_materialized_candidate() {
        let history: Vec<_> = (0..limits::PAGE_ENTRIES)
            .map(|i| json!({"id":i,"text":"é\n\""}))
            .collect();
        let tools: Vec<_> = (0..limits::PAGE_ENTRIES)
            .map(|i| json!({"id":i,"state":if i == 0 {"running"} else {"done"}}))
            .collect();
        let snapshot = json!({
            "revision": 9,
            "history":{"revision":9,"entries":history},
            "tools":tools,"processes":[{"id":"p","state":"done"}],"children":[],
            "activeStreams":[{"id":"s","message":0,"kind":"assistant","text":"é\u{001f}","offset":2}],
            "completionOnlyStreams":[],"interactions":[{"id":"i","summary":"短"}],
            "presentation":[{"id":"p","kind":"status","text":"hello"}]
        });
        let check = |update: Value, action| {
            let expected = after_update(&snapshot, &update, action);
            let mut candidate = snapshot.clone();
            let kind = update["change"]["type"].clone();
            super::super::apply_live(&mut candidate, update, action);
            assert_eq!(expected, felan_json::to_string(&candidate).len(), "{kind}");
        };
        for change in [
            json!({"type":"message.completed","message":{"id":0,"text":"short"}}),
            json!({"type":"message.completed","message":{"id":"new","text":"longer 短"}}),
            json!({"type":"branch.updated","branch":"B","history":{"entries":[],"revision":21}}),
            json!({"type":"tool.updated","tool":{"id":"t","state":"running"}}),
            json!({"type":"process.updated","process":{"id":"p","state":"running"}}),
            json!({"type":"child.updated","child":{"session":"child","run":{"state":"waiting"}}}),
            json!({"type":"interaction.requested","interaction":{"id":"i","summary":"response"}}),
            json!({"type":"interaction.resolved","interaction":{"id":"i"}}),
            json!({"type":"presentation.updated","presentation":{"id":"p","text":"changed"}}),
            json!({"type":"presentation.removed","id":"p"}),
            json!({"type":"stream.completion_only","stream":{"message":0,"id":"s","kind":"assistant","reason":"limit"}}),
            json!({"type":"metadata.updated","title":"短\n","state":"open","residency":"warm"}),
            json!({"type":"model.updated","model":{"provider":"v","id":"m"},"thinking":"off"}),
            json!({"type":"executions.changed","generation":"new"}),
            json!({"type":"catalog.updated","catalog":{}}),
            json!({"type":"policy.updated","policy":{"effective":"host-default"}}),
            json!({"type":"run.updated","run":{"state":"idle"}}),
            json!({"type":"queue.updated","queue":[]}),
        ] {
            check(json!({"rev":10,"change":change}), None);
        }
        for (id, offset, action) in [
            (
                "new",
                0,
                StreamAction::Text {
                    position: None,
                    append: false,
                },
            ),
            (
                "s",
                0,
                StreamAction::Text {
                    position: Some(0),
                    append: false,
                },
            ),
            (
                "s",
                8,
                StreamAction::Text {
                    position: Some(0),
                    append: true,
                },
            ),
            ("s", 8, StreamAction::CompletionOnly),
        ] {
            check(
                json!({"stream":{"id":id,"message":0,"kind":"assistant","offset":offset},"text":"🙂\n\"\\"}),
                Some(action),
            );
        }
    }
}
