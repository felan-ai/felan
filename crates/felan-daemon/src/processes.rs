use crate::{
    Error, Result, admission::Command, commands::reject, lifecycle::now, registry::Registry,
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use felan_runtime::{
    AgentRuntime, AgentRuntimeProcess, FileReadOptions, ProcessReadOptions, StorageScope,
    TerminationSignal,
};
use indexmap::{IndexMap, IndexSet};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::OpenOptions,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub struct DetachedProcess {
    pub id: String,
    pub command: String,
    pub started_at: u64,
    pub start_identity: Option<String>,
    pub state: &'static str,
    pub output: PathBuf,
    pub exit_code: Option<i64>,
    pub notice_pending: bool,
}

#[async_trait::async_trait]
pub trait DetachedProcessAdapter: Send + Sync {
    fn describe(&self, root: &Path, path: &Path, content: &[u8])
    -> Result<Option<DetachedProcess>>;
    async fn verified(&self, runtime: Arc<dyn AgentRuntime>, id: &str) -> Result<bool>;
    async fn stop(&self, runtime: Arc<dyn AgentRuntime>, id: &str, signal: &str) -> Result<()>;
}

#[derive(Default)]
pub(crate) struct Processes {
    // Take the control store lock before process state when an operation needs both.
    state: Mutex<ProcessState>,
    #[cfg(test)]
    handle_change_gate: Option<Arc<std::sync::Barrier>>,
}

#[derive(Default)]
struct ProcessState {
    views: IndexMap<String, Value>,
    handles: IndexMap<String, Arc<dyn AgentRuntimeProcess>>,
    /// Stdio processes that carry a service protocol. They do not count as live work.
    transports: IndexSet<String>,
}
fn unavailable(e: impl ToString) -> Error {
    Error::new("unavailable", e.to_string())
}
fn read_detached_output(
    owner: &crate::ownership::DaemonOwnership,
    path: &Path,
    offset: u64,
    limit: u64,
) -> Result<Vec<u8>> {
    if owner.assert_owns_path(path)? != path {
        return Err(Error::new(
            "ownership_lost",
            "Owned file changed its canonical destination.",
        ));
    }
    let check = felan_store::guard_owned_paths(owner, &[path])?;
    let pin = path.symlink_metadata()?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let inspect = |file: &std::fs::File| -> Result<u64> {
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || meta.uid() != owner.target().uid() {
            return Err(Error::new(
                "invalid_request",
                "Expected an unchanged regular file with one owned link.",
            ));
        }
        if (meta.dev(), meta.ino()) != (pin.dev(), pin.ino()) {
            return Err(Error::new("ownership_lost", "File identity changed."));
        }
        check()?;
        Ok(meta.len())
    };
    if offset > inspect(&file)? {
        return Err(Error::new(
            "resync_required",
            "Output range is no longer retained.",
        ));
    }
    let mut data = Vec::new();
    file.seek(SeekFrom::Start(offset))?;
    (&mut file).take(limit).read_to_end(&mut data)?;
    if inspect(&file)? < offset + data.len() as u64 {
        return Err(Error::new(
            "resync_required",
            "Output shrank during the read.",
        ));
    }
    Ok(data)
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
        r.with_revision_store(sid, |s, entry| {
            let mut state = self.state.lock().unwrap();
            let cached = state.views.get(id);
            let prior = if persist || cached.is_none() {
                s.resource(id)?
            } else {
                None
            };
            let same = cached.map_or_else(
                || {
                    prior
                        .as_ref()
                        .is_some_and(|row| resource_view(row) == *view)
                },
                |previous| previous == view,
            );
            let persisted = if persist {
                let mut row=prior.unwrap_or_else(||json!({"id":id,"session":sid,"root":view["root"],"kind":view["kind"],"state":view["state"],"updatedAt":now()}));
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
            state.views.insert(id.into(), view.clone());
            drop(state);
            if let Some(e) = entry {
                r.publish_revisioned(e, json!({"v":1,"session":sid,"rev":rev,"change":{"type":"process.updated","process":view}}))?;
            }
            Ok(())
        })
    }
    pub(crate) fn register(&self, id: &str, p: Arc<dyn AgentRuntimeProcess>, transport: bool) {
        let mut state = self.state.lock().unwrap();
        let previous = state.handles.insert(id.into(), p);
        #[cfg(test)]
        self.pause_after_handle_change();
        if transport {
            state.transports.insert(id.into());
        }
        drop(state);
        drop(previous);
    }
    pub(crate) fn remove_handle(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        let removed = state.handles.shift_remove(id);
        #[cfg(test)]
        self.pause_after_handle_change();
        state.transports.shift_remove(id);
        state.views.shift_remove(id);
        drop(state);
        drop(removed);
    }
    #[cfg(test)]
    fn pause_after_handle_change(&self) {
        if let Some(gate) = &self.handle_change_gate {
            gate.wait();
            gate.wait();
        }
    }
    pub(crate) fn handle(&self, id: &str) -> Option<Arc<dyn AgentRuntimeProcess>> {
        self.state.lock().unwrap().handles.get(id).cloned()
    }
    pub(crate) fn live_count(&self) -> usize {
        let state = self.state.lock().unwrap();
        state
            .handles
            .keys()
            .filter(|id| !state.transports.contains(*id))
            .filter(|id| {
                state
                    .views
                    .get(*id)
                    .is_some_and(|v| v["state"] == "running")
            })
            .count()
    }
    pub(crate) fn blocks_eviction(&self, rows: &[Arc<Value>], session: Option<&str>) -> bool {
        let state = self.state.lock().unwrap();
        rows.iter().any(|row| {
            session.is_none_or(|id| row["session"] == id)
                && matches!(row["state"].as_str(), Some("running" | "reconciling"))
                && !state.transports.contains(row["id"].as_str().unwrap())
        })
    }
    pub(crate) fn views(&self, rows: &[Arc<Value>]) -> Vec<Value> {
        let state = self.state.lock().unwrap();
        rows.iter()
            .map(|row| {
                state
                    .views
                    .get(row["id"].as_str().unwrap())
                    .cloned()
                    .unwrap_or_else(|| resource_view(row))
            })
            .collect()
    }
}
impl Registry {
    pub(crate) async fn dispose_child_processes(&self, session: &str, root: &str) -> Result<()> {
        let rows = self.input.store.lock().unwrap().resources(Some(root))?;
        for row in rows.iter().filter(|row| row["session"] == session) {
            if let Some(process) = self.processes.handle(row["id"].as_str().unwrap()) {
                process.dispose().await.map_err(unavailable)?;
            }
        }
        Ok(())
    }

    pub(crate) fn observe_detached_process(
        &self,
        sid: &str,
        storage: &Path,
        path: &Path,
        content: &[u8],
    ) -> Result<()> {
        let Some(adapter) = &self.process_adapter else {
            return Ok(());
        };
        let path = storage.join(path);
        let Some(process) = adapter.describe(storage, &path, content)? else {
            return Ok(());
        };
        self.store_detached_process(sid, &path, process, false)
    }

    fn store_detached_process(
        &self,
        sid: &str,
        path: &Path,
        p: DetachedProcess,
        controllable: bool,
    ) -> Result<()> {
        self.with_revision_store(sid, |store, entry| {
            let prior = store.resource(&p.id)?;
            let root = store.session_metadata(sid)?["root"].clone();
            if prior.as_ref().is_some_and(|r| {
                r["session"] != sid
                    || r["reference"] != json!(path)
                    || r["startIdentity"].as_str() != p.start_identity.as_deref()
            }) {
                return Err(unavailable("Background job identity changed."));
            }
            let state = p.state;
            let command = crate::projection::bounded_text(&p.command, 16384);
            let mut processes = self.processes.state.lock().unwrap();
            let previous = processes.views.get(&p.id);
            let fallback = if previous.is_none() {
                prior.as_ref().map(resource_view)
            } else {
                None
            };
            let mut row = prior.unwrap_or_else(|| {
                let mut row = json!({"id":p.id,"session":sid,"root":root,"kind":"detached","state":state,"reference":path});
                if let Some(identity) = p.start_identity {
                    row["startIdentity"] = identity.into();
                }
                row["updatedAt"] = now().into();
                row
            });
            row["state"] = state.into();
            row["command"] = command.into();
            row["startedAt"] = p.started_at.into();
            if p.notice_pending {
                row["notice"] = "pending".into();
            } else {
                row.as_object_mut().unwrap().shift_remove("notice");
            }
            if let Some(code) = p.exit_code.filter(|_| state == "exited") {
                row["exitCode"] = code.into();
            } else if state != "exited" {
                row.as_object_mut().unwrap().shift_remove("exitCode");
            }
            let mut view = resource_view(&row);
            view["controllable"] = (controllable && state == "running").into();
            let commit = store.put_resource(&row)?;
            if commit.revisions.is_empty() && previous.or(fallback.as_ref()) == Some(&view) {
                return Ok(());
            }
            let rev = match commit.revisions.get(sid) {
                Some(rev) => *rev,
                None => store.advance_transient_revision(sid)?,
            };
            processes.views.insert(p.id, view.clone());
            drop(processes);
            if let Some(e) = entry {
                self.publish_revisioned(e, json!({"v":1,"session":sid,"rev":rev,"change":{"type":"process.updated","process":view}}))?;
            }
            Ok(())
        })
    }

    async fn detached_info(
        &self,
        row: &Value,
        runtime: &dyn AgentRuntime,
    ) -> Result<(PathBuf, DetachedProcess)> {
        let changed = || unavailable("Detached output identity changed.");
        let start = row["startIdentity"]
            .as_str()
            .ok_or_else(|| unavailable("Detached output identity is unavailable."))?;
        let storage = runtime.storage(StorageScope::Session);
        let reference = PathBuf::from(row["reference"].as_str().ok_or_else(changed)?);
        let adapter = self.process_adapter.as_ref().ok_or_else(changed)?;
        if !reference.starts_with(storage.root()) {
            return Err(changed());
        }
        let bytes = storage
            .read_file(
                &reference,
                &FileReadOptions {
                    max_bytes: Some(65536),
                },
            )
            .await
            .map_err(unavailable)?;
        let info = adapter
            .describe(storage.root(), &reference, &bytes)?
            .filter(|p| row["id"] == p.id && p.start_identity.as_deref() == Some(start))
            .ok_or_else(changed)?;
        Ok((reference, info))
    }

    fn detached_runtime(&self, row: &Value) -> Result<Arc<dyn AgentRuntime>> {
        Ok(self
            .entry(row["session"].as_str().unwrap())
            .or_else(|_| self.entry(row["root"].as_str().unwrap()))?
            .process_runtime
            .clone())
    }

    pub(crate) async fn refresh_processes(
        &self,
        root: &str,
        runtime: Arc<dyn AgentRuntime>,
    ) -> Result<()> {
        let rows = self.input.store.lock().unwrap().resources(Some(root))?;
        for row in rows {
            let id = row["id"].as_str().unwrap();
            let process = {
                let state = self.processes.state.lock().unwrap();
                state.handles.get(id).map(|process| {
                    let offset = state
                        .views
                        .get(id)
                        .and_then(|view| view["outputOffset"].as_u64())
                        .unwrap_or_default();
                    (process.clone(), offset)
                })
            };
            if let Some((process, offset)) = process {
                let _ = process
                    .read(
                        offset,
                        &ProcessReadOptions {
                            max_bytes: Some(0),
                            ..Default::default()
                        },
                    )
                    .await;
                self.check()?;
            } else if row["kind"] == "detached" {
                let creator = row["session"].as_str().unwrap();
                let runtime = self
                    .entry(creator)
                    .map_or_else(|_| runtime.clone(), |entry| entry.process_runtime.clone());
                self.refresh_detached(&row, runtime).await?;
            } else if row["state"] == "running" {
                self.check()?;
                let mut view = resource_view(&row);
                view["state"] = "interrupted".into();
                self.processes.update(self, &view, true)?;
            }
        }
        Ok(())
    }

    async fn refresh_detached(&self, row: &Value, runtime: Arc<dyn AgentRuntime>) -> Result<bool> {
        if row["state"] == "exited"
            || row["startIdentity"].as_str().is_none()
            || row["reference"].as_str().is_none()
        {
            return Ok(false);
        }
        let creator = row["session"].as_str().unwrap();
        let record = self.detached_info(row, runtime.as_ref()).await;
        self.check()?;
        let Ok((reference, mut info)) = record else {
            if row["state"] != "missing" {
                let mut view = resource_view(row);
                view["state"] = "missing".into();
                self.processes.update(self, &view, true)?;
            }
            return Ok(false);
        };
        let mut verified = false;
        if info.state == "running" {
            let Some(adapter) = &self.process_adapter else {
                return Ok(false);
            };
            let inspection = adapter.verified(runtime.clone(), &info.id).await;
            self.check()?;
            let Ok(identity_verified) = inspection else {
                return Ok(false);
            };
            let record = self.detached_info(row, runtime.as_ref()).await;
            self.check()?;
            let Ok((_, current)) = record else {
                return Ok(false);
            };
            info = current;
            verified = info.state == "running" && identity_verified;
            if info.state == "running" && !verified {
                info.state = "reconciling";
            }
        }
        self.store_detached_process(creator, &reference, info, verified)?;
        Ok(verified)
    }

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
                let runtime = self
                    .entry(row["root"].as_str().unwrap())?
                    .process_runtime
                    .clone();
                let (_, info) = self.detached_info(&row, runtime.as_ref()).await?;
                let current = self.process_row(sid, id)?;
                if current["reference"] != row["reference"]
                    || current["startIdentity"] != row["startIdentity"]
                    || current["kind"] != "detached"
                {
                    return Err(unavailable("Detached output identity changed."));
                }
                let data = read_detached_output(
                    &self.input.owner,
                    &info.output,
                    offset,
                    p["limit"].as_u64().unwrap(),
                )?;
                result["data"] = STANDARD.encode(&data).into();
                result["nextOffset"] = (offset + data.len() as u64).into();
                result["state"] = if current["state"] == "exited" {
                    current["state"].clone()
                } else if current["state"] == "reconciling" {
                    "interrupted".into()
                } else if info.state == "running" {
                    current["state"].clone()
                } else {
                    info.state.into()
                };
                let exit_code = if current["state"] == "exited" {
                    current["exitCode"].as_i64().or(info.exit_code)
                } else {
                    info.exit_code
                };
                if let Some(code) = exit_code.filter(|_| result["state"] == "exited") {
                    result["exitCode"] = code.into();
                }
                return Ok(result);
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
        let writing = cmd.request["op"] == "processes.write";
        let process = {
            let state = self.processes.state.lock().unwrap();
            let handle = state.handles.get(id);
            if writing
                && (handle.is_none()
                    || state
                        .views
                        .get(id)
                        .is_none_or(|v| v["controllable"] != true))
            {
                return Err(unavailable("Process stdin is unavailable."));
            }
            handle.cloned()
        };
        let detached = !writing && process.is_none() && row["kind"] == "detached";
        let verified = detached
            && self
                .refresh_detached(&row, self.detached_runtime(&row)?)
                .await?;
        let row = if detached {
            self.process_row(sid, id)?
        } else {
            row
        };
        if !writing && process.is_none() && row["state"] != "exited" && !verified {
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
            if verified {
                let runtime = self.detached_runtime(&row)?;
                self.detached_info(&row, runtime.as_ref()).await?;
                let signal = if p["signal"] == "SIGKILL" {
                    "SIGKILL"
                } else {
                    "SIGTERM"
                };
                self.process_adapter
                    .as_ref()
                    .unwrap()
                    .stop(runtime.clone(), id, signal)
                    .await?;
                self.refresh_detached(&self.process_row(sid, id)?, runtime)
                    .await?;
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use felan_runtime::ProcessSnapshot;
    use std::{sync::Barrier, thread};

    struct Process;

    #[async_trait::async_trait]
    impl AgentRuntimeProcess for Process {
        fn pid(&self) -> Option<u32> {
            None
        }
        async fn read(
            &self,
            _: u64,
            _: &ProcessReadOptions,
        ) -> felan_runtime::Result<ProcessSnapshot> {
            unreachable!()
        }
        async fn write(&self, _: &[u8]) -> felan_runtime::Result<()> {
            unreachable!()
        }
        async fn interrupt(&self) -> felan_runtime::Result<()> {
            unreachable!()
        }
        async fn terminate(&self, _: TerminationSignal) -> felan_runtime::Result<()> {
            unreachable!()
        }
        async fn dispose(&self) -> felan_runtime::Result<()> {
            unreachable!()
        }
    }

    fn inspect_during_handle_change<T>(
        processes: &mut Processes,
        change: impl FnOnce(&Processes) + Send,
        inspect: impl FnOnce(&Processes) -> T,
    ) -> Option<T> {
        let gate = Arc::new(Barrier::new(2));
        processes.handle_change_gate = Some(gate.clone());
        let partial = thread::scope(|scope| {
            let processes = &*processes;
            let worker = scope.spawn(move || change(processes));
            gate.wait();
            let partial = processes
                .state
                .try_lock()
                .is_ok()
                .then(|| inspect(processes));
            gate.wait();
            worker.join().unwrap();
            partial
        });
        processes.handle_change_gate = None;
        partial
    }

    #[test]
    fn transport_registration_cannot_appear_as_live_work() {
        let mut processes = Processes::default();
        processes
            .state
            .get_mut()
            .unwrap()
            .views
            .insert("transport".into(), json!({"state":"running"}));
        let partial = inspect_during_handle_change(
            &mut processes,
            |processes| processes.register("transport", Arc::new(Process), true),
            Processes::live_count,
        );
        assert_eq!(partial, None, "counted a half-registered transport");
        assert!(processes.handle("transport").is_some());
        assert_eq!(processes.live_count(), 0);
    }

    #[test]
    fn handle_removal_cannot_leave_transport_and_view_visible() {
        let mut processes = Processes::default();
        let rows = [Arc::new(json!({"id":"transport","state":"running"}))];
        processes
            .state
            .get_mut()
            .unwrap()
            .views
            .insert("transport".into(), json!({"controllable":true}));
        processes.register("transport", Arc::new(Process), true);
        assert!(!processes.blocks_eviction(&rows, None));
        let partial = inspect_during_handle_change(
            &mut processes,
            |processes| processes.remove_handle("transport"),
            |processes| {
                (
                    processes.handle("transport").is_some(),
                    processes.blocks_eviction(&rows, None),
                    processes.views(&rows)[0]["controllable"].as_bool(),
                )
            },
        );
        assert_eq!(partial, None, "read a partially removed transport");
        assert!(processes.handle("transport").is_none());
        assert!(processes.blocks_eviction(&rows, None));
        assert_eq!(processes.views(&rows)[0]["controllable"], false);
    }
}
