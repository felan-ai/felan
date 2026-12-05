use crate::{
    manager::BackgroundBashManager,
    output::{Page, clip},
    store::text,
};
use felan_extension::{Result, ui::*};
use felan_runtime::CancellationToken;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;

pub(crate) struct Presentation {
    m: Arc<BackgroundBashManager>,
    ui: Arc<dyn ExtensionUi>,
    end: CancellationToken,
    active: Mutex<Option<View>>,
    cleanup: Mutex<Option<tokio::task::JoinHandle<Result<()>>>>,
}
struct View {
    id: String,
    view: Value,
    doc: Value,
    revision: u64,
    doc_rev: u64,
    handles: [Option<Arc<dyn ElementHandle>>; 2],
    page: Page,
    cursors: Vec<(Option<String>, usize)>,
    index: usize,
    history: bool,
    search: String,
    selected: Option<String>,
    chunks: Vec<String>,
    chunk: usize,
    loading: bool,
    error: bool,
    closed: bool,
}
impl View {
    fn new() -> Self {
        Self {
            id: format!("processes-{}", uuid::Uuid::now_v7()),
            view: Value::Null,
            doc: Value::Null,
            revision: 0,
            doc_rev: 0,
            handles: [None, None],
            page: Page {
                jobs: vec![],
                scanned: 0,
                cursor: None,
            },
            cursors: vec![(None, 0)],
            index: 0,
            history: false,
            search: String::new(),
            selected: None,
            chunks: vec![String::new()],
            chunk: 0,
            loading: false,
            error: false,
            closed: false,
        }
    }
    async fn close_doc(&mut self) -> Result<()> {
        self.doc = Value::Null;
        if let Some(h) = &self.handles[1] {
            h.close().await?;
            self.handles[1] = None
        }
        Ok(())
    }
    async fn close(&mut self) -> Result<()> {
        close_handles(std::mem::take(&mut self.handles)).await
    }
    fn view(&self) -> Value {
        let rows:Vec<_>=self.page.jobs.iter().map(|j|{let cmd=text(j,"command");let cut=clip(cmd,512);json!({"id":j["id"],"values":{"command":plain(cut),"clipped":cmd!=cut,"status":j["status"],"started":j["startedAt"],"stdin":j["executionMode"]=="pty"},"fallback":format!("{}: {}",text(j,"id"),text(j,"status"))})}).collect();
        let n = rows.len();
        let running = self
            .page
            .jobs
            .iter()
            .filter(|v| v["status"] == "running")
            .count();
        let has = self.page.cursor.is_some();
        let next = self.history && has;
        let mut actions =
            vec![json!({"id":"read","label":"Read output","target":"item","outcome":"submit"})];
        let mut paging = json!({});
        if self.index > 0 {
            actions.push(action("previous", "Previous processes"));
            paging["previousActionId"] = json!("previous")
        }
        if next {
            actions.push(action(
                "next",
                if n == 0 {
                    "Continue scanning"
                } else {
                    "Next processes"
                },
            ));
            paging["nextActionId"] = json!("next")
        }
        actions.push(if self.history {
            action("recent", "Recent 10")
        } else {
            action("history", "Show all history")
        });
        let mut search = action("search", "Search all history");
        search["input"] = json!({"fields":[{"id":"query","label":"Command or process ID (empty for all history)","kind":"string","required":true,"maxLength":256}],"defaults":{"query":self.search}});
        actions.extend([search, action("refresh", "Refresh"), close_action()]);
        let scope = if !self.search.is_empty() {
            format!("Process search: {}", plain(&self.search))
        } else if self.history {
            "Process history".into()
        } else {
            "Recent processes".into()
        };
        let prefix = if self.history {
            format!(
                "Page {} · {} records scanned. ",
                self.index + 1,
                self.cursors[self.index].1 + self.page.scanned
            )
        } else {
            "Newest 10. ".into()
        };
        let fallback = if self.loading {
            "Loading processes…".into()
        } else if self.error {
            "Could not load processes. Refresh to retry, or choose a scope again.".into()
        } else {
            format!(
                "{prefix}{}",
                match (n, has) {
                    (0, true) => "No matches in this batch; more history remains.",
                    (0, false) if !self.search.is_empty() => "No matching processes.",
                    (0, false) => "No background processes.",
                    (_, true) => "More history available.",
                    _ => "End of history.",
                }
            )
        };
        let mut view = json!({"id":self.id,"kind":"view","hint":{"id":"felan.processes","version":"1"},"revision":self.revision+1,"title":format!("{scope} · {n} shown ({running} running on page)"),"fallback":fallback,"fields":[{"id":"command","label":"Command","valueKind":"text"},{"id":"clipped","label":"Command clipped","valueKind":"boolean"},{"id":"status","label":"State","valueKind":"text"},{"id":"started","label":"Started (epoch ms)","valueKind":"number"},{"id":"stdin","label":"Interactive stdin","valueKind":"boolean"}],"items":rows,"actions":actions,"query":{"actionId":"search","values":{"query":self.search}}});
        if next || self.index > 0 {
            view["paging"] = paging
        }
        view
    }
    fn document(&self) -> Option<Value> {
        let id = self.selected.as_deref()?;
        let job = self.page.jobs.iter().find(|v| v["id"] == id)?;
        let mut acts = vec![action("list", "Back to processes")];
        if self.chunk > 0 {
            acts.push(action("previous-output", "Previous output"))
        }
        if self.chunk + 1 < self.chunks.len() {
            acts.push(action("next-output", "Next output"))
        }
        acts.push(action("refresh", "Refresh output"));
        if job["status"] == "running" {
            for (id, l) in [("stop", "Stop process"), ("kill", "Kill process")] {
                let mut a = action(id, l);
                a["destructive"] = json!(true);
                acts.push(a)
            }
            if job["executionMode"] == "pty" {
                let mut a = action("write", "Send exact stdin");
                a["input"] = json!({"fields":[{"id":"chars","kind":"string","label":"Exact text or control bytes","required":true,"maxLength":32768,"multiline":true}]});
                acts.push(a)
            }
        }
        acts.push(close_action());
        let state = text(job, "status");
        let page = self.chunk + 1;
        let count = self.chunks.len();
        let cmd = text(job, "command");
        let cut = clip(cmd, 512);
        let clipped = if cut != cmd { " (clipped)" } else { "" };
        let out = &self.chunks[self.chunk];
        Some(
            json!({"id":format!("{}-log",self.id),"kind":"document","hint":{"id":"felan.processes","version":"1"},"revision":self.doc_rev+1,"title":format!("Output: {id}"),"fallback":format!("Output page {page} of {count}; process {state}."),"markdown":format!("State: {state}\n\nCommand{clipped}: {}\n\nOutput page {page} of {count}:\n\n{}",markdown(cut),if out.is_empty(){"(no output)".into()}else{markdown(out)}),"actions":acts}),
        )
    }
}
async fn close_handles(handles: [Option<Arc<dyn ElementHandle>>; 2]) -> Result<()> {
    let mut failed = false;
    for h in handles.into_iter().flatten() {
        failed |= h.close().await.is_err()
    }
    if failed {
        Err("Process view cleanup failed.".into())
    } else {
        Ok(())
    }
}
fn action(id: &str, l: &str) -> Value {
    json!({"id":id,"label":l,"target":"element","outcome":"submit"})
}
fn close_action() -> Value {
    json!({"id":"close","label":"Close process view","target":"element","outcome":"cancel"})
}
fn plain(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() && !matches!(c, '\t' | '\n') {
                format!("\\u{:04x}", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect()
}
fn markdown(s: &str) -> String {
    let mut out = String::new();
    for c in plain(s).chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => {
                if r#"\`*_{}[]()#+.!|~-"#.contains(c) {
                    out.push('\\')
                }
                out.push(c)
            }
        }
    }
    out
}
pub fn split_process_log(s: &str) -> Vec<String> {
    let mut s = &s[s.ceil_char_boundary(s.len().saturating_sub(128 * 1024))..];
    s = s.strip_prefix('\u{feff}').unwrap_or(s);
    let mut chunks = vec![];
    while !s.is_empty() {
        let c = clip(s, 24 * 1024);
        chunks.push(c.into());
        s = &s[c.len()..]
    }
    if chunks.is_empty() {
        chunks.push(String::new())
    }
    chunks
}
impl Presentation {
    pub fn new(m: Arc<BackgroundBashManager>, ui: Arc<dyn ExtensionUi>) -> Arc<Self> {
        Arc::new(Self {
            m,
            ui,
            end: CancellationToken::new(),
            active: Mutex::new(None),
            cleanup: Mutex::new(None),
        })
    }
    pub async fn show(self: &Arc<Self>) -> Result<()> {
        let mut lock = self.active.lock().await;
        if self.end.is_cancelled() {
            return Err("Process presentation is disposed.".into());
        }
        if lock.as_ref().is_some_and(|v| !v.closed) {
            return Err("A process view is already open.".into());
        }
        self.join_cleanup().await?;
        let mut v = View::new();
        match self.load(&mut v, true, &self.end).await {
            Ok(()) => {
                *lock = Some(v);
                Ok(())
            }
            Err(e) => {
                self.join_cleanup().await?;
                v.close().await?;
                Err(e)
            }
        }
    }
    pub async fn refresh(self: &Arc<Self>) -> Result<()> {
        let mut lock = self.active.lock().await;
        if let Some(v) = lock.as_mut()
            && !v.closed
            && !self.end.is_cancelled()
        {
            self.load(v, false, &self.end).await?
        }
        Ok(())
    }
    async fn join_cleanup(&self) -> Result<()> {
        if let Some(task) = self.cleanup.lock().await.take() {
            task.await.map_err(|e| e.to_string())??
        }
        Ok(())
    }
    pub fn cancel(&self) {
        self.end.cancel()
    }
    pub async fn dispose(&self) -> Result<()> {
        self.end.cancel();
        if let Some(mut v) = self.active.lock().await.take() {
            v.close().await?
        }
        self.join_cleanup().await
    }
    fn check(&self, s: &CancellationToken) -> Result<()> {
        if self.end.is_cancelled() || s.is_cancelled() {
            Err("Process view is closed.".into())
        } else {
            Ok(())
        }
    }
    async fn load(
        self: &Arc<Self>,
        v: &mut View,
        loading: bool,
        s: &CancellationToken,
    ) -> Result<()> {
        v.error = false;
        if loading {
            v.loading = true;
            self.publish(v, s).await?
        }
        let mut args = json!({"limit":10,"search":v.search});
        if let Some(c) = &v.cursors[v.index].0 {
            args["cursor"] = json!(c)
        }
        let page = self.m.query(&args).await;
        self.check(s)?;
        v.loading = false;
        match page {
            Ok(p) => v.page = p,
            Err(e) => {
                v.error = true;
                self.publish(v, s).await?;
                return Err(e.to_string());
            }
        }
        if let Some(id) = &v.selected {
            if v.page.jobs.iter().any(|j| j["id"] == *id) {
                v.chunks =
                    split_process_log(&self.m.tail(id, 2000).await.map_err(|e| e.to_string())?);
                v.chunk = v.chunks.len() - 1
            } else {
                v.selected = None
            }
        }
        self.publish(v, s).await?;
        if v.selected.is_none() {
            v.close_doc().await?
        }
        Ok(())
    }
    async fn publish(self: &Arc<Self>, v: &mut View, s: &CancellationToken) -> Result<()> {
        let r = self.publish_current(v, s).await;
        if r.is_err() && !v.closed {
            v.closed = true;
            let handles = std::mem::take(&mut v.handles);
            *self.cleanup.lock().await = Some(tokio::spawn(close_handles(handles)));
        }
        r
    }
    async fn publish_current(self: &Arc<Self>, v: &mut View, s: &CancellationToken) -> Result<()> {
        self.check(s)?;
        let mut view = v.view();
        let rev = view["revision"].clone();
        view["revision"] = v.view["revision"].clone();
        let changed = view != v.view;
        view["revision"] = rev;
        if changed {
            self.present(v, 0, &view).await?;
            v.revision += 1;
            v.view = view
        }
        self.check(s)?;
        if let Some(doc) = v.document() {
            self.present(v, 1, &doc).await?;
            v.doc_rev += 1;
            v.doc = doc
        }
        self.check(s)
    }
    async fn present(self: &Arc<Self>, v: &mut View, idx: usize, data: &Value) -> Result<()> {
        felan_protocol::wire::parse_ui_presentation(data).map_err(|e| e.to_string())?;
        let elem = serde_json::from_value(data.clone()).map_err(|e| e.to_string())?;
        if let Some(h) = &v.handles[idx] {
            h.update(elem).await
        } else {
            let weak = Arc::downgrade(self);
            let handler: OnAction = Arc::new(move |req, ctx| {
                let w = weak.clone();
                Box::pin(async move {
                    w.upgrade()
                        .ok_or("Process view is closed.")?
                        .dispatch(req, ctx)
                        .await
                })
            });
            v.handles[idx] = Some(
                self.ui
                    .present(
                        elem,
                        PresentOptions {
                            signal: Some(self.end.clone()),
                            on_action: Some(handler),
                        },
                    )
                    .await?,
            );
            Ok(())
        }
    }
    fn dispatch(
        self: &Arc<Self>,
        req: UiActionRequest,
        ctx: ActionContext,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            let s = &ctx.signal;
            let mut lock = self.active.lock().await;
            self.check(s)?;
            let v = lock
                .as_mut()
                .filter(|v| !v.closed)
                .ok_or("Process view is closed.")?;
            let src = if req.element_id == v.id {
                &v.view
            } else if req.element_id == format!("{}-log", v.id) && !v.doc.is_null() {
                &v.doc
            } else {
                return Err("Unknown process view element.".into());
            };
            let raw = serde_json::to_value(&req).map_err(|e| e.to_string())?;
            felan_protocol::validate_ui_action(src, &raw).map_err(|e| e.to_string())?;
            match req.action_id.as_str() {
                "close" => {
                    let mut v = lock.take().unwrap();
                    *self.cleanup.lock().await = Some(tokio::spawn(async move { v.close().await }));
                    Ok(())
                }
                "read" => {
                    let id = req.item_id.ok_or("No process is selected.")?;
                    let tail = self.m.tail(&id, 2000).await.map_err(|e| e.to_string())?;
                    self.check(s)?;
                    v.selected = Some(id);
                    v.chunks = split_process_log(&tail);
                    v.chunk = v.chunks.len() - 1;
                    self.publish(v, s).await
                }
                "previous-output" | "next-output" => {
                    if req.action_id == "previous-output" {
                        v.chunk -= 1
                    } else {
                        v.chunk += 1
                    }
                    self.publish(v, s).await
                }
                "list" => {
                    v.selected = None;
                    v.view = Value::Null;
                    self.publish(v, s).await?;
                    v.close_doc().await
                }
                "refresh" => {
                    v.view = Value::Null;
                    self.load(v, true, s).await
                }
                "next" | "previous" | "recent" | "history" | "search" => {
                    v.loading = true;
                    v.error = false;
                    self.publish(v, s).await?;
                    let (mut index, mut cursors, mut history, mut search) =
                        (v.index, v.cursors.clone(), v.history, v.search.clone());
                    match req.action_id.as_str() {
                        "next" => {
                            let before = cursors[index].1 + v.page.scanned;
                            index += 1;
                            cursors.truncate(index);
                            cursors.push((v.page.cursor.clone(), before))
                        }
                        "previous" => index -= 1,
                        _ => {
                            index = 0;
                            cursors = vec![(None, 0)];
                            history = req.action_id != "recent";
                            search = if req.action_id == "search" {
                                crate::output::js_trim(text(&raw["values"], "query")).into()
                            } else {
                                String::new()
                            }
                        }
                    }
                    let mut args = json!({"limit":10});
                    if !search.is_empty() {
                        args["search"] = json!(search)
                    }
                    if let Some(cursor) = &cursors[index].0 {
                        args["cursor"] = json!(cursor)
                    }
                    let page = self.m.query(&args).await;
                    v.loading = false;
                    if let Err(e) = self.check(s) {
                        if !self.end.is_cancelled() {
                            self.publish(v, &self.end).await?
                        }
                        return Err(e);
                    }
                    match page {
                        Ok(page) => {
                            v.page = page;
                            v.index = index;
                            v.cursors = cursors;
                            v.history = history;
                            v.search = search;
                            v.selected = None;
                            self.publish(v, s).await?;
                            v.close_doc().await
                        }
                        Err(err) => {
                            v.error = true;
                            self.publish(v, s).await?;
                            Err(err.to_string())
                        }
                    }
                }
                "stop" | "kill" | "write" => {
                    let id = v.selected.as_deref().ok_or("No process is selected.")?;
                    let mut a = json!({"limit":10,"search":id});
                    if let Some(c) = &v.cursors[v.index].0 {
                        a["cursor"] = json!(c)
                    }
                    let p = self.m.query(&a).await.map_err(|e| e.to_string())?;
                    self.check(s)?;
                    let j = p.jobs.iter().find(|j| j["id"] == id).ok_or(
                        "The process is no longer available in this view. Refresh and try again.",
                    )?;
                    if j["status"] != "running" {
                        return Err("The process is no longer running.".into());
                    }
                    if req.action_id == "write" {
                        if j["executionMode"] != "pty" {
                            return Err("Process stdin is unavailable.".into());
                        }
                        self.m
                            .interactive(id, 0, s, Some(text(&raw["values"], "chars")))
                            .await
                            .map_err(|e| e.to_string())?;
                    } else {
                        self.m
                            .stop(
                                id,
                                if req.action_id == "stop" {
                                    "SIGTERM"
                                } else {
                                    "SIGKILL"
                                },
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    self.check(s)?;
                    self.load(v, true, s).await
                }
                _ => Err("Unknown process control.".into()),
            }
        })
    }
}
