use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
pub fn encode_history_cursor(session: &str, rev: i64, branch: &str, end: usize) -> String {
    URL_SAFE_NO_PAD.encode(to_string(&json!([session, rev, branch, end])))
}
fn cursor(text: &str, session: &str, revision: i64, branch: &str) -> Option<usize> {
    let text = text
        .split('=')
        .next()?
        .bytes()
        .filter_map(|b| match b {
            b'+' => Some(b'-'),
            b'/' => Some(b'_'),
            b'-' | b'_' => Some(b),
            b if b.is_ascii_alphanumeric() => Some(b),
            _ => None,
        })
        .collect::<Vec<_>>();
    let b = URL_SAFE_NO_PAD.decode(text).ok()?;
    let a = felan_json::parse(std::str::from_utf8(&b).ok()?).ok()?;
    if !a.is_array() || a[0] != session || a[1] != revision || a[2] != branch {
        return None;
    }
    let n = a[3].as_f64()?;
    (n >= 0. && n.fract() == 0. && n <= 9007199254740991.).then_some(n as usize)
}
impl SessionProjection {
    pub fn history(
        &mut self,
        view: &SessionView,
        revision: i64,
        token: Option<&str>,
        limit: usize,
    ) -> Result<Value> {
        if !(1..=limits::PAGE_ENTRIES).contains(&limit) {
            return Err(invalid("Invalid history page limit."));
        }
        let branch = view.branch(&self.id).to_owned();
        let entries = view.branch_entries();
        let mut end = entries.len();
        if let Some(token) = token.filter(|s| !s.is_empty()) {
            end = cursor(token, &self.id, revision, &branch)
                .filter(|n| *n <= end)
                .ok_or_else(|| Error::new("resync_required", "resync_required"))?;
        }
        let mut page = vec![];
        let mut bytes = 0;
        while end > 0 && page.len() < limit {
            let (m, n) = self.message(entries[end - 1]);
            if bytes + n > limits::PAGE_BYTES / 2 {
                if page.is_empty() {
                    return Err(invalid(
                        "A transcript entry exceeds the history page budget.",
                    ));
                }
                break;
            }
            page.push(m);
            bytes += n;
            end -= 1;
        }
        page.reverse();
        let mut h = json!({"revision":revision,"branch":branch,"entries":page});
        if end > 0 {
            h["cursor"] = json!(encode_history_cursor(&self.id, revision, &branch, end));
        }
        Ok(h)
    }
    pub fn snapshot(
        &mut self,
        view: &SessionView,
        store: &mut ControlStore,
        extras: &Value,
    ) -> Result<Value> {
        self.refresh(view, store)?;
        let m = store.session_metadata(&self.id)?;
        if m["model"].is_null() || m["thinking"].is_null() {
            return Err(invalid(
                "Session has no selected model; select an available model before attaching.",
            ));
        }
        let history = self.history(
            view,
            m["revision"].as_i64().unwrap_or_default(),
            None,
            limits::PAGE_ENTRIES,
        )?;
        let mut v = json!({"session":self.id,"root":m["root"]});
        if let Some(p) = m["parent"].as_str().filter(|s| !s.is_empty()) {
            v["parent"] = json!(p)
        }
        for key in ["revision", "cwd", "title", "state", "residency"] {
            v[key] = m[key].clone()
        }
        v["branch"] = history["branch"].clone();
        v["history"] = history;
        for key in ["model", "thinking", "run"] {
            v[key] = m[key].clone()
        }
        v["queue"] = self.queue.published.clone();
        v["policy"] = m["policy"].clone();
        v["catalog"] = view.catalog.as_ref().clone();
        if let Some(extra) = extras.as_object() {
            for (k, val) in extra {
                v[k] = val.clone()
            }
        }
        v["tools"] = json!(self.tools.values().collect::<Vec<_>>());
        v["presentation"] = json!(self.presentations());
        if let Some(g) = self.generation.as_deref().filter(|s| !s.is_empty()) {
            v["executionsGeneration"] = json!(g)
        }
        v["activeStreams"]=Value::Array(self.streams.iter().map(|(id,st)|json!({"id":id,"message":st.message,"kind":st.kind,"text":st.text,"offset":st.offset})).collect());
        v["completionOnlyStreams"] = json!(self.completion.values().collect::<Vec<_>>());
        bound_snapshot(wire::trim_snapshot_lists(&v)?, limits::PAGE_BYTES / 2)
    }
}
pub fn bound_snapshot(mut v: Value, budget: usize) -> Result<Value> {
    if budget == 0 || budget as u64 > 9007199254740991 {
        return Err(invalid("Invalid snapshot byte budget."));
    }
    let mut used = size(&v);
    if used <= budget {
        return Ok(v);
    }
    let tools = v["tools"]
        .as_array_mut()
        .ok_or_else(|| invalid("Invalid snapshot tools."))?;
    for t in tools {
        if used <= budget {
            break;
        }
        if t["state"] == "running" || s(&t["output"]).is_empty() {
            continue;
        }
        let before = size(t);
        let output = std::mem::replace(&mut t["output"], json!(""));
        t["truncated"] = json!(true);
        used = used - before + size(t);
        let prefix = message::encoded_prefix(s(&output), budget.saturating_sub(used));
        used += felan_json::encoded_string_len(prefix) - 2;
        t["output"] = json!(prefix);
    }
    if used > budget && !arr(&v["history"]["entries"]).is_empty() {
        let session = s(&v["session"]).to_owned();
        let rev = v["revision"].as_i64().unwrap_or_default();
        let branch = s(&v["branch"]).to_owned();
        let err = || invalid("Invalid snapshot history cursor.");
        let h = &mut v["history"];
        let start = match h["cursor"].as_str().filter(|s| !s.is_empty()) {
            None => 0,
            Some(t) => cursor(t, &session, rev, &branch).ok_or_else(err)?,
        };
        let outside = used - size(h);
        let a = std::mem::replace(&mut h["entries"], Value::Array(Vec::new()));
        let mut entry_bytes = size(&a) - 2;
        let Value::Array(entries) = a else {
            unreachable!("The history entries were checked above.");
        };
        let mut entries = VecDeque::from(entries);
        let mut end = start;
        while used > budget
            && let Some(e) = entries.pop_front()
        {
            entry_bytes -= size(&e) + usize::from(!entries.is_empty());
            end += 1;
            if end as u64 > 9007199254740991 {
                return Err(err());
            }
            h["cursor"] = json!(encode_history_cursor(&session, rev, &branch, end));
            used = outside + size(h) + entry_bytes;
        }
        h["entries"] = Value::Array(entries.into());
    }
    if used > budget {
        let tools = v["tools"]
            .as_array_mut()
            .ok_or_else(|| invalid("Invalid snapshot tools."))?;
        let mut count = tools.len();
        tools.retain(|t| {
            if used > budget && t["state"] != "running" {
                used -= size(t) + usize::from(count > 1);
                count -= 1;
                false
            } else {
                true
            }
        });
    }
    Ok(v)
}
