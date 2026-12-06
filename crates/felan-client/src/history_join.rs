use serde_json::Value;

pub fn join_older_history(
    mut older: Vec<Value>,
    retained: &mut Vec<Value>,
    seam: Option<&str>,
) -> bool {
    if let Some(through) = older.last().and_then(entry_id)
        && let Some(overlap) = retained
            .iter()
            .position(|row| entry_id(row) == Some(through))
    {
        older.extend(retained.drain(overlap + 1..));
    } else if seam.map_or_else(
        || retained.is_empty(),
        |id| retained.iter().any(|row| entry_id(row) == Some(id)),
    ) {
        older.append(retained);
    } else {
        return false;
    }
    *retained = older;
    true
}

pub fn retain_live_history(retained: &mut Vec<Value>, live: &[Value], branch_changed: bool) {
    let last = retained.last().and_then(entry_id);
    if let Some(overlap) =
        last.and_then(|id| live.iter().rposition(|row| entry_id(row) == Some(id)))
    {
        for (old, current) in retained.iter_mut().rev().zip(live[..=overlap].iter().rev()) {
            if entry_id(old) != entry_id(current) {
                break;
            }
            if old != current {
                old.clone_from(current);
            }
        }
        retained.extend_from_slice(&live[overlap + 1..]);
    } else {
        if branch_changed {
            retained.clear();
        }
        retained.extend_from_slice(live);
    }
}

fn entry_id(message: &Value) -> Option<&str> {
    message["entryId"].as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_history_joins() {
        let cases = felan_json::parse(include_str!("history_join/cases.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let older = case["older"].as_array().unwrap().clone();
            let mut retained = case["retained"].as_array().unwrap().clone();
            let joined = join_older_history(older, &mut retained, case["seam"].as_str());
            let actual = if joined {
                Value::Array(retained)
            } else {
                Value::Null
            };
            assert_eq!(actual, case["expected"], "{}", case["name"]);
        }
    }
}
