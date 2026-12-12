use crate::Table::{Continuations, Interactions, Requests, Resources, Sessions};
use crate::{
    indexed::{Draft, Link},
    store::{metadata_copy, retain_until, written_at},
    *,
};
use indexmap::{IndexMap, IndexSet};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

type Commit = Result<ControlCommit<Value>>;
pub type BeforeAdmission<'a> = &'a mut dyn FnMut(&IndexMap<String, i64>) -> Result<()>;
fn tombstone(draft: &mut Draft<'_>, id: &str, now: i64) -> Result<()> {
    let s = draft.edit(Sessions, id)?;
    s["deletedAt"] = json!(now);
    s["state"] = json!("closed");
    s["residency"] = json!("evicted");
    s["run"]["state"] = json!("idle");
    *draft.edit_projections(id)? = json!([]);
    Ok(())
}
fn live(s: &Value) -> Result<()> {
    if s.get("deletedAt").is_some() {
        Err(missing("Session was deleted."))
    } else {
        Ok(())
    }
}
fn touch(t: &mut IndexSet<String>, i: &Value) {
    if let Some(id) = i["scope"]["session"].as_str() {
        t.insert(id.into());
    }
}
fn pending(i: &Value) -> Result<()> {
    if matches!(string(&i["state"]), "waiting" | "deferred") {
        Ok(())
    } else {
        Err(resolved("Interaction already resolved."))
    }
}
fn canonical(v: &Value, out: &mut String) {
    match v {
        Value::Array(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(v, out);
            }
            out.push(']');
        }
        Value::Object(o) => {
            let mut fields: Vec<_> = o.iter().collect();
            fields.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, (k, v)) in fields.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                felan_json::write_string(out, k);
                out.push(':');
                canonical(v, out);
            }
            out.push('}');
        }
        _ => out.push_str(&felan_json::to_string(v)),
    }
}
fn identity(r: &Value) -> Value {
    let mut payload = json!({"op":r["op"],"params":r["params"]});
    if let Some(s) = r.get("session") {
        payload["session"] = s.clone();
    }
    let mut text = String::new();
    canonical(&payload, &mut text);
    json!({"sha256":digest(&text),"bytes":text.len()})
}
fn verify_identity(p: &dyn Protocol, r: &Value, params: Value) -> Result<bool> {
    let mut e = json!({"v":1,"id":r["id"],"op":r["op"],"params":params});
    if let Some(s) = r.get("session") {
        e["session"] = s.clone();
    }
    Ok(identity(&p.client_envelope(&e)?) == r["identity"])
}
impl ControlStore {
    pub fn create_session(&mut self, mut input: Value) -> Commit {
        let now = self.time()?;
        let o = input
            .as_object_mut()
            .ok_or_else(|| invalid("Schema validation failed"))?;
        o.insert("revision".into(), json!(0));
        o.insert("updatedAt".into(), json!(now));
        let mut session = schema::parse_row("sessions", &input)?;
        if session.get("deletedAt").is_some() {
            return Err(invalid("Only explicit deletion can create a tombstone."));
        }
        let path = self
            .file
            .owner
            .assert_owns_path(Path::new(string(&session["piPath"])))?;
        session["piPath"] = json!(path);
        session["projections"] = json!([]);
        let at = written_at(string(&session["piPath"]))
            .unwrap_or(now)
            .min(now);
        session["activityAt"] = json!(at);
        if self.state.get(Sessions, string(&session["id"])).is_some()
            || self
                .state
                .linked(Link::Path, string(&session["piPath"]))
                .next()
                .is_some()
        {
            return Err(conflict(
                "Session identity or transcript path is already registered.",
            ));
        }
        let id = string(&session["id"]).to_owned();
        self.change_session(&id, |s, t, _| {
            s.insert(Sessions, Arc::new(session))?;
            s.activity(&id, at);
            t.insert(id.clone());
            Ok(())
        })
    }
    pub fn update_session(&mut self, id: &str, patch: Value) -> Commit {
        self.assert_current()?;
        let old = self.state.find(Sessions, id)?;
        live(old)?;
        let mut metadata = metadata_copy(old);
        for (k, v) in patch
            .as_object()
            .ok_or_else(|| invalid("Schema validation failed"))?
        {
            metadata[k] = v.clone();
        }
        let mut next = schema::parse_row("sessions", &metadata)?;
        next["projections"] = old["projections"].clone();
        if felan_json::to_string(&old["policy"]) != felan_json::to_string(&next["policy"])
            && num(&next["policy"]["generation"]) <= num(&old["policy"]["generation"])
        {
            return Err(invalid("A policy change must advance its generation."));
        }
        let active = next["run"]["state"] == "running" && next["run"]["id"] != old["run"]["id"];
        self.change_session(id, |s, t, n| {
            if next["id"] != id {
                return Err(crate::store::not_found(Sessions));
            }
            s.replace(Sessions, id, next)?;
            if active {
                s.activity(id, n);
            }
            t.insert(id.into());
            Ok(())
        })
    }
    pub fn discard_draft(&mut self, id: &str) -> Commit {
        self.change_session(id, |s, t, n| {
            let row = s.find(Sessions, id)?;
            if row["draft"] != true || row.get("deletedAt").is_some() {
                return Err(invalid("Only an unused draft can be discarded."));
            }
            tombstone(s, id, n)?;
            t.insert(id.into());
            Ok(())
        })
    }
    pub fn interrupt_session_run(&mut self, id: &str, run_id: &str) -> Commit {
        self.change_session(id, |s, t, _| {
            let r = s.edit(Sessions, id)?;
            if r["state"] != "open"
                || r.get("deletedAt").is_some()
                || run_id.is_empty()
                || r["run"]["id"] != run_id
            {
                return Err(conflict("Run identity changed before interruption."));
            }
            if r["run"]["state"] != "interrupted" {
                r["run"]["state"] = json!("interrupted");
                t.insert(id.into());
            }
            Ok(())
        })
    }
    pub fn evict_held_session(&mut self, id: &str) -> Commit {
        self.change_session(id, |s, t, _| {
            let r = s.edit(Sessions, id)?;
            live(r)?;
            if r["state"] != "open" || !matches!(string(&r["run"]["state"]), "running" | "waiting")
            {
                return Err(invalid(
                    "Only an open session with a held run is evicted with its run.",
                ));
            }
            if r["residency"] != "evicted" {
                r["residency"] = json!("evicted");
                t.insert(id.into());
            }
            Ok(())
        })
    }
    pub fn transition_session_for_safety(&mut self, id: &str, transition: &str) -> Commit {
        if !matches!(transition, "cancelling" | "idle" | "closed" | "evicted") {
            return Err(invalid("Unknown safety transition."));
        }
        self.change_session(id, |s, t, _| {
            let r = s.edit(Sessions, id)?;
            live(r)?;
            let active = matches!(
                string(&r["run"]["state"]),
                "running" | "waiting" | "cancelling"
            );
            if transition == "cancelling"
                && (r["state"] != "open" || !active || r["run"]["id"].is_null())
            {
                return Err(invalid(
                    "Cancellation requires an existing active open run.",
                ));
            }
            if matches!(transition, "closed" | "evicted") && active {
                return Err(invalid("Settle the active run before closing or evicting."));
            }
            if transition == "idle" && r["state"] == "closed" && r["run"]["state"] != "idle" {
                return Err(invalid("A closed session cannot settle a new run."));
            }
            let run = match transition {
                "cancelling" => "cancelling",
                "idle" | "closed" => "idle",
                _ => string(&r["run"]["state"]),
            };
            if r["run"]["state"] != run {
                r["run"]["state"] = json!(run);
                t.insert(id.into());
            }
            if transition == "closed" && r["state"] != "closed" {
                r["state"] = json!("closed");
                t.insert(id.into());
            }
            if matches!(transition, "closed" | "evicted") && r["residency"] != "evicted" {
                r["residency"] = json!("evicted");
                t.insert(id.into());
            }
            Ok(())
        })
    }
    pub fn advance_transient_revision(&mut self, id: &str) -> Result<i64> {
        self.assert_current()?;
        if self.needs_recovery() {
            return Err(failure(
                "Recover the persisted control state before publishing.",
            ));
        }
        let row = self.state.find(Sessions, id)?;
        live(row)?;
        let revision = num(&row["revision"]) + 1;
        let old = self.ceilings.get(id).copied();
        if old.is_some_and(|c| revision <= c) {
            self.state.edit_revision(id, revision)?;
            return Ok(revision);
        }
        if revision + 4095 > MAX_SAFE {
            return Err(failure("Session revision exhausted."));
        }
        self.reserve_revision(id, revision)?;
        Ok(revision)
    }
    pub fn project(&mut self, id: &str, values: &[Value], activity: bool) -> Commit {
        self.change_session(id, |s, t, n| {
            live(s.find(Sessions, id)?)?;
            if activity {
                s.activity(id, n);
            }
            let rows = s
                .edit_projections(id)?
                .as_array_mut()
                .ok_or_else(|| failure("Control state is invalid."))?;
            for value in values {
                let key = if value["type"] == "message" {
                    format!("message:{}", string(&value["id"]))
                } else {
                    "queue".into()
                };
                let record = schema::parse_row(
                    "projections",
                    &json!({"key":key,"updatedAt":n,"value":value}),
                )?;
                if let Some(i) = rows.iter().position(|r| r["key"] == key) {
                    if rows[i]["value"]["type"] == "message"
                        && value["type"] == "message"
                        && rows[i]["value"]["entryId"] != value["entryId"]
                    {
                        return Err(conflict("A message cannot change its Pi entry identity."));
                    }
                    rows.remove(i);
                }
                rows.push(record);
            }
            while rows.len() > 256 {
                let i = rows
                    .iter()
                    .position(|r| r["value"]["type"] == "message")
                    .ok_or_else(|| {
                        StoreError::new("request_capacity", "Active projection capacity reached.")
                    })?;
                rows.remove(i);
            }
            t.insert(id.into());
            Ok(())
        })
    }
    pub fn reconcile_pi(
        &mut self,
        id: &str,
        present: &[(String, String)],
        absent: &[String],
    ) -> Commit {
        if present.len() + absent.len() > 256 {
            return Err(invalid("Reconcile Pi references in bounded pages."));
        }
        let s = self.session(id)?;
        let mut v: Vec<_> = present
            .iter()
            .map(|(id, entry)| json!({"type":"message","id":id,"entryId":entry,"state":"observed"}))
            .collect();
        for r in s["projections"].as_array().into_iter().flatten() {
            let row = &r["value"];
            if row["type"] == "message" && absent.iter().any(|a| row["entryId"] == *a) {
                let mut m = row.clone();
                m["state"] = json!("missing");
                v.push(m);
            }
        }
        self.project(id, &v, false)
    }
    pub fn admit(
        &mut self,
        value: &Value,
        principal: &str,
        before: Option<BeforeAdmission<'_>>,
    ) -> Commit {
        self.ready()?;
        let r = self.protocol.client_envelope(value)?;
        if !schema::durable(&r["op"]) {
            return Err(invalid(
                "Only durable mutations have control request records.",
            ));
        }
        let identity = identity(&r);
        let id = string(&r["id"]);
        if let Some(old) = self.state.get(Requests, id) {
            if old["principal"] != principal || old["identity"] != identity {
                return Err(conflict(
                    "Request ID was already used by another principal or payload.",
                ));
            }
            return Ok(ControlCommit {
                value: old.clone(),
                revisions: IndexMap::new(),
            });
        }
        let n = self.time()?;
        let mut record = json!({"id":id,"principal":principal});
        if let Some(s) = r["session"].as_str() {
            let session = self.state.find(Sessions, s)?;
            if r["op"] != "session.delete" {
                live(session)?;
            }
            record["session"] = json!(s);
        }
        record["op"] = r["op"].clone();
        record["admittedAt"] = json!(n);
        record["retainUntil"] = json!(retain_until(id, n)?);
        record["identity"] = identity;
        record["phase"] = json!("intent");
        let maintenance = before.is_some();
        if let Some(f) = before {
            let c = self.commit(|s, t, _| {
                s.prune(t, n)?;
                Ok(())
            })?;
            f(&c.revisions)?;
        }
        self.commit(|s, t, _| {
            if !maintenance {
                s.prune(t, n)?;
            }
            s.insert(Requests, Arc::new(record.clone()))?;
            Ok(record)
        })
    }
    pub fn mark_dispatched(&mut self, id: &str) -> Commit {
        let id = id.to_lowercase();
        self.commit(|s, t, _| {
            let r = s.find(Requests, &id)?;
            if r["phase"] != "intent" {
                return Err(resolved(
                    "Request is already dispatched or terminal; never dispatch it twice.",
                ));
            }
            if let Some(session) = r["session"].as_str() {
                if s.find(Sessions, session)?["state"] != "open" {
                    return Err(invalid("Closed sessions cannot dispatch."));
                }
                t.insert(session.into());
            }
            let r = s.edit(Requests, &id)?;
            r["phase"] = json!("dispatch_intent");
            Ok(r.clone())
        })
    }
    pub fn configure_session(&mut self, id: &str, values: Value, overrides: Value) -> Commit {
        let id = id.to_lowercase();
        let p = self.protocol.clone();
        let c = self.commit(|s, t, _| {
            let r = s.edit(Requests, &id)?;
            if r["op"] != "config.set" || r["phase"] != "intent" || r["session"].is_null() {
                return Err(invalid(
                    "Session configuration requires an undispatched session request.",
                ));
            }
            if !verify_identity(p.as_ref(), r, json!({"scope":"session","values":values}))? {
                return Err(conflict("Configuration differs from its admitted payload."));
            }
            r["phase"] = json!("dispatch_intent");
            let session = string(&r["session"]).to_owned();
            let row = s.edit(Sessions, &session)?;
            row["profile"]["extensionConfigOverrides"] = overrides;
            row["profile"] = schema::parse_row("sessions", &metadata_copy(row))?["profile"].clone();
            t.insert(session.clone());
            Ok(session)
        })?;
        Ok(ControlCommit {
            value: self.session(&c.value)?,
            revisions: c.revisions,
        })
    }
    pub fn mark_session_deleted(&mut self, id: &str) -> Commit {
        let id = id.to_lowercase();
        let p = self.protocol.clone();
        let c = self.commit(|s, t, n| {
            let r = s.edit(Requests, &id)?;
            if r["op"] != "session.delete" || r["phase"] != "intent" || r["session"].is_null() {
                return Err(invalid(
                    "Deletion requires its undispatched session request.",
                ));
            }
            if !verify_identity(p.as_ref(), r, json!({}))? {
                return Err(conflict("Deletion differs from its admitted payload."));
            }
            r["phase"] = json!("dispatch_intent");
            let session = string(&r["session"]).to_owned();
            s.find(Sessions, &session)?;
            for id in s.tree(&session) {
                if s.find(Sessions, &id)?.get("deletedAt").is_none() {
                    tombstone(s, &id, n)?;
                    t.insert(id);
                }
            }
            Ok(session)
        })?;
        Ok(ControlCommit {
            value: self.session(&c.value)?,
            revisions: c.revisions,
        })
    }
    pub fn withdraw_request(&mut self, id: &str) -> Result<()> {
        let id = id.to_lowercase();
        self.commit(|s, _, _| {
            if s.find(Requests, &id)?["phase"] != "intent" {
                return Err(resolved("Only an undispatched request can be withdrawn."));
            }
            s.remove(Requests, &id);
            Ok(())
        })?;
        Ok(())
    }
    pub fn finish_request(&mut self, id: &str, response: &Value) -> Commit {
        let id = id.to_lowercase();
        let p = self.protocol.clone();
        self.commit(|s, _, _| {
            let r = s.edit(Requests, &id)?;
            if r["phase"] == "terminal" {
                return Err(resolved("Request already has an outcome."));
            }
            let parsed = p.response(string(&r["op"]), response)?;
            if parsed["re"] != r["id"] {
                return Err(conflict("Response ID differs from request."));
            }
            if parsed["outcome"] == "accepted" && r["phase"] != "dispatch_intent" {
                return Err(invalid(
                    "An effectful request cannot succeed without a committed dispatch intent.",
                ));
            }
            r["phase"] = json!("terminal");
            r["response"] = parsed.clone();
            Ok(parsed)
        })
    }
    pub fn put_interaction(&mut self, value: &Value) -> Commit {
        let i = self.protocol.interaction(value)?;
        if i["state"] != "waiting" {
            return Err(invalid("New interactions must be waiting."));
        }
        self.commit(|s, t, _| {
            if s.get(Interactions, string(&i["id"])).is_some() {
                return Err(conflict("Interaction ID already exists."));
            }
            if i["scope"]["kind"] == "session" {
                let row = s.find(Sessions, string(&i["scope"]["session"]))?;
                if row["root"] != i["scope"]["root"] {
                    return Err(invalid("Interaction root mismatch."));
                }
                touch(t, &i);
            }
            s.insert(Interactions, Arc::new(i.clone()))?;
            Ok(i)
        })
    }
    pub fn defer_interaction(&mut self, id: &str) -> Commit {
        self.commit(|s, t, n| {
            let i = s.edit(Interactions, id)?;
            if pending(i).is_err() || i["deferrable"] != true {
                return Err(invalid(
                    "Only a pending deferrable interaction is serializable across drain.",
                ));
            }
            i["state"] = json!("deferred");
            if i.get("expiresAt").is_none() {
                i["expiresAt"] = json!(n + 1_800_000);
            }
            touch(t, i);
            Ok(i.clone())
        })
    }
    pub fn cancel_interaction(&mut self, id: &str, reason: &str) -> Commit {
        self.commit(|s, t, n| {
            let i = s.edit(Interactions, id)?;
            pending(i)?;
            if reason == "timeout" && i.get("expiresAt").is_none_or(|v| num(v) > n) {
                return Err(invalid("Interaction has not expired."));
            }
            i["state"] = json!(if reason == "timeout" {
                "expired"
            } else {
                "cancelled"
            });
            i["resolvedAt"] = json!(n);
            i["result"] = json!({"cancelled":true,"reason":reason});
            touch(t, i);
            Ok(i.clone())
        })
    }
    pub fn answer_interaction(
        &mut self,
        request_id: &str,
        answer: &Value,
        continuation_id: Option<&str>,
        responder: Option<&str>,
    ) -> Commit {
        let id = request_id.to_lowercase();
        let p = self.protocol.clone();
        self.commit(|s,t,n|{let r=s.find(Requests,&id)?;
if r["op"]!="interaction.answer"||r["phase"]!="intent"{return Err(resolved("An answer requires its newly admitted request."));
}
let mut candidates=vec![];
for i in s.table(Interactions).values(){if verify_identity(p.as_ref(),r,json!({"interactionId":i["id"],"answer":answer}))?{candidates.push(i.as_ref());
}}
let [i]=candidates.as_slice()else{return Err(conflict("Answer differs from admitted payload."))};
pending(i)?;
if i.get("expiresAt").is_some_and(|v|num(v)<=n){return Err(resolved("Interaction expired."));
}
if i["scope"]["session"]!=r["session"]{return Err(conflict("Answer scope differs from interaction scope."));
}
let mut next=(*i).clone();
if answer.get("cancelled").is_some(){next["state"]=json!("cancelled");
}else{next["state"]=json!("answered");
next["responder"]=json!(responder.unwrap_or(string(&r["principal"])));
}next["resolvedAt"]=json!(n);
next["result"]=if answer.get("cancelled").is_some(){answer.clone()}else{p.interaction_answer(i,answer)?};
if let Some(cid)=continuation_id{if next["state"]!="answered"||i["deferrable"]!=true||i["scope"]["kind"]!="session"{return Err(invalid("Only answered deferrable session interactions have replayable continuations."));
}
if s.get(Continuations,cid).is_some()||s.linked(Link::Interaction, string(&i["id"])).next().is_some(){return Err(conflict("Continuation identity already exists."));
}s.insert(Continuations,Arc::new(json!({"id":cid,"interaction":i["id"],"session":i["scope"]["session"],"phase":"ready","createdAt":n,"updatedAt":n})))?;
}*s.edit(Interactions,string(&next["id"]))?=next.clone();
let r=s.edit(Requests,&id)?;
r["phase"]=json!("terminal");
r["response"]=json!({"v":1,"re":r["id"],"outcome":"accepted","result":{}});
touch(t,&next);
Ok(next)})
    }
    pub fn transition_continuation(&mut self, id: &str, phase: &str) -> Commit {
        self.commit(|s, t, n| {
            let c = s.find(Continuations, id)?;
            if (phase == "dispatch_intent" && c["phase"] != "ready")
                || (phase != "dispatch_intent" && c["phase"] != "dispatch_intent")
            {
                return Err(resolved(
                    "Continuation cannot transition or dispatch twice.",
                ));
            }
            let session = string(&c["session"]).to_owned();
            if phase == "dispatch_intent" && s.find(Sessions, &session)?["state"] != "open" {
                return Err(invalid("Closed sessions cannot dispatch continuations."));
            }
            let c = s.edit(Continuations, id)?;
            c["phase"] = json!(phase);
            c["updatedAt"] = json!(n);
            t.insert(session);
            Ok(c.clone())
        })
    }
    pub fn put_resource(&mut self, value: &Value) -> Commit {
        let mut next = schema::parse_row("resources", value)?;
        self.commit(|s, t, n| {
            let id = string(&next["id"]).to_owned();
            if s.find(Sessions, string(&next["session"]))?["root"] != next["root"] {
                return Err(invalid("Resource root mismatch."));
            }
            let old = s.get(Resources, &id);
            if old.is_some_and(|v| {
                ["kind", "session", "reference", "pid", "startIdentity"]
                    .iter()
                    .any(|k| v[*k] != next[*k])
            }) {
                return Err(conflict("Resource identity cannot be replaced."));
            }
            next["updatedAt"] = old
                .filter(|r| r["state"] == next["state"])
                .map_or_else(|| json!(n), |r| r["updatedAt"].clone());
            if old == Some(&next) {
                return Ok(next);
            }
            s.remove(Resources, &id);
            t.insert(string(&next["session"]).into());
            s.insert(Resources, Arc::new(next.clone()))?;
            Ok(next)
        })
    }
    pub fn held_runs(&self) -> Result<Vec<Value>> {
        Ok(self
            .file
            .held_runs()?
            .into_iter()
            .filter_map(|(id, data)| {
                let r = schema::parse_row("held", &felan_json::parse(&data).ok()?).ok()?;
                (r["session"] == id).then_some(r)
            })
            .collect())
    }
    pub fn put_held_runs(&self, records: &[Value]) -> Result<()> {
        let mut put = vec![];
        for v in records {
            let r = schema::parse_row("held", v)?;
            let data = felan_json::to_string(&r);
            if data.len() > 32 * 1024 * 1024 {
                return Err(StoreError::new(
                    "request_capacity",
                    "Held run input exceeds the continue record limit.",
                ));
            }
            put.push((string(&r["session"]).into(), data));
        }
        if !put.is_empty() {
            self.file.write_held_runs(&put, &[])?;
        }
        Ok(())
    }
    pub fn delete_held_runs(&self, sessions: &[String]) -> Result<()> {
        if !sessions.is_empty() {
            self.file.write_held_runs(&[], sessions)?;
        }
        Ok(())
    }
    pub fn clear_held_runs(&self) -> Result<()> {
        self.delete_held_runs(
            &self
                .file
                .held_runs()?
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
        )
    }
}
