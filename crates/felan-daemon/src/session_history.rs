use crate::projection::timestamp;
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use felan_extension::services::{
    Checkpoint, HistoryDiagnostic, HistoryInfo, HistoryPage, HistoryScope, HistoryState, Page,
    PageOptions, Revision, SessionError, SessionErrorCode as Code, SessionRef,
    SessionResult as Result, SessionsHistory, history_limits as cap,
};
use felan_json::to_string;
use felan_models::CancellationToken;
use hmac::{Hmac, KeyInit, Mac};
use indexmap::IndexMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[async_trait]
pub trait HistoryReader: Send + Sync {
    fn list_scope(&self, scope: HistoryScope) -> HistoryScope {
        scope
    }
    fn generation(&self) -> String;
    async fn inventory(&self, signal: Option<&CancellationToken>) -> Result<Vec<Value>>;
    async fn refresh(
        &self,
        source: &Value,
        signal: Option<&CancellationToken>,
    ) -> Result<Option<Value>>;
    async fn read(
        &self,
        source: &Value,
        max_bytes: usize,
        signal: Option<&CancellationToken>,
    ) -> Result<Vec<u8>>;
}
fn err(code: Code) -> SessionError {
    SessionError::new(code, None)
}
fn abort(signal: Option<&CancellationToken>) -> Result<()> {
    if signal.is_some_and(CancellationToken::is_cancelled) {
        return Err(SessionError::new(
            Code::Unavailable,
            Some("Session history request aborted.".into()),
        ));
    }
    Ok(())
}
fn checked<T>(r: Result<T>, signal: Option<&CancellationToken>) -> Result<T> {
    abort(signal)?;
    r.map_err(|e| err(e.code))
}
fn hash(v: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(v))
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}
fn valid_hash(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn safe(v: &Value) -> Option<usize> {
    let n = v.as_f64()?;
    (n >= 0. && n.fract() == 0. && n <= 9007199254740991.).then_some(n as usize)
}
fn canonical(v: &Value, out: &mut String) {
    match v {
        Value::Array(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',')
                }
                canonical(v, out)
            }
            out.push(']')
        }
        Value::Object(o) => {
            out.push('{');
            let mut fields: Vec<_> = o.iter().collect();
            fields.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            for (i, (k, v)) in fields.into_iter().enumerate() {
                if i > 0 {
                    out.push(',')
                }
                felan_json::write_string(out, k);
                out.push(':');
                canonical(v, out)
            }
            out.push('}')
        }
        _ => out.push_str(&to_string(v)),
    }
}
fn identity(v: &Value) -> String {
    let mut buf = String::new();
    canonical(v, &mut buf);
    hash(buf)
}
#[derive(Clone)]
struct Row {
    source: Value,
    info: Value,
    key: String,
}
impl Row {
    fn parse(source: Value) -> Result<Self> {
        let id = |k: &str| valid_id(s(&source[k]));
        let bounded = |k: &str, n: usize| {
            source[k]
                .as_str()
                .is_some_and(|s| s.encode_utf16().count() <= n)
        };
        if !id("sessionId")
            || s(&source["key"]).is_empty()
            || !bounded("key", 8192)
            || ["id", "root", "parent"]
                .iter()
                .any(|k| source.get(k).is_some() && !id(k))
            || !bounded("title", 4096)
            || !bounded("cwd", 4096)
            || safe(&source["updatedAt"]).is_none()
            || !matches!(s(&source["state"]), "open" | "closed")
            || source.get("growing").is_some_and(|g| !g.is_boolean())
            || source.get("bytes").is_some_and(|b| safe(b).is_none())
            || source.get("fingerprint").is_some_and(|v| !valid_hash(s(v)))
            || source
                .get("diagnostic")
                .is_some_and(|v| !matches!(s(v), "inaccessible" | "oversize" | "unsupported"))
        {
            return Err(err(Code::Inaccessible));
        }
        let mut copied = json!({});
        for k in [
            "key",
            "sessionId",
            "cwd",
            "title",
            "updatedAt",
            "state",
            "id",
            "root",
            "parent",
            "growing",
            "bytes",
            "fingerprint",
            "diagnostic",
        ] {
            if let Some(v) = source.get(k) {
                copied[k] = v.clone()
            }
        }
        let id = source["id"].as_str().map(str::to_owned).unwrap_or_else(|| {
            format!(
                "history-{}",
                hash(to_string(&json!([source["key"], source["sessionId"]])))
            )
        });
        let mut info = json!({"id":id,"root":source["root"].as_str().unwrap_or(&id)});
        for k in ["parent", "cwd", "title", "updatedAt", "state", "diagnostic"] {
            if let Some(v) = source.get(k) {
                info[k] = v.clone()
            }
        }
        Ok(Self {
            key: identity(&copied),
            info,
            source: copied,
        })
    }
}
#[derive(Clone)]
struct Snapshot {
    revision: String,
    rows: Vec<Row>,
}
impl Snapshot {
    fn build(mut rows: Vec<Row>) -> Result<Self> {
        let mut keys = HashSet::new();
        let mut ids = HashSet::new();
        for row in &rows {
            if !keys.insert(s(&row.source["key"])) || !ids.insert(s(&row.info["id"])) {
                return Err(err(Code::Inaccessible));
            }
        }
        rows.sort_by(|a, b| {
            safe(&b.info["updatedAt"])
                .cmp(&safe(&a.info["updatedAt"]))
                .then_with(|| s(&a.info["id"]).cmp(s(&b.info["id"])))
        });
        Ok(Self {
            revision: hash(to_string(&json!(
                rows.iter().map(|r| &r.key).collect::<Vec<_>>()
            ))),
            rows,
        })
    }
}
struct Loaded {
    revision: String,
    entries: Vec<Value>,
    branch: Option<String>,
    started: Option<String>,
    bytes: usize,
    key: String,
}
#[derive(Default)]
struct Cache {
    inventory: Option<(String, Arc<Snapshot>)>,
    loaded: IndexMap<String, (Instant, Arc<Loaded>)>,
    bytes: usize,
    timer: bool,
}
impl Cache {
    fn drop_one(&mut self, key: &str) {
        if let Some((_, l)) = self.loaded.shift_remove(key) {
            self.bytes -= l.bytes
        }
    }
}
pub struct SessionHistoryBackend {
    current: SessionRef,
    project: String,
    reader: Arc<dyn HistoryReader>,
    secret: [u8; 32],
    cache: Arc<Mutex<Cache>>,
}
impl SessionHistoryBackend {
    pub fn new(
        current: SessionRef,
        project: String,
        reader: Arc<dyn HistoryReader>,
    ) -> Result<Self> {
        if !valid_id(&current.id)
            || !valid_id(&current.root)
            || current.parent.as_ref().is_some_and(|p| !valid_id(p))
        {
            return Err(err(Code::Invalid));
        }
        Ok(Self {
            current,
            project,
            reader,
            secret: rand::random(),
            cache: Default::default(),
        })
    }
    fn sign(&self, body: &str) -> Hmac<Sha256> {
        let mut h = Hmac::new_from_slice(&self.secret).expect("HMAC accepts a 32-byte key");
        h.update(body.as_bytes());
        h
    }
    fn cursor(&self, base: &Value, offset: usize) -> String {
        let mut v = base.clone();
        v["offset"] = json!(offset);
        let body = B64.encode(to_string(&v));
        format!(
            "{body}.{}",
            B64.encode(self.sign(&body).finalize().into_bytes())
        )
    }
    fn decode(&self, t: &str) -> Result<Value> {
        let invalid = || err(Code::Invalid);
        let (body, sig) = t.split_once('.').ok_or_else(invalid)?;
        self.sign(body)
            .verify_slice(&B64.decode(sig).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
        let bytes = B64.decode(body).map_err(|_| invalid())?;
        let v = felan_json::parse(std::str::from_utf8(&bytes).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
        if !matches!(s(&v["kind"]), "list" | "history")
            || !v["target"].is_string()
            || !valid_hash(s(&v["revision"]))
            || v.get("branch")
                .is_none_or(|b| !b.is_null() && !valid_id(s(b)))
            || safe(&v["offset"]).is_none_or(|n| n == 0)
        {
            return Err(invalid());
        }
        Ok(v)
    }
    async fn refreshed(&self, src: &Value, sig: Option<&CancellationToken>) -> Result<Option<Row>> {
        abort(sig)?;
        checked(self.reader.refresh(src, sig).await, sig)?
            .map(Row::parse)
            .transpose()
    }
    async fn snapshot(
        &self,
        sig: Option<&CancellationToken>,
        rev: Option<&str>,
    ) -> Result<Arc<Snapshot>> {
        abort(sig)?;
        let token = self.reader.generation();
        let old = self.cache.lock().unwrap().inventory.clone();
        let rows = if let Some((_, state)) = old.filter(|(t, _)| *t == token) {
            if Some(state.revision.as_str()) == rev {
                return Ok(state);
            }
            let mut changed = false;
            let mut rows = vec![];
            for row in &state.rows {
                let next = if row.source["growing"] == true {
                    self.refreshed(&row.source, sig).await?
                } else {
                    Some(row.clone())
                };
                if next.as_ref().is_none_or(|r| r.key != row.key) {
                    changed = true
                }
                rows.extend(next);
            }
            if !changed {
                return Ok(state);
            }
            rows
        } else {
            let raw = checked(self.reader.inventory(sig).await, sig)?;
            if raw.len() > 65536 {
                return Err(err(Code::Oversize));
            }
            let mut rows = vec![];
            for (i, v) in raw.into_iter().enumerate() {
                rows.push(Row::parse(v)?);
                if i % 128 == 127 {
                    tokio::task::yield_now().await;
                    abort(sig)?
                }
            }
            rows
        };
        let snap = Arc::new(Snapshot::build(rows)?);
        self.cache.lock().unwrap().inventory = Some((token, snap.clone()));
        Ok(snap)
    }
    fn stale_source(&self, row: &Row, listed: &Row) -> SessionError {
        let mut c = self.cache.lock().unwrap();
        c.drop_one(&row.key);
        if listed.source["growing"] != true {
            c.inventory = None
        }
        err(Code::Stale)
    }
    fn cache_loaded(&self, l: Arc<Loaded>) {
        const IDLE: Duration = Duration::from_secs(30);
        let mut c = self.cache.lock().unwrap();
        c.drop_one(&l.key);
        c.bytes += l.bytes;
        c.loaded.insert(l.key.clone(), (Instant::now(), l));
        while c.loaded.len() > 32 || c.bytes > 64 * 1024 * 1024 {
            if let Some((_, (_, l))) = c.loaded.shift_remove_index(0) {
                c.bytes -= l.bytes
            }
        }
        if c.timer {
            return;
        }
        c.timer = true;
        let weak = Arc::downgrade(&self.cache);
        tokio::spawn(async move {
            loop {
                let wait = {
                    let Some(cache) = weak.upgrade() else { return };
                    let mut c = cache.lock().unwrap();
                    while c
                        .loaded
                        .first()
                        .is_some_and(|(_, (t, _))| t.elapsed() >= IDLE)
                    {
                        if let Some((_, (_, l))) = c.loaded.shift_remove_index(0) {
                            c.bytes -= l.bytes
                        }
                    }
                    let Some((_, (t, _))) = c.loaded.first() else {
                        c.timer = false;
                        return;
                    };
                    IDLE.saturating_sub(t.elapsed())
                };
                tokio::time::sleep(wait).await;
            }
        });
    }
    async fn load(&self, id: &str, sig: Option<&CancellationToken>) -> Result<Arc<Loaded>> {
        if !valid_id(id) {
            return Err(err(Code::Invalid));
        }
        abort(sig)?;
        let find = |s: &Snapshot| s.rows.iter().find(|r| r.info["id"] == id).cloned();
        let cached = self
            .cache
            .lock()
            .unwrap()
            .inventory
            .as_ref()
            .and_then(|(_, s)| find(s));
        let listed = match cached {
            Some(r) => r,
            None => find(self.snapshot(sig, None).await?.as_ref())
                .ok_or_else(|| err(Code::Inaccessible))?,
        };
        let row = self.refreshed(&listed.source, sig).await?;
        if row.as_ref().is_none_or(|r| r.key != listed.key) && listed.source["growing"] != true {
            self.cache.lock().unwrap().inventory = None
        }
        let row = row.ok_or_else(|| err(Code::Inaccessible))?;
        if row.info["id"] != id {
            let mut cache = self.cache.lock().unwrap();
            cache.inventory = None;
            cache.loaded.clear();
            cache.bytes = 0;
            return Err(err(Code::Stale));
        }
        if let Some(d) = row.source["diagnostic"].as_str() {
            return Err(err(match d {
                "oversize" => Code::Oversize,
                "unsupported" => Code::Unsupported,
                _ => Code::Inaccessible,
            }));
        }
        let bytes = safe(&row.source["bytes"]);
        if bytes.is_some_and(|n| n > cap::FILE_BYTES) {
            return Err(err(Code::Oversize));
        }
        if bytes.is_some() {
            let mut c = self.cache.lock().unwrap();
            if let Some((t, l)) = c.loaded.shift_remove(&row.key) {
                if t.elapsed() < Duration::from_secs(30) {
                    c.loaded
                        .insert(row.key.clone(), (Instant::now(), l.clone()));
                    return Ok(l);
                }
                c.bytes -= l.bytes;
            }
        }
        let data = checked(
            self.reader.read(&row.source, cap::FILE_BYTES, sig).await,
            sig,
        )?;
        if data.len() > cap::FILE_BYTES {
            return Err(err(Code::Oversize));
        }
        let revision = hash(&data);
        if bytes.is_some_and(|n| n != data.len())
            || row
                .source
                .get("fingerprint")
                .is_some_and(|f| *f != revision)
        {
            return Err(self.stale_source(&row, &listed));
        }
        let (entries, started) = parse_transcript(&data, s(&row.source["sessionId"]), sig).await?;
        if self
            .refreshed(&row.source, sig)
            .await?
            .is_none_or(|r| r.key != row.key)
        {
            return Err(self.stale_source(&row, &listed));
        }
        let l = Arc::new(Loaded {
            branch: entries.last().map(|e| s(&e["id"]).into()),
            entries,
            started,
            revision,
            bytes: data.len(),
            key: row.key,
        });
        if bytes.is_some() {
            self.cache_loaded(l.clone())
        }
        Ok(l)
    }
    fn pack(
        &self,
        values: &[Value],
        field: &str,
        mut meta: Value,
        base: Value,
        options: &PageOptions,
    ) -> Result<(Vec<Value>, Option<String>)> {
        let offset = if let Some(t) = options.cursor.as_deref() {
            let c = self.decode(t)?;
            if ["kind", "target", "revision", "branch"]
                .iter()
                .any(|&k| c[k] != base[k])
            {
                return Err(err(Code::Stale));
            }
            safe(&c["offset"]).ok_or_else(|| err(Code::Invalid))?
        } else {
            0
        };
        if offset > values.len() {
            return Err(err(Code::Stale));
        }
        meta[field] = json!([]);
        if offset + 1 < values.len() {
            meta["nextCursor"] = json!(self.cursor(&base, values.len()))
        }
        let mut size = to_string(&meta).len();
        let mut len = 0;
        for v in values
            .iter()
            .skip(offset)
            .take(options.limit.unwrap_or(cap::PAGE_ENTRIES as u32) as usize)
        {
            abort(options.signal.as_ref())?;
            size += to_string(v).len() + usize::from(len > 0);
            if size > cap::PAGE_BYTES {
                if len == 0 {
                    return Err(err(Code::Oversize));
                }
                break;
            }
            len += 1;
        }
        let n = offset + len;
        Ok((
            values[offset..n].to_vec(),
            (n < values.len()).then(|| self.cursor(&base, n)),
        ))
    }
}
fn opts(o: &PageOptions) -> Result<()> {
    abort(o.signal.as_ref())?;
    if o.limit
        .is_some_and(|n| n == 0 || n as usize > cap::PAGE_ENTRIES)
        || o.cursor
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.encode_utf16().count() > 4096)
    {
        return Err(err(Code::Invalid));
    }
    Ok(())
}
#[async_trait]
impl SessionsHistory for SessionHistoryBackend {
    fn current(&self) -> SessionRef {
        self.current.clone()
    }
    async fn list(&self, scope: HistoryScope, o: PageOptions) -> Result<Page<HistoryInfo>> {
        opts(&o)?;
        let scope = self.reader.list_scope(scope);
        let name = match scope {
            HistoryScope::Root => "root",
            HistoryScope::Visible => "visible",
            HistoryScope::Project => "project",
        };
        let cursor = o.cursor.as_deref().map(|t| self.decode(t)).transpose()?;
        let snap = self
            .snapshot(
                o.signal.as_ref(),
                cursor.as_ref().and_then(|c| c["revision"].as_str()),
            )
            .await?;
        let rows = snap
            .rows
            .iter()
            .filter(|r| match scope {
                HistoryScope::Visible => true,
                HistoryScope::Root => r.info["root"] == self.current.root,
                HistoryScope::Project => r.info["cwd"] == self.project,
            })
            .map(|r| r.info.clone())
            .collect::<Vec<_>>();
        let (items, next_cursor) = self.pack(
            &rows,
            "items",
            json!({}),
            json!({"kind":"list","target":name,"revision":snap.revision,"branch":null}),
            &o,
        )?;
        let items = items
            .iter()
            .map(|v| HistoryInfo {
                session: SessionRef {
                    id: s(&v["id"]).into(),
                    root: s(&v["root"]).into(),
                    parent: v["parent"].as_str().map(str::to_owned),
                },
                cwd: s(&v["cwd"]).into(),
                title: s(&v["title"]).into(),
                updated_at: safe(&v["updatedAt"]).unwrap_or_default() as i64,
                state: if v["state"] == "open" {
                    HistoryState::Open
                } else {
                    HistoryState::Closed
                },
                diagnostic: v["diagnostic"].as_str().map(|d| match d {
                    "oversize" => HistoryDiagnostic::Oversize,
                    "unsupported" => HistoryDiagnostic::Unsupported,
                    _ => HistoryDiagnostic::Inaccessible,
                }),
            })
            .collect();
        Ok(Page { items, next_cursor })
    }
    async fn history(
        &self,
        id: &str,
        at: Option<&Revision>,
        o: PageOptions,
    ) -> Result<HistoryPage> {
        opts(&o)?;
        if at.is_some_and(|r| {
            !valid_id(&r.session_id)
                || !valid_hash(&r.revision)
                || r.branch.as_ref().is_some_and(|b| !valid_id(b))
        }) {
            return Err(err(Code::Invalid));
        }
        let l = self.load(id, o.signal.as_ref()).await?;
        if at
            .is_some_and(|r| r.session_id != id || r.revision != l.revision || r.branch != l.branch)
        {
            return Err(err(Code::Stale));
        }
        let mut meta = json!({"sessionId":id,"revision":l.revision,"branch":l.branch});
        if let Some(t) = &l.started {
            meta["startedAt"] = json!(t)
        }
        let (entries, next_cursor) = self.pack(
            &l.entries,
            "entries",
            meta,
            json!({"kind":"history","target":id,"revision":l.revision,"branch":l.branch}),
            &o,
        )?;
        if next_cursor.is_none() {
            self.cache.lock().unwrap().drop_one(&l.key)
        }
        Ok(HistoryPage {
            at: Revision {
                session_id: id.into(),
                revision: l.revision.clone(),
                branch: l.branch.clone(),
            },
            entries,
            started_at: l.started.clone(),
            next_cursor,
        })
    }
    async fn checkpoint(&self, id: &str, signal: Option<&CancellationToken>) -> Result<Checkpoint> {
        abort(signal)?;
        let l = self.load(id, signal).await?;
        let by_id: HashMap<_, _> = l.entries.iter().map(|e| (s(&e["id"]), e)).collect();
        let mut branch = vec![];
        let mut leaf = l.branch.as_deref();
        while let Some(id) = leaf {
            let e = by_id.get(id).ok_or_else(|| err(Code::Invalid))?;
            branch.push(*e);
            leaf = e["parentId"].as_str()
        }
        branch.reverse();
        abort(signal)?;
        Ok(Checkpoint {
            at: Revision {
                session_id: id.into(),
                revision: l.revision.clone(),
                branch: l.branch.clone(),
            },
            byte_length: l.bytes as u64,
            transcript_digest: identity(&json!(branch)),
        })
    }
}
pub async fn parse_transcript(
    bytes: &[u8],
    id: &str,
    signal: Option<&CancellationToken>,
) -> Result<(Vec<Value>, Option<String>)> {
    if bytes.len() > cap::FILE_BYTES {
        return Err(err(Code::Oversize));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| err(Code::Invalid))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut header = None;
    let mut entries = vec![];
    let mut seen = HashSet::new();
    for (i, line) in text
        .split('\n')
        .filter(|l| !l.trim().is_empty())
        .enumerate()
    {
        abort(signal)?;
        let mut v = felan_json::parse(line).map_err(|_| err(Code::Invalid))?;
        if !v.is_object() {
            return Err(err(Code::Invalid));
        }
        if let Some(h) = &header {
            let h: &Value = h;
            validate_entry(&v)?;
            if v["id"] == id
                || !v["parentId"].is_null() && !seen.contains(s(&v["parentId"]))
                || !seen.insert(s(&v["id"]).to_owned())
            {
                return Err(err(Code::Invalid));
            }
            if h["version"] == 2 && v["type"] == "message" && v["message"]["role"] == "hookMessage"
            {
                v["message"]["role"] = json!("custom")
            }
            entries.push(v);
        } else {
            if line.len() > 65536 {
                return Err(err(Code::Oversize));
            }
            if v["type"] != "session" || v["id"] != id || !v["cwd"].is_string() {
                return Err(err(Code::Invalid));
            }
            if !matches!(v["version"].as_f64(), Some(2.0 | 3.0)) {
                return Err(err(Code::Unsupported));
            }
            header = Some(v)
        }
        if i % 64 == 63 {
            tokio::task::yield_now().await;
        }
    }
    abort(signal)?;
    let h = header.ok_or_else(|| err(Code::Invalid))?;
    let started = h["timestamp"]
        .as_str()
        .filter(|t| t.len() <= 128 && t.as_bytes().get(10) == Some(&b'T') && timestamp(t).is_some())
        .map(str::to_owned);
    Ok((entries, started))
}
fn validate_entry(v: &Value) -> Result<()> {
    let id = |k: &str| valid_id(s(&v[k]));
    let string = |k: &str| v[k].is_string();
    let optional = |k: &str| v.get(k).is_none_or(Value::is_string);
    let content = |v: &Value| v.is_string() || v.is_array();
    if !id("id")
        || v.get("parentId")
            .is_none_or(|p| !p.is_null() && !valid_id(s(p)))
        || s(&v["timestamp"]).len() > 128
        || timestamp(s(&v["timestamp"])).is_none()
    {
        return Err(err(Code::Invalid));
    }
    let valid = match s(&v["type"]) {
        "message" => v["message"]["role"].is_string(),
        "thinking_level_change" => string("thinkingLevel"),
        "model_change" => string("provider") && string("modelId"),
        "usage" => {
            string("kind") && string("provider") && string("model") && v["usage"].is_object()
        }
        "compaction" => {
            string("summary")
                && id("firstKeptEntryId")
                && v["tokensBefore"].as_f64().is_some_and(|n| n >= 0.)
        }
        "branch_summary" => string("summary") && id("fromId"),
        "custom" => string("customType"),
        "custom_message" => {
            string("customType") && content(&v["content"]) && v["display"].is_boolean()
        }
        "context_edit" => {
            id("targetId")
                && v.get("replacement")
                    .is_some_and(|r| r.is_null() || content(&r["content"]))
        }
        "label" => id("targetId") && optional("label"),
        "session_info" => optional("name"),
        _ => return Err(err(Code::Unsupported)),
    };
    if valid {
        Ok(())
    } else {
        Err(err(Code::Invalid))
    }
}
