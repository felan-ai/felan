use crate::{
    Error, Result,
    commands::{Sharing, copy_optional},
    content,
    daemon::Daemon,
    outbox::RemoteOutbox,
    state::RemoteStore,
    token::{Clock, retry_delay},
};
use felan_store::ControlDatabase;
use indexmap::IndexSet;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub struct Publisher<'a> {
    pub store: RemoteStore<'a>,
    pub outbox: RemoteOutbox<'a>,
    daemon: &'a dyn Daemon,
    share: String,
    host: Option<String>,
    configured: bool,
    indexed: HashSet<String>,
    changed: IndexSet<String>,
    resources: HashMap<String, Value>,
    details: HashMap<String, TaskDetails>,
    reauthorized: HashMap<String, String>,
    blocked: HashMap<String, String>,
    gaps: HashMap<String, (i64, bool)>,
    buffered: HashMap<String, (Vec<Value>, usize)>,
}

#[derive(Default)]
struct TaskDetails {
    published: HashMap<String, String>,
    rejected: Option<RejectedTasks>,
    retry: Option<(i64, u32)>,
    issue: Option<&'static str>,
}

#[derive(PartialEq, Eq)]
enum RejectedTasks {
    Snapshot([u8; 32]),
    Details([u8; 32]),
}

fn fingerprint(value: &Value) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(felan_json::to_string(value)).into()
}

fn flag(row: &Value, key: &str) -> bool {
    row[key] == true
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .ok_or_else(|| Error::new("invalid_request", format!("Missing {k}.")))
}
fn array<'a>(v: &'a Value, k: &str) -> Result<&'a [Value]> {
    v[k].as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| Error::new("invalid_request", format!("Missing {k}.")))
}

impl<'a> Publisher<'a> {
    pub fn new(
        db: &'a ControlDatabase,
        daemon: &'a dyn Daemon,
        managed_share: Option<&str>,
    ) -> Result<Self> {
        let store = RemoteStore::new(db)?;
        let settings = store.settings()?;
        let share = managed_share
            .unwrap_or(field(&settings, "share")?)
            .to_owned();
        if !matches!(share.as_str(), "on-request" | "all") {
            return Err(Error::new(
                "invalid_request",
                "Invalid remote sharing mode.",
            ));
        }
        Ok(Self {
            store,
            outbox: RemoteOutbox::new(db)?,
            daemon,
            share,
            host: None,
            configured: false,
            indexed: HashSet::new(),
            changed: IndexSet::new(),
            resources: HashMap::new(),
            details: HashMap::new(),
            reauthorized: HashMap::new(),
            blocked: HashMap::new(),
            gaps: HashMap::new(),
            buffered: HashMap::new(),
        })
    }
    pub fn configured(&self) -> bool {
        self.configured
    }
    pub fn share(&self) -> &str {
        &self.share
    }
    pub fn indexed(&self, id: &str) -> bool {
        self.indexed.contains(id)
    }
    pub(crate) fn live(&self, id: &str) -> Result<bool> {
        Ok(self.indexed(id) && !self.blocked.contains_key(id) && self.is_shared(id)?)
    }
    pub fn issues(&self) -> &HashMap<String, String> {
        &self.blocked
    }
    pub fn task_detail_issues(&self) -> impl Iterator<Item = (&str, &str)> {
        self.details
            .iter()
            .filter_map(|(id, state)| Some((id.as_str(), state.issue?)))
    }
    pub(crate) fn task_retry_at(&self) -> Option<i64> {
        self.details
            .values()
            .filter_map(|d| d.retry.map(|(at, _)| at))
            .min()
    }
    pub fn disconnect(&mut self) {
        self.host = None;
        self.indexed.clear();
        self.resources.clear();
        self.details.clear();
    }
    pub fn disable(&mut self) {
        self.disconnect();
        self.configured = false;
        self.buffered.clear();
    }
    pub fn resident(&mut self, id: &str, now: i64) -> Result<()> {
        if let Some(row) = self.row(id)? {
            self.backfill(&row, now)?;
        }
        Ok(())
    }
    pub fn configure(&mut self, now: i64) -> Result<()> {
        self.configured = true;
        let next = self.share.clone();
        self.apply_share(&next, now)?;
        for row in self.daemon.sessions()? {
            self.backfill(&row, now)?;
        }
        Ok(())
    }
    pub(crate) fn apply_share(&mut self, next: &str, now: i64) -> Result<()> {
        let settings = self.store.settings()?;
        let previous = settings["appliedShare"]
            .as_str()
            .unwrap_or(field(&settings, "share")?);
        self.apply_share_from(previous, next, now)
    }
    pub(crate) fn apply_share_from(&mut self, previous: &str, next: &str, now: i64) -> Result<()> {
        self.share = next.to_owned();
        if previous != next {
            let rows = self
                .daemon
                .sessions()?
                .into_iter()
                .map(|row| {
                    Ok((
                        self.shared_by_default(field(&row, "id")?, field(&row, "root")?, previous)?,
                        row,
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            for (before, row) in rows {
                let id = field(&row, "id")?;
                let after = self.shared_by_default(id, field(&row, "root")?, next)?;
                if before && !after {
                    self.mark_unshared(id)?;
                } else if after {
                    if !before
                        && let Some(mut r) = self.store.session(id)?
                        && flag(&r, "backfilled")
                    {
                        r["sharedPending"] = json!(true);
                        r["unsharedPending"] = json!(false);
                        self.store.set_session(id, &r)?;
                    }
                    self.backfill(&row, now)?;
                }
            }
        }
        if self.store.settings()?["appliedShare"] != next {
            self.store.configure(&json!({"appliedShare":next}))?;
        }
        Ok(())
    }
    pub fn connected(&mut self, host: &str) -> Result<()> {
        self.disconnect();
        self.host = Some(host.into());
        self.reauthorized
            .retain(|_, exchanged_for| exchanged_for == host);
        for id in self.store.sessions()? {
            let Some(r) = self.store.session(&id)? else {
                continue;
            };
            if r.get("terminal").is_some() {
                continue;
            }
            if r["hostId"].as_str().is_some_and(|id| id != host) {
                self.terminate(&id, "forbidden")?;
            } else if r["indexedHostId"] == host {
                if self
                    .daemon
                    .metadata(&id)?
                    .is_some_and(|row| row["root"] == id && row.get("deletedAt").is_none())
                    && self.shared(&id, &id)?
                    && self.daemon.resources(&id, &id)?.get("tasks").is_some()
                {
                    self.changed.insert(id.clone());
                }
                self.indexed.insert(id);
            }
        }
        Ok(())
    }
    fn row(&self, id: &str) -> Result<Option<Value>> {
        Ok(self
            .daemon
            .sessions()?
            .into_iter()
            .find(|row| row["id"] == id && row.get("deletedAt").is_none()))
    }
    fn shared(&self, id: &str, root: &str) -> Result<bool> {
        Ok(self.configured && self.shared_by_default(id, root, &self.share)?)
    }
    fn shared_by_default(&self, id: &str, root: &str, share: &str) -> Result<bool> {
        let session = self.store.session(id)?;
        let root = if id == root {
            None
        } else {
            self.store.session(root)?
        };
        if [&session, &root]
            .iter()
            .any(|r| r.as_ref().is_some_and(|r| r.get("terminal").is_some()))
        {
            return Ok(false);
        }
        let effective = root.as_ref().or(session.as_ref());
        Ok(effective.is_some_and(|r| r["origin"] == "web")
            || effective
                .filter(|r| r["explicit"] != false)
                .and_then(|r| r["shared"].as_bool())
                .unwrap_or(share == "all"))
    }
    fn record(&self, id: &str) -> Result<Value> {
        Ok(self.store.session(id)?.unwrap_or_else(||json!({"shared":self.share=="all","explicit":false,"origin":"local","backfilled":false,"unsharedPending":false})))
    }
    fn mark_unshared(&mut self, id: &str) -> Result<()> {
        self.buffered.remove(id);
        self.details.remove(id);
        let mut r = self.record(id)?;
        if r.get("terminal").is_some() {
            return Ok(());
        }
        if r.get("hostId").is_none() && !flag(&r, "uploadAttempted") && self.outbox.acked(id)? == 0
        {
            self.outbox.discard(id)?;
            r["backfilled"] = json!(false);
            r["unsharedPending"] = json!(false);
            self.blocked.remove(id);
            self.reauthorized.remove(id);
        } else {
            r["unsharedPending"] = json!(true);
        }
        r["sharedPending"] = json!(false);
        self.store.set_session(id, &r)?;
        Ok(())
    }
    pub fn set_shared(&mut self, session: &str, enabled: bool, now: i64) -> Result<()> {
        self.set_explicit_sharing(session, enabled, now, false)
    }
    pub(crate) fn set_explicit_sharing(
        &mut self,
        session: &str,
        enabled: bool,
        now: i64,
        root_first: bool,
    ) -> Result<()> {
        let row = self
            .row(session)?
            .ok_or_else(|| Error::new("not_found", "Session not found."))?;
        let root = field(&row, "root")?;
        let previous = self.store.session(root)?;
        let mut record = match previous {
            Some(record) => record,
            None if root_first => self.store.session(session)?.unwrap_or_else(||
                json!({"shared":self.share=="all","origin":"local","backfilled":false,"unsharedPending":false})),
            None => self.record(root)?,
        };
        if record.get("terminal").is_some()
            || self
                .store
                .session(session)?
                .is_some_and(|r| r.get("terminal").is_some())
            || (!enabled && record["origin"] == "web")
        {
            return Err(Error::new(
                "forbidden",
                "Web-created or terminal remote sessions cannot change sharing.",
            ));
        }
        let rows = self
            .daemon
            .sessions()?
            .into_iter()
            .filter(|row| row["root"] == root)
            .map(|row| Ok((self.shared(field(&row, "id")?, root)?, row)))
            .collect::<Result<Vec<_>>>()?;
        if root_first {
            let pending = !enabled
                && (flag(&record, "unsharedPending")
                    || flag(&record, "shared") && flag(&record, "backfilled")
                    || self.shared(session, root)?);
            record["unsharedPending"] = json!(pending);
        }
        record["shared"] = json!(enabled);
        record["explicit"] = json!(true);
        self.store.set_session(root, &record)?;
        for (before, row) in rows {
            let id = field(&row, "id")?;
            if enabled {
                let mut r = self.record(id)?;
                if flag(&r, "backfilled") {
                    r["unsharedPending"] = json!(false);
                    r["sharedPending"] = json!(true);
                    self.store.set_session(id, &r)?;
                }
                self.backfill(&row, now)?;
            } else if before {
                self.mark_unshared(id)?;
            }
        }
        Ok(())
    }
    fn item(&mut self, id: &str, rev: u64, now: i64, change: &Value) -> Result<Option<Value>> {
        match content::publishable_change(change) {
            Ok(change) => Ok(change.map(|c| json!({"rev":rev.max(1),"occurredAt":now,"change":c}))),
            Err(_) => {
                let mut r = self.record(id)?;
                r["skippedChanges"] = json!(r["skippedChanges"].as_u64().unwrap_or(0) + 1);
                self.store.set_session(id, &r)?;
                Ok(None)
            }
        }
    }
    fn backfill(&mut self, row: &Value, now: i64) -> Result<()> {
        let id = field(row, "id")?;
        if !self.shared(id, field(row, "root")?)? {
            return Ok(());
        }
        let mut record = self.record(id)?;
        if flag(&record, "backfilled") && flag(&record, "stateRecorded") {
            return Ok(());
        }
        let Some(mut snapshot) = self.daemon.snapshot(id)? else {
            return Ok(());
        };
        let revision = snapshot["revision"]
            .as_u64()
            .ok_or_else(|| Error::msg("Invalid snapshot revision."))?;
        if self.outbox.next_seq(id)? > 1 || flag(&record, "backfilled") {
            if !flag(&record, "stateRecorded") {
                let mut items = Vec::new();
                for change in [
                    json!({"type":"model.updated","model":snapshot["model"],"thinking":snapshot["thinking"]}),
                    json!({"type":"run.updated","run":row["run"]}),
                    json!({"type":"metadata.updated","title":row["title"],"state":row["state"],"residency":row["residency"]}),
                ] {
                    if let Some(item) = self.item(
                        id,
                        row["revision"].as_u64().unwrap_or(revision),
                        now,
                        &change,
                    )? {
                        items.push(item);
                    }
                }
                self.outbox.append(id, &items)?;
            }
        } else {
            if record["origin"] != "web"
                && array(&snapshot["history"], "entries")?.is_empty()
                && array(&snapshot, "queue")?.is_empty()
                && snapshot["run"]["state"] == "idle"
            {
                return Ok(());
            }
            let mut pages = vec![snapshot["history"].take()];
            let mut seen = HashSet::new();
            while let Some(cursor) = pages
                .last()
                .and_then(|p| p["cursor"].as_str())
                .filter(|s| !s.is_empty())
            {
                if !seen.insert(cursor.to_owned()) {
                    return Err(Error::msg("History cursor did not advance."));
                }
                pages.push(self.daemon.history(id, cursor, revision)?);
            }
            let mut items = Vec::new();
            let mut append = |change: Value, when| -> Result<()> {
                if let Some(item) = self.item(id, revision, when, &change)? {
                    items.push(item);
                }
                Ok(())
            };
            for page in pages.into_iter().rev() {
                for m in array(&page, "entries")? {
                    append(
                        json!({"type":"message.completed","message":m}),
                        m["timestamp"].as_i64().unwrap_or(now),
                    )?;
                }
            }
            for (k, keys) in [
                ("model.updated", &["model", "thinking"][..]),
                ("metadata.updated", &["title", "state", "residency"]),
                ("run.updated", &["run"]),
                ("queue.updated", &["queue"]),
            ] {
                let mut c = json!({"type":k});
                copy_optional(&mut c, &snapshot, keys);
                append(c, now)?;
            }
            for (k, key, list) in [
                ("interaction.requested", "interaction", "interactions"),
                ("child.updated", "child", "children"),
                ("tool.updated", "tool", "tools"),
            ] {
                for item in array(&snapshot, list)? {
                    append(json!({"type":k,(key):item}), now)?;
                }
            }
            self.outbox.initialize(id, &items)?;
        }
        record = self.record(id)?;
        record["backfilled"] = json!(true);
        record["stateRecorded"] = json!(true);
        self.store.set_session(id, &record)?;
        if let Some((items, _)) = self.buffered.remove(id) {
            let mut pending = Vec::new();
            for item in items {
                let rev = item["rev"].as_u64().unwrap_or(0);
                if rev > revision
                    && let Some(safe) = self.item(
                        id,
                        rev,
                        item["occurredAt"].as_i64().unwrap_or(now),
                        &item["change"],
                    )?
                {
                    pending.push(safe);
                }
            }
            self.outbox.append(id, &pending)?;
        }
        Ok(())
    }
    pub fn observe(&mut self, event: &Value, now: i64) -> Result<()> {
        let id = field(event, "session")?;
        let change = &event["change"];
        let kind = field(change, "type")?;
        if !self.configured {
            if matches!(kind, "run.updated" | "metadata.updated" | "model.updated")
                && let Some(mut r) = self.store.session(id)?
                && flag(&r, "stateRecorded")
            {
                r["stateRecorded"] = json!(false);
                self.store.set_session(id, &r)?;
            }
            return Ok(());
        }
        let Some(row) = self.row(id)? else {
            return Ok(());
        };
        if !self.shared(id, field(&row, "root")?)? {
            return Ok(());
        }
        let backfilled = flag(&self.record(id)?, "backfilled");
        if matches!(
            kind,
            "catalog.updated" | "process.updated" | "tasks.updated"
        ) {
            if backfilled {
                self.changed.insert(id.into());
            }
            return Ok(());
        }
        if !felan_protocol::is_published_change_type(kind) {
            return Ok(());
        }
        let rev = event["rev"].as_u64().unwrap_or(1).max(1);
        if !backfilled {
            let item = json!({"rev":rev,"occurredAt":now,"change":change});
            let bytes = felan_json::to_string(&item).len();
            let buffer = self.buffered.entry(id.into()).or_default();
            if buffer.1 + bytes > 4 * 1024 * 1024 {
                buffer.0.clear();
                buffer.1 = 0;
            }
            if bytes <= 4 * 1024 * 1024 {
                buffer.0.push(item);
                buffer.1 += bytes;
            }
            self.backfill(&row, now)?;
        } else if let Some(item) = self.item(id, rev, now, change)? {
            self.outbox.append(id, &[item])?;
        }
        Ok(())
    }
    fn terminate(&mut self, id: &str, reason: &str) -> Result<()> {
        let mut r = self.record(id)?;
        r["terminal"] = json!(reason);
        r["unsharedPending"] = json!(false);
        self.store.set_session(id, &r)?;
        self.outbox.drop_session(id)?;
        self.indexed.remove(id);
        self.resources.remove(id);
        self.details.remove(id);
        self.reauthorized.remove(id);
        self.gaps.remove(id);
        self.changed.shift_remove(id);
        Ok(())
    }
}

impl Sharing for Publisher<'_> {
    fn is_shared(&self, id: &str) -> Result<bool> {
        match self.row(id)? {
            Some(row) => self.shared(id, field(&row, "root")?),
            None => Ok(false),
        }
    }
    fn mark_web_created(&mut self, id: &str) -> Result<()> {
        let mut r = self.store.session(id)?.unwrap_or_else(
            || json!({"shared":true,"origin":"web","backfilled":false,"unsharedPending":false}),
        );
        r["origin"] = json!("web");
        r["shared"] = json!(true);
        r["unsharedPending"] = json!(false);
        self.store.set_session(id, &r)?;
        Ok(())
    }
}

impl Publisher<'_> {
    pub async fn publish(&mut self, platform: &mut crate::platform::PlatformClient) -> Result<()> {
        self.publish_with_clock(platform, &crate::token::system_clock())
            .await
    }
    pub(crate) async fn publish_with_clock(
        &mut self,
        platform: &mut crate::platform::PlatformClient,
        clock: &Clock,
    ) -> Result<()> {
        let host = self
            .host
            .clone()
            .ok_or_else(|| Error::msg("Host identity is unavailable."))?;
        let mut ids: IndexSet<String> = self.outbox.sessions()?.into_iter().collect();
        ids.extend(self.changed.iter().cloned());
        let now = clock();
        let mut due: Vec<_> = self
            .details
            .iter()
            .filter_map(|(id, state)| state.retry.filter(|(at, _)| *at <= now).map(|_| id.clone()))
            .collect();
        due.sort();
        ids.extend(due);
        for id in self.store.sessions()? {
            let r = self.record(&id)?;
            if flag(&r, "unsharedPending")
                || flag(&r, "sharedPending")
                || flag(&r, "backfilled") && !self.indexed.contains(&id)
            {
                ids.insert(id);
            }
        }
        while !ids.is_empty() {
            let mut next = IndexSet::new();
            for id in ids {
                let record = self.record(&id)?;
                if record.get("terminal").is_some()
                    || self.blocked.contains_key(&id) && !flag(&record, "unsharedPending")
                {
                    self.details.remove(&id);
                    continue;
                }
                let mut result = self.publish_one(platform, &id, &host, record, clock).await;
                let unauthorized = |e: &Error| e.code == "revoked" && e.http_status == Some(403);
                if result.as_ref().is_err_and(unauthorized) && !self.reauthorized.contains_key(&id)
                {
                    platform.reauthorize().await?;
                    self.reauthorized.insert(id.clone(), host.clone());
                    result = self
                        .publish_one(platform, &id, &host, self.record(&id)?, clock)
                        .await;
                }
                match result {
                    Ok(true) => {
                        next.insert(id);
                    }
                    Ok(false) => {}
                    Err(e) if matches!(e.code.as_str(), "session_deleted" | "forbidden") => self
                        .terminate(
                            &id,
                            if e.code == "forbidden" {
                                "forbidden"
                            } else {
                                "deleted"
                            },
                        )?,
                    Err(e) if e.code == "sequence_gap" => {
                        if let Some(seq) = e.last_seq
                            && seq >= self.outbox.acked(&id)?
                            && self.gaps.get(&id).is_none_or(|(last, _)| *last != seq)
                        {
                            let fast_forward = seq >= self.outbox.next_seq(&id)?;
                            let already_forwarded =
                                self.gaps.get(&id).is_some_and(|(_, fast)| *fast);
                            if !fast_forward || !already_forwarded {
                                if fast_forward {
                                    self.outbox.fast_forward(&id, seq)?;
                                } else {
                                    self.outbox.acknowledge(&id, seq)?;
                                }
                                self.gaps
                                    .insert(id.clone(), (seq, fast_forward || already_forwarded));
                                next.insert(id);
                                continue;
                            }
                        }
                        self.blocked.insert(id,"Publication sequence cannot be recovered from the local outbox; restart the daemon after checking local storage.".into());
                    }
                    Err(e) if unauthorized(&e) => {
                        self.details.remove(&id);
                        self.blocked.insert(id, "Publication rejected again after token exchange; check the session payload before restarting the daemon.".into());
                    }
                    Err(e) if e.code == "invalid" => {
                        self.blocked.insert(id,"Publication failed; restart the daemon after checking the session and local storage.".into());
                    }
                    Err(e) => return Err(e),
                }
            }
            ids = next;
        }
        Ok(())
    }
    async fn publish_one(
        &mut self,
        platform: &mut crate::platform::PlatformClient,
        id: &str,
        host: &str,
        mut record: Value,
        clock: &Clock,
    ) -> Result<bool> {
        let Some(mut input) = self.daemon.metadata(id)? else {
            self.details.remove(id);
            return Ok(false);
        };
        if record["hostId"].as_str().is_some_and(|h| h != host) {
            self.terminate(id, "forbidden")?;
            return Ok(false);
        }
        let deleted = input.get("deletedAt").is_some();
        let root = field(&input, "root")?.to_owned();
        let shared = !deleted && self.shared(id, &root)?;
        if deleted && !flag(&record, "uploadAttempted") && record.get("hostId").is_none() {
            self.outbox.discard(id)?;
            self.store.remove_session(id)?;
            return Ok(false);
        }
        if !shared && !deleted && !flag(&record, "unsharedPending") {
            self.details.remove(id);
            return Ok(false);
        }
        let pending = if shared {
            self.outbox.pending(id)?
        } else {
            vec![]
        };
        input["session"] = json!(id);
        input["shared"] = json!(shared);
        input["lastActivity"] = input
            .get("activityAt")
            .unwrap_or(&input["updatedAt"])
            .clone();
        if shared {
            let resources = self.daemon.resources(id, &root)?;
            copy_optional(&mut input, &resources, &["skills", "processes", "tasks"]);
        }
        let row = content::published_session(&input)?;
        let mut resources = self.resources.get(id).cloned().unwrap_or_else(|| json!({}));
        copy_optional(&mut resources, &row, &["skills", "processes", "tasks"]);
        let different = self.resources.get(id).map_or_else(
            || !resources.as_object().unwrap().is_empty(),
            |r| r != &resources,
        );
        if shared
            && pending.is_empty()
            && !flag(&record, "sharedPending")
            && self.indexed.contains(id)
            && !different
        {
            self.changed.shift_remove(id);
            self.gaps.remove(id);
            if root == id {
                self.publish_details(platform, id, &input, clock).await?;
            }
            return Ok(false);
        }
        let row_only = self.changed.contains(id) && different;
        let events = if row_only {
            vec![]
        } else {
            pending
                .iter()
                .map(|e| content::published_event(id, e))
                .collect::<Result<Vec<_>>>()?
        };
        let batches = content::publication_batches(&row, &events)?;
        let batch = batches.first().map(Vec::as_slice).unwrap_or_default();
        if !flag(&record, "uploadAttempted") {
            record["uploadAttempted"] = json!(true);
            record["hostId"] = json!(host);
            self.store.set_session(id, &record)?;
        }
        let acknowledged = platform.publish(&row, batch).await?;
        self.reauthorized.remove(id);
        if let Some(last) = batch.last()
            && (Some(acknowledged) < last["seq"].as_i64()
                || acknowledged >= self.outbox.next_seq(id)?)
        {
            let mut e = Error::new("sequence_gap", "Invalid publication acknowledgement.");
            e.last_seq = Some(acknowledged);
            return Err(e);
        }
        if deleted {
            self.outbox.drop_session(id)?;
            self.store.remove_session(id)?;
            self.indexed.remove(id);
            self.details.remove(id);
            self.changed.shift_remove(id);
            return Ok(false);
        }
        record["hostId"] = json!(host);
        record["indexedHostId"] = json!(host);
        record[if shared {
            "sharedPending"
        } else {
            "unsharedPending"
        }] = json!(false);
        self.store.set_session(id, &record)?;
        self.indexed.insert(id.into());
        self.changed.shift_remove(id);
        self.gaps.remove(id);
        if !batch.is_empty() {
            self.outbox.acknowledge(id, acknowledged)?;
        }
        if shared {
            self.resources.insert(id.into(), resources);
            if root == id {
                self.publish_details(platform, id, &input, clock).await?;
            }
        } else {
            self.details.remove(id);
        }
        Ok(shared && (row_only || !batch.is_empty()))
    }
    async fn publish_details(
        &mut self,
        platform: &mut crate::platform::PlatformClient,
        id: &str,
        input: &Value,
        clock: &Clock,
    ) -> Result<()> {
        let Some(tasks) = input.get("tasks") else {
            if let Some(state) = self.details.get_mut(id) {
                state.retry = None;
            }
            return Ok(());
        };
        let state = self.details.entry(id.to_owned()).or_default();
        if state.retry.is_some_and(|(at, _)| at > clock()) {
            return Ok(());
        }
        if matches!(state.rejected, Some(RejectedTasks::Snapshot(_)))
            && state.rejected == Some(RejectedTasks::Snapshot(fingerprint(tasks)))
        {
            return Ok(());
        }
        let rejected =
            "Task details were rejected by the platform; retrying after the tasks change.";
        let details = match content::published_task_details(tasks) {
            Ok(details) => Value::Array(details),
            Err(_) => {
                *state = TaskDetails {
                    rejected: Some(RejectedTasks::Snapshot(fingerprint(tasks))),
                    issue: Some(rejected),
                    ..Default::default()
                };
                return Ok(());
            }
        };
        if matches!(state.rejected, Some(RejectedTasks::Details(_)))
            && state.rejected == Some(RejectedTasks::Details(fingerprint(&details)))
        {
            return Ok(());
        }
        let mut encoded = HashMap::new();
        let changed = details
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let key = item["id"].as_str()?;
                let value = felan_json::to_string(item);
                (state.published.get(key) != Some(&value)).then(|| {
                    encoded.insert(key, value);
                    item.clone()
                })
            })
            .collect::<Vec<_>>();
        let Ok(batches) = content::task_detail_batches(id, &changed) else {
            *state = TaskDetails {
                rejected: Some(RejectedTasks::Snapshot(fingerprint(tasks))),
                issue: Some(rejected),
                ..Default::default()
            };
            return Ok(());
        };
        for batch in batches {
            if let Err(e) = platform.publish_tasks(id, &batch).await {
                match e.code.as_str() {
                    "invalid" => {
                        *state = TaskDetails {
                            rejected: Some(RejectedTasks::Details(fingerprint(&details))),
                            issue: Some(rejected),
                            ..Default::default()
                        }
                    }
                    "session_deleted" | "forbidden" => return Err(e),
                    _ => {
                        let attempt = state.retry.map_or(0, |(_, attempt)| attempt);
                        state.retry = Some((
                            clock().saturating_add(retry_delay(attempt).as_millis() as i64),
                            attempt.saturating_add(1),
                        ));
                        state.issue = Some("Task details could not be published; retrying.");
                    }
                }
                return Ok(());
            }
            for item in batch {
                let key = field(&item, "id")?;
                if let Some(value) = encoded.remove(key) {
                    state.published.insert(key.into(), value);
                }
            }
        }
        state.retry = None;
        state.issue = None;
        state.rejected = None;
        Ok(())
    }
}
