use crate::{
    Error, Result, admission::Command, commands::reject, lifecycle::now, registry::Registry,
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use felan_runtime::{AgentRuntimeProcess, ProcessReadOptions, TerminationSignal};
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub(crate) struct Processes {
    views: Mutex<IndexMap<String, Value>>,
    handles: Mutex<IndexMap<String, Arc<dyn AgentRuntimeProcess>>>,
}
fn unavailable(e: impl ToString) -> Error {
    Error::new("unavailable", e.to_string())
}
fn resource_view(row: &Value) -> Value {
    let mut view = json!({"id":row["id"],"session":row["session"],"root":row["root"],"kind":row["kind"],"state":if row["state"]=="reconciling"{json!("interrupted")}else{row["state"].clone()},"command":row["command"].as_str().unwrap_or(""),"startedAt":row.get("startedAt").unwrap_or(&row["updatedAt"]),"controllable":false,"outputOffset":0});
    if let Some(code) = row.get("exitCode") {
        view["exitCode"] = code.clone();
    }
    view
}
impl Processes {
    pub(crate) fn update(&self, r: &Registry, view: &Value, persist: bool) -> Result<()> {
        let id = view["id"].as_str().unwrap();
        let sid = view["session"].as_str().unwrap();
        let mut s = r.input.store.lock().unwrap();
        let mut views = self.views.lock().unwrap();
        let same = views.get(id) == Some(view);
        let persisted = if persist {
            let mut row=s.resource(id)?.unwrap_or_else(||json!({"id":id,"session":sid,"root":view["root"],"kind":view["kind"],"state":view["state"],"updatedAt":now()}));
            for k in ["state", "command", "startedAt"] {
                row[k] = view[k].clone();
            }
            if let Some(code) = view.get("exitCode") {
                row["exitCode"] = code.clone()
            } else {
                row.as_object_mut().unwrap().remove("exitCode");
            }
            s.put_resource(&row)?.revisions.get(sid).copied()
        } else {
            None
        };
        if same && persisted.is_none() {
            return Ok(());
        }
        let rev = match persisted {
            Some(n) => n,
            None => s.advance_transient_revision(sid)?,
        };
        views.insert(id.into(), view.clone());
        drop(views);
        drop(s);
        if let Ok(e) = r.entry(sid) {
            e.publish(json!({"v":1,"session":sid,"rev":rev,"change":{"type":"process.updated","process":view}}));
        }
        Ok(())
    }
    pub(crate) fn register(&self, id: &str, p: Arc<dyn AgentRuntimeProcess>) {
        self.handles.lock().unwrap().insert(id.into(), p);
    }
    pub(crate) fn remove_handle(&self, id: &str) {
        self.handles.lock().unwrap().shift_remove(id);
        self.views.lock().unwrap().shift_remove(id);
    }
    pub(crate) fn handle(&self, id: &str) -> Option<Arc<dyn AgentRuntimeProcess>> {
        self.handles.lock().unwrap().get(id).cloned()
    }
    pub(crate) fn live_count(&self) -> usize {
        let handles = self.handles.lock().unwrap();
        let views = self.views.lock().unwrap();
        handles
            .keys()
            .filter(|id| views.get(*id).is_some_and(|v| v["state"] == "running"))
            .count()
    }
    pub(crate) fn views(&self, rows: &[Arc<Value>]) -> Vec<Value> {
        let views = self.views.lock().unwrap();
        rows.iter()
            .map(|row| {
                views
                    .get(row["id"].as_str().unwrap())
                    .cloned()
                    .unwrap_or_else(|| resource_view(row))
            })
            .collect()
    }
}
impl Registry {
    fn process_root(&self, sid: &str, root: &Value) -> Result<()> {
        if self.input.store.lock().unwrap().session_metadata(sid)?["root"] != *root {
            Err(reject("forbidden"))
        } else {
            Ok(())
        }
    }
    fn process_row(&self, sid: &str, id: &str) -> Result<Value> {
        let s = self.input.store.lock().unwrap();
        let session = s.session_metadata(sid)?;
        let row = s
            .resource(id)?
            .filter(|r| session["state"] == "open" && session["root"] == r["root"])
            .ok_or_else(|| unavailable("Process not found in the authorized session scope."))?;
        let mut creator = s
            .find_session_metadata(row["session"].as_str().unwrap())?
            .filter(|c| c["root"] == row["root"])
            .ok_or_else(|| unavailable("Process creator identity is invalid."))?;
        let mut seen = HashSet::new();
        while creator["id"] != sid {
            let next = creator["parent"]
                .as_str()
                .filter(|p| seen.insert((*p).to_owned()))
                .ok_or_else(|| unavailable("Process belongs to another session lineage."))?;
            creator = s
                .find_session_metadata(next)?
                .filter(|c| c["root"] == row["root"])
                .ok_or_else(|| unavailable("Process belongs to another session lineage."))?;
        }
        Ok(row)
    }
    pub(crate) async fn process_query(&self, req: &Value) -> Result<Value> {
        let sid = req["session"].as_str().unwrap();
        let p = &req["params"];
        self.process_root(sid, &p["root"])?;
        if req["op"] == "processes.list" {
            let rows = self
                .input
                .store
                .lock()
                .unwrap()
                .resources(p["root"].as_str())?;
            return page(self.processes.views(&rows), p);
        }
        let id = p["resourceId"].as_str().unwrap();
        let row = self.process_row(sid, id)?;
        let offset = p["offset"].as_u64().unwrap();
        let mut result = json!({"resourceId":id,"data":"","offset":offset,"nextOffset":offset});
        if let Some(process) = self.processes.handle(id) {
            let limit = p["limit"].as_u64().unwrap() as usize;
            let snapshot = process
                .read(
                    offset,
                    &ProcessReadOptions {
                        max_bytes: Some(limit),
                        ..Default::default()
                    },
                )
                .await
                .map_err(unavailable)?;
            self.check()?;
            self.process_row(sid, id)?;
            if snapshot.next_offset != offset + snapshot.output.len() as u64
                || snapshot.output.len() > limit
            {
                return Err(Error::new(
                    "resync_required",
                    "Process output range is no longer retained.",
                ));
            }
            result["data"] = STANDARD.encode(snapshot.output).into();
            result["nextOffset"] = snapshot.next_offset.into();
            result["state"] = if snapshot.running {
                "running"
            } else {
                "exited"
            }
            .into();
            if let Some(code) = snapshot.exit_code {
                result["exitCode"] = code.into();
            }
        } else {
            if row["kind"] == "detached" {
                return Err(unavailable("Detached output identity is unavailable."));
            }
            result["state"] = match row["state"].as_str() {
                Some("exited") => "exited",
                Some("interrupted") => "interrupted",
                _ => "missing",
            }
            .into();
            if let Some(code) = row.get("exitCode") {
                result["exitCode"] = code.clone();
            }
        }
        Ok(result)
    }
    pub(crate) async fn process_mutation(&self, cmd: &Command, sid: &str) -> Result<Value> {
        let p = &cmd.request["params"];
        self.process_root(sid, &p["root"])?;
        let id = p["resourceId"].as_str().unwrap();
        let row = self.process_row(sid, id)?;
        let process = self.processes.handle(id);
        let writing = cmd.request["op"] == "processes.write";
        if writing
            && (process.is_none()
                || self
                    .processes
                    .views
                    .lock()
                    .unwrap()
                    .get(id)
                    .is_none_or(|v| v["controllable"] != true))
        {
            return Err(unavailable("Process stdin is unavailable."));
        }
        if !writing && process.is_none() && row["state"] != "exited" {
            return Err(unavailable("Process identity is missing or unverified."));
        }
        self.commit(cmd, sid)?;
        if writing {
            let data = STANDARD
                .decode(p["data"].as_str().unwrap())
                .map_err(unavailable)?;
            process.unwrap().write(&data).await.map_err(unavailable)?;
            self.process_row(sid, id)?;
            Ok(json!({"writtenBytes":data.len()}))
        } else {
            if let Some(process) = process {
                let signal = if p["signal"] == "SIGKILL" {
                    TerminationSignal::Kill
                } else {
                    TerminationSignal::Term
                };
                process.terminate(signal).await.map_err(unavailable)?;
                process
                    .read(
                        0,
                        &ProcessReadOptions {
                            max_bytes: Some(0),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(unavailable)?;
            }
            let entry = self.entry(sid)?;
            if row["kind"] == "foreground" && id.starts_with("foreground:") {
                entry
                    .shells
                    .subscribe()
                    .wait_for(|shells| !shells.contains_key(id))
                    .await
                    .map_err(unavailable)?;
                entry.flush().await?;
            }
            self.process_row(sid, id)?;
            Ok(json!({}))
        }
    }
}
fn page(mut entries: Vec<Value>, p: &Value) -> Result<Value> {
    entries.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let scope = felan_json::to_string(&json!(["processes", p["root"]]));
    let start = if let Some(cursor) = p["cursor"].as_str() {
        let token = URL_SAFE_NO_PAD
            .decode(cursor)
            .ok()
            .and_then(|b| felan_json::parse(std::str::from_utf8(&b).ok()?).ok())
            .filter(|v| {
                v.as_array().is_some_and(|a| a.len() == 2) && v[0] == scope && v[1].is_string()
            })
            .ok_or_else(|| reject("resync_required"))?;
        entries
            .iter()
            .position(|v| v["id"] == token[1])
            .ok_or_else(|| reject("resync_required"))?
            + 1
    } else {
        0
    };
    let mut size = 0;
    let limit = p["limit"]
        .as_u64()
        .unwrap_or(felan_protocol::limits::PAGE_ENTRIES as u64) as usize;
    let total = entries.len();
    let mut result = Vec::new();
    for entry in entries.into_iter().skip(start).take(limit) {
        size += felan_json::to_string(&entry).len();
        if size > felan_protocol::limits::PAGE_BYTES / 2 {
            if result.is_empty() {
                return Err(reject("unavailable"));
            }
            break;
        }
        result.push(entry)
    }
    let cursor = (start + result.len() < total).then(|| {
        URL_SAFE_NO_PAD.encode(felan_json::to_string(&json!([
            scope,
            result.last().unwrap()["id"]
        ])))
    });
    let mut response = json!({"entries":result});
    if let Some(cursor) = cursor {
        response["cursor"] = cursor.into()
    }
    Ok(response)
}
