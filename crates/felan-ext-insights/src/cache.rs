use crate::{
    dashboard::LoadedSession,
    history::{self, ReadError},
    parser::parse_events,
};
use felan_extension::services::{HistoryInfo, SessionErrorCode, SessionsHistory, history_limits};
use felan_runtime::{AgentRuntimeStorage, FileReadOptions};
use futures::{StreamExt, stream::FuturesUnordered};
use indexmap::IndexMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path, thread::available_parallelism};
use tokio_util::sync::CancellationToken;

const CACHE_DIRECTORY: &str = "insights/session-meta";
pub(crate) const PARSER_VERSION: &str = "3";

pub(crate) struct Scan {
    pub loaded: Vec<LoadedSession>,
    pub skipped: IndexMap<&'static str, usize>,
    pub hits: usize,
    pub misses: usize,
    pub writes: usize,
    pub errors: usize,
}

struct Loaded {
    result: Result<LoadedSession, &'static str>,
    hit: bool,
    write_ok: Option<bool>,
}

fn cache_key(info: &HistoryInfo) -> String {
    let body = json!({ "parser": PARSER_VERSION, "id": info.session.id, "root": info.session.root, "modifiedAtMs": info.updated_at });
    hex::encode(Sha256::digest(felan_json::to_string(&body).as_bytes()))
}

async fn load(
    storage: &dyn AgentRuntimeStorage,
    history: &dyn SessionsHistory,
    info: &HistoryInfo,
    key: &str,
    refresh: bool,
    signal: &CancellationToken,
) -> Result<Loaded, ReadError> {
    if let Some(reason) = info.diagnostic.as_ref() {
        return Ok(Loaded {
            result: Err(history::diagnostic_name(reason)),
            hit: false,
            write_ok: None,
        });
    }
    let path = format!("{CACHE_DIRECTORY}/{key}.json");
    let path = Path::new(&path);
    let root_id = &info.session.root;
    if !refresh
        && let Ok(bytes) = storage
            .read_file(
                path,
                &FileReadOptions {
                    max_bytes: Some(history_limits::FILE_BYTES),
                },
            )
            .await
        && let Ok(parsed) =
            felan_json::parse(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}'))
        && parsed["session"]["activity"].is_array()
    {
        let Value::Object(mut object) = parsed else {
            unreachable!("session with activity is cached in an object");
        };
        let session = object
            .shift_remove("session")
            .expect("cached session with activity");
        return Ok(Loaded {
            result: Ok(LoadedSession {
                root_id: root_id.clone(),
                session,
            }),
            hit: true,
            write_ok: None,
        });
    }
    if signal.is_cancelled() {
        return Err(ReadError::Cancelled);
    }
    let result = match history::read_entries(history, info, signal).await {
        Ok(events) => parse_events(&events, &info.session.id).ok_or(if events.is_empty() {
            "empty"
        } else {
            "unparseable"
        }),
        Err(e @ (ReadError::Cancelled | ReadError::Service(SessionErrorCode::Unavailable))) => {
            return Err(e);
        }
        Err(ReadError::Service(code)) => Err(history::code_name(code)),
        Err(ReadError::Unreadable) => Err("unreadable"),
    };
    if signal.is_cancelled() {
        return Err(ReadError::Cancelled);
    }
    let result = match result {
        Ok(session) => {
            let write_ok = if storage
                .mkdir(Path::new(CACHE_DIRECTORY), true)
                .await
                .is_ok()
            {
                storage
                    .write_file(
                        path,
                        felan_json::to_string(&json!({"session":session})).as_bytes(),
                    )
                    .await
                    .is_ok()
            } else {
                false
            };
            Loaded {
                result: Ok(LoadedSession {
                    root_id: root_id.clone(),
                    session,
                }),
                hit: false,
                write_ok: Some(write_ok),
            }
        }
        Err(reason) => Loaded {
            result: Err(reason),
            hit: false,
            write_ok: None,
        },
    };
    if signal.is_cancelled() {
        return Err(ReadError::Cancelled);
    }
    Ok(result)
}

pub(crate) async fn scan(
    storage: &dyn AgentRuntimeStorage,
    history: &dyn SessionsHistory,
    refs: &[HistoryInfo],
    refresh: bool,
    progress: impl Fn(usize),
    signal: &CancellationToken,
) -> Result<Scan, ReadError> {
    let keys: Vec<_> = refs.iter().map(cache_key).collect();
    let mut loaded = Vec::with_capacity(refs.len());
    let mut stats = Scan {
        loaded: Vec::new(),
        skipped: IndexMap::new(),
        hits: 0,
        misses: 0,
        writes: 0,
        errors: 0,
    };
    let workers = available_parallelism()
        .map_or(1, usize::from)
        .min(refs.len());
    let mut done = 0;
    let mut work = refs
        .iter()
        .zip(&keys)
        .enumerate()
        .map(|(index, (info, key))| async move {
            (
                index,
                load(storage, history, info, key, refresh, signal).await,
            )
        });
    let mut active: FuturesUnordered<_> = work.by_ref().take(workers).collect();
    let mut error = None;
    while let Some((index, result)) = active.next().await {
        match result {
            Ok(entry) => {
                if entry.hit {
                    stats.hits += 1;
                } else if refs[index].diagnostic.is_none() {
                    stats.misses += 1;
                }
                match entry.write_ok {
                    Some(true) => stats.writes += 1,
                    Some(false) => stats.errors += 1,
                    None => {}
                }
                match entry.result {
                    Ok(session) => loaded.push((index, session)),
                    Err(reason) => *stats.skipped.entry(reason).or_default() += 1,
                }
                done += 1;
                progress(done);
            }
            Err(reason) => {
                if error.is_none()
                    || matches!(reason, ReadError::Service(SessionErrorCode::Unavailable))
                {
                    error = Some(reason);
                }
            }
        }
        if error.is_none() && !signal.is_cancelled() {
            active.extend(work.by_ref().take(1));
        }
    }
    if let Some(error) = error {
        return Err(error);
    }
    if signal.is_cancelled() {
        return Err(ReadError::Cancelled);
    }
    stats.errors += prune(storage, keys.iter().map(String::as_str).collect()).await;
    loaded.sort_unstable_by_key(|(index, _)| *index);
    stats.loaded = loaded.into_iter().map(|(_, session)| session).collect();
    Ok(stats)
}

async fn prune(storage: &dyn AgentRuntimeStorage, keep: HashSet<&str>) -> usize {
    let Ok(files) = storage
        .list_files(Path::new(CACHE_DIRECTORY), &Default::default())
        .await
    else {
        return 0;
    };
    let mut errors = 0;
    for file in files {
        let Some(key) = file.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        if key.len() == 64
            && key
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && !keep.contains(key)
            && storage
                .remove(&Path::new(CACHE_DIRECTORY).join(file), false)
                .await
                .is_err()
        {
            errors += 1;
        }
    }
    errors
}
