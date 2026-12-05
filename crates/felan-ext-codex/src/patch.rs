use async_trait::async_trait;
use felan_agent::{AgentTool, AgentToolResult, CancellationToken, ToolExecutionMode, ToolUpdate};
use felan_extension::{
    Init, Result, ToolMetadata,
    hooks::{ToolResult, ToolResultReply},
};
use felan_models::Tool;
use felan_runtime::{AgentRuntime, FileWriteOptions};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
};
use tokio::sync::Mutex as AsyncMutex;

fn space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}
fn normalized_path(s: &str) -> String {
    let s = s.trim_matches(space);
    let s = s.strip_prefix('@').unwrap_or(s);
    let s = s.strip_prefix(['\'', '"']).unwrap_or(s);
    s.strip_suffix(['\'', '"']).unwrap_or(s).into()
}
struct Action<'a> {
    path: String,
    kind: Kind<'a>,
}
enum Kind<'a> {
    Add(String),
    Replace(String),
    Delete,
    Update(Vec<&'a str>, Option<String>),
}
fn header(s: &str) -> Option<(&str, &str)> {
    ["Add", "Delete", "Update"].into_iter().find_map(|k| {
        s.strip_prefix("*** ")?
            .strip_prefix(k)?
            .strip_prefix(" File: ")
            .map(|p| (k, p))
    })
}
fn parse(text: &str) -> Result<Vec<Action<'_>>> {
    let lines: Vec<_> = text.trim_matches(space).split('\n').collect();
    if lines.first() != Some(&"*** Begin Patch") || lines.last() != Some(&"*** End Patch") {
        return Err("Invalid patch text".into());
    }
    let mut actions: Vec<Action> = vec![];
    let mut seen = HashSet::new();
    let mut i = 1;
    while i < lines.len() - 1 {
        let (k, p) = header(lines[i])
            .filter(|(_, path)| !path.is_empty() && !path.contains(['\r', '\u{2028}', '\u{2029}']))
            .ok_or_else(|| format!("Invalid patch hunk on line {}: {}", i + 1, lines[i]))?;
        i += 1;
        let path = normalized_path(p);
        if path.is_empty() {
            return Err("Patch path cannot be empty".into());
        }
        let replace = k == "Add"
            && actions
                .last()
                .is_some_and(|a| matches!(a.kind, Kind::Delete) && a.path == path);
        if !seen.insert(path.clone()) && !replace {
            return Err(format!("Duplicate patch path: {path}"));
        }
        if k == "Delete" {
            actions.push(Action {
                path,
                kind: Kind::Delete,
            });
            continue;
        }
        let mut dest = None;
        if k == "Update"
            && let Some(s) = lines[i].strip_prefix("*** Move to: ")
        {
            let p = normalized_path(s);
            if p.is_empty() {
                return Err("Move destination cannot be empty".into());
            }
            if !seen.insert(p.clone()) {
                return Err(format!("Duplicate patch path: {p}"));
            }
            dest = Some(p);
            i += 1;
        }
        let start = i;
        while i < lines.len() - 1 && header(lines[i]).is_none() {
            i += 1;
        }
        if start == i {
            return Err(format!("Patch body for {path} is empty"));
        }
        let body = &lines[start..i];
        let kind = if k == "Add" {
            let mut s = String::new();
            for line in body {
                s.push_str(
                    line.strip_prefix('+')
                        .ok_or_else(|| format!("Invalid Add File line: {line}"))?,
                );
                s.push('\n');
            }
            if replace {
                actions.pop();
                Kind::Replace(s)
            } else {
                Kind::Add(s)
            }
        } else {
            Kind::Update(body.to_vec(), dest)
        };
        actions.push(Action { path, kind });
    }
    if actions.is_empty() {
        return Err("No files were modified".into());
    }
    Ok(actions)
}
fn quality(l: &str, r: &str) -> Option<usize> {
    if l == r {
        Some(0)
    } else if l.trim_end_matches(space) == r.trim_end_matches(space) {
        Some(1)
    } else if l.trim_matches(space) == r.trim_matches(space) {
        Some(100)
    } else {
        None
    }
}
fn find_lines(lines: &[&str], ctx: &[&str], start: usize) -> Option<(usize, usize)> {
    let last = lines.len().checked_sub(ctx.len())?;
    for tier in [0, 1, 100] {
        for i in start..=last {
            if let Some((sum, worst)) = lines[i..]
                .iter()
                .zip(ctx)
                .try_fold((0, 0), |(sum, worst), (l, r)| {
                    quality(l, r).map(|n| (sum + n, worst.max(n)))
                })
                && worst == tier
            {
                return Some((i, sum));
            }
        }
    }
    None
}
fn update(original: &str, body: &[&str], path: &str) -> Result<(String, usize)> {
    let original = original.strip_prefix('\u{feff}').unwrap_or(original);
    let lines: Vec<_> = original.split_terminator('\n').collect();
    let (mut i, mut cursor, mut fuzz) = (0, 0, 0);
    let mut chunks = vec![];
    while i < body.len() {
        let header = body[i];
        if header == "@@" {
            i += 1;
        } else if let Some(anchor) = header.strip_prefix("@@ ") {
            i += 1;
            if !anchor.is_empty() {
                for tier in [0, 1, 100] {
                    if lines[..cursor]
                        .iter()
                        .any(|s| quality(s, anchor) == Some(tier))
                    {
                        continue;
                    }
                    if let Some(n) = lines[cursor..]
                        .iter()
                        .position(|s| quality(s, anchor) == Some(tier))
                    {
                        cursor += n + 1;
                        fuzz += tier;
                        break;
                    }
                }
            }
        } else if cursor != 0 {
            return Err(format!("Invalid patch line: {header}"));
        }
        let start = i;
        let mut ctx = vec![];
        let mut changes = vec![];
        let mut deletes = 0;
        let mut inserts = vec![];
        while i < body.len() && !body[i].starts_with("@@") && body[i] != "*** End of File" {
            let l = body[i];
            i += 1;
            match l.as_bytes().first() {
                Some(b' ') => {
                    if deletes > 0 || !inserts.is_empty() {
                        changes.push((ctx.len() - deletes, deletes, std::mem::take(&mut inserts)));
                        deletes = 0;
                    }
                    ctx.push(&l[1..]);
                }
                Some(b'-') => {
                    deletes += 1;
                    ctx.push(&l[1..]);
                }
                Some(b'+') => inserts.push(&l[1..]),
                _ => return Err(format!("Invalid patch line: {l}")),
            }
        }
        if deletes > 0 || !inserts.is_empty() {
            changes.push((ctx.len() - deletes, deletes, inserts));
        }
        let eof = body.get(i) == Some(&"*** End of File");
        if eof {
            i += 1;
        }
        if start == i {
            return Err("Patch section is empty".into());
        }
        let (at, score) = find_lines(
            &lines,
            &ctx,
            if eof {
                lines.len().saturating_sub(ctx.len())
            } else {
                cursor
            },
        )
        .or_else(|| {
            eof.then(|| find_lines(&lines, &ctx, cursor))
                .flatten()
                .map(|(i, f)| (i, f + 10000))
        })
        .ok_or_else(|| {
            format!(
                "Failed to find expected lines in {path}:\n{}",
                ctx.join("\n")
            )
        })?;
        fuzz += score;
        cursor = at + ctx.len();
        chunks.extend(changes.into_iter().map(|(i, d, a)| (at + i, d, a)));
    }
    let mut out = lines;
    let mut delta = 0isize;
    for (i, d, a) in chunks {
        let raw = i as isize + delta;
        let len = out.len() as isize;
        let pos = if raw < 0 {
            (len + raw).max(0)
        } else {
            raw.min(len)
        } as usize;
        delta += a.len() as isize - d as isize;
        out.splice(pos..(pos + d).min(out.len()), a);
    }
    Ok((
        if out.is_empty() {
            String::new()
        } else {
            format!("{}\n", out.join("\n"))
        },
        fuzz,
    ))
}

static QUEUES: LazyLock<Mutex<HashMap<PathBuf, Weak<AsyncMutex<()>>>>> =
    LazyLock::new(Default::default);
fn queues(cwd: &Path, actions: &[Action]) -> Vec<Arc<AsyncMutex<()>>> {
    let mut paths = BTreeSet::new();
    for a in actions {
        for p in std::iter::once(&a.path).chain(match &a.kind {
            Kind::Update(_, dest) => dest.as_ref(),
            _ => None,
        }) {
            let mut out = PathBuf::new();
            for c in cwd.join(p).components() {
                if c == Component::ParentDir {
                    out.pop();
                } else {
                    out.push(c);
                }
            }
            paths.insert(out);
        }
    }
    let mut map = QUEUES.lock().unwrap();
    map.retain(|_, w| w.strong_count() > 0);
    paths
        .into_iter()
        .map(|p| {
            let weak = map.entry(p).or_default();
            weak.upgrade().unwrap_or_else(|| {
                let lock = Arc::new(AsyncMutex::new(()));
                *weak = Arc::downgrade(&lock);
                lock
            })
        })
        .collect()
}
#[derive(Default)]
struct Changes {
    changed: Vec<String>,
    created: Vec<String>,
    deleted: Vec<String>,
    moved: Vec<String>,
    fuzz: usize,
}
impl Changes {
    fn value(&self) -> Value {
        json!({"changedFiles":self.changed,"createdFiles":self.created,"deletedFiles":self.deleted,"movedFiles":self.moved,"fuzz":self.fuzz})
    }
}
async fn exists(r: &dyn AgentRuntime, p: &Path) -> Result<bool> {
    match r.read_file(p, &Default::default()).await {
        Ok(_) => Ok(true),
        Err(e) if e.code().as_deref() == Some("ENOENT") => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}
async fn apply(r: &dyn AgentRuntime, action: Action<'_>, c: &mut Changes) -> Result<()> {
    let p = Path::new(&action.path);
    let exclusive = FileWriteOptions {
        exclusive: true,
        ..Default::default()
    };
    let parent = |p: &str| {
        Path::new(p)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_owned()
    };
    if let Kind::Add(s) = action.kind {
        r.mkdir(&parent(&action.path), true)
            .await
            .map_err(|e| e.to_string())?;
        r.write_file(p, s.as_bytes(), &exclusive)
            .await
            .map_err(|e| e.to_string())?;
        c.created.push(action.path.clone());
        c.changed.push(action.path);
        return Ok(());
    }
    let bytes = r
        .read_file(p, &Default::default())
        .await
        .map_err(|_| format!("File not found: {}", action.path))?;
    match action.kind {
        Kind::Add(_) => unreachable!(),
        Kind::Delete => {
            r.remove(p, false).await.map_err(|e| e.to_string())?;
            c.deleted.push(action.path.clone());
        }
        Kind::Replace(s) => {
            r.write_file(p, s.as_bytes(), &Default::default())
                .await
                .map_err(|e| e.to_string())?;
        }
        Kind::Update(body, dest) => {
            let (updated, fuzz) = update(&String::from_utf8_lossy(&bytes), &body, &action.path)?;
            let dst = dest.as_deref().unwrap_or(&action.path);
            r.mkdir(&parent(dst), true)
                .await
                .map_err(|e| e.to_string())?;
            let dstp = Path::new(dst);
            let options = FileWriteOptions {
                exclusive: dest.is_some(),
                ..Default::default()
            };
            r.write_file(dstp, updated.as_bytes(), &options)
                .await
                .map_err(|e| e.to_string())?;
            if dest.is_some() {
                if let Err(err) = r.remove(p, false).await {
                    let removed = r.remove(dstp, false).await.is_ok();
                    let restored = match exists(r, p).await {
                        Ok(true) => true,
                        Ok(false) => r.write_file(p, &bytes, &exclusive).await.is_ok(),
                        Err(_) => false,
                    };
                    if !removed || !restored {
                        if exists(r, dstp).await? {
                            c.created.push(dst.into());
                            c.changed.push(dst.into());
                        }
                        if !exists(r, p).await? {
                            c.deleted.push(action.path.clone());
                            c.changed.push(action.path.clone());
                        }
                        return Err(format!(
                            "Failed to remove {} and rollback {dst}",
                            action.path
                        ));
                    }
                    return Err(format!(
                        "Failed to remove move source {}: {err}",
                        action.path
                    ));
                }
                c.moved.push(format!("{} -> {dst}", action.path));
            }
            c.changed.push(dst.into());
            c.fuzz += fuzz;
            return Ok(());
        }
    }
    c.changed.push(action.path);
    Ok(())
}
struct Patch {
    declaration: Tool,
    runtime: Arc<dyn AgentRuntime>,
}
fn result(text: String, details: Value) -> AgentToolResult {
    let mut map = AgentToolResult::new();
    map.insert("content".into(), json!([{"type":"text","text":text}]));
    map.insert("details".into(), details);
    map
}
#[async_trait]
impl AgentTool for Patch {
    fn declaration(&self) -> &Tool {
        &self.declaration
    }
    fn execution_mode(&self) -> Option<ToolExecutionMode> {
        Some(ToolExecutionMode::Sequential)
    }
    fn prepare_arguments(&self, v: Value) -> Result<Value> {
        if !v["input"].is_string()
            && let Some(s) = v["patchText"].as_str().or_else(|| v["patch"].as_str())
        {
            Ok(json!({"input":s}))
        } else {
            Ok(v)
        }
    }
    async fn execute(
        &self,
        _: &str,
        args: Value,
        signal: &CancellationToken,
        _: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult> {
        let actions = parse(args["input"].as_str().ok_or("Invalid patch text")?)?;
        let mut guards = vec![];
        for lock in queues(self.runtime.cwd(), &actions) {
            guards.push(lock.lock_owned().await);
        }
        let mut c = Changes::default();
        for a in actions {
            if signal.is_cancelled() {
                return Err("apply_patch aborted".into());
            }
            let path = a.path.clone();
            if let Err(err) = apply(self.runtime.as_ref(), a, &mut c).await {
                if c.changed.is_empty() {
                    return Err(format!("apply_patch failed while patching {path}: {err}"));
                }
                return Ok(result(
                    format!(
                        "apply_patch partially failed while patching {path}: {err}\nFailed file: {path}\nEarlier file actions in this patch were already applied"
                    ),
                    json!({"status":"partial_failure","result":c.value(),"failedPath":path}),
                ));
            }
        }
        Ok(result(
            format!(
                "Applied patch successfully\nChanged files: {}\nCreated files: {}\nDeleted files: {}\nMoved files: {}\nFuzz: {}",
                c.changed.len(),
                c.created.len(),
                c.deleted.len(),
                c.moved.len(),
                c.fuzz
            ),
            json!({"status":"success","result":c.value()}),
        ))
    }
}
pub(super) fn register(init: &Init<'_>) -> Result<()> {
    let d = felan_json::parse(include_str!("patch-definition.json"))
        .expect("recorded apply_patch definition");
    let declaration = serde_json::from_value(d.clone()).map_err(|e| e.to_string())?;
    init.api.registration.register_tool(
        Arc::new(Patch {
            declaration,
            runtime: init.api.runtime.clone(),
        }),
        ToolMetadata {
            prompt_snippet: d["promptSnippet"].as_str().map(String::from),
            prompt_guidelines: serde_json::from_value(d["promptGuidelines"].clone()).unwrap(),
            ..Default::default()
        },
    )?;
    init.api.registration.on::<ToolResult>(|e, _| {
        let partial = e.tool.tool_name == "apply_patch"
            && e.details
                .as_ref()
                .is_some_and(|v| v["status"] == "partial_failure");
        Box::pin(async move {
            Ok(partial.then(|| ToolResultReply {
                is_error: Some(true),
                ..Default::default()
            }))
        })
    })?;
    Ok(())
}
