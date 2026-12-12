use crate::Outcome;
use std::fmt::Write as _;
use std::{
    collections::HashMap,
    future::Future,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use tokio::sync::{Mutex, oneshot};

#[derive(Default)]
struct Queue {
    id: u64,
    tails: HashMap<PathBuf, (u64, oneshot::Receiver<()>)>,
}
static QUEUE: LazyLock<Mutex<Queue>> = LazyLock::new(Mutex::default);

fn null_path_error(path: &str) -> String {
    let quote = if !path.contains('\'') {
        '\''
    } else if !path.contains('"') {
        '"'
    } else if !path.contains('`') && !path.contains("${") {
        '`'
    } else {
        '\''
    };
    let mut repr = String::from(quote);
    for c in path.chars() {
        match c {
            '\x08' => repr.push_str("\\b"),
            '\t' => repr.push_str("\\t"),
            '\n' => repr.push_str("\\n"),
            '\x0c' => repr.push_str("\\f"),
            '\r' => repr.push_str("\\r"),
            '\0'..='\x1f' | '\x7f'..='\u{9f}' => write!(repr, "\\x{:02X}", c as u32).unwrap(),
            c if c == quote || c == '\\' => {
                repr.push('\\');
                repr.push(c);
            }
            c => repr.push(c),
        }
    }
    repr.push(quote);
    if repr.encode_utf16().count() > 128 {
        let units: Vec<_> = repr.encode_utf16().take(128).collect();
        repr = String::from_utf16_lossy(&units) + "...";
    }
    format!(
        "The argument 'path' must be a string, Uint8Array, or URL without null bytes. Received {repr}"
    )
}

pub(crate) async fn run(
    path: PathBuf,
    operation: impl Future<Output = Outcome> + Send + 'static,
) -> Outcome {
    run_with_path_case(path, operation, cfg!(windows)).await
}

fn windows_comparison_key(path: &Path, canonical: bool) -> PathBuf {
    let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
    if canonical {
        // Rust adds a verbatim prefix during canonicalization that Node removes.
        if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
            return format!(r"\\{unc}").into();
        }
        if let Some(disk) = path.strip_prefix(r"\\?\")
            && disk.as_bytes().get(1) == Some(&b':')
        {
            return disk.into();
        }
    }
    path.into()
}

async fn run_with_path_case(
    path: PathBuf,
    operation: impl Future<Output = Outcome> + Send + 'static,
    windows: bool,
) -> Outcome {
    let mut queue = QUEUE.lock().await;
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(null_path_error(&path.to_string_lossy()));
    }
    let (key, canonical) = match tokio::fs::canonicalize(&path).await {
        Ok(p) => (p, true),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            (path, false)
        }
        Err(e) => {
            let error = felan_runtime::Error::Io(e);
            let msg = match error.code().as_deref() {
                Some("ELOOP") => "ELOOP: too many symbolic links encountered".into(),
                Some("EACCES") => "EACCES: permission denied".into(),
                Some("EPERM") => "EPERM: operation not permitted".into(),
                Some("ENAMETOOLONG") => "ENAMETOOLONG: name too long".into(),
                _ => error.to_string(),
            };
            return Err(format!("{msg}, realpath '{}'", path.display()));
        }
    };
    let key = if windows {
        windows_comparison_key(&key, canonical)
    } else {
        key
    };
    let (release, done) = oneshot::channel();
    queue.id = queue.id.wrapping_add(1);
    let id = queue.id;
    let previous = queue.tails.insert(key.clone(), (id, done));
    drop(queue);
    // Dropping a caller must not release the next writer before runtime I/O settles.
    tokio::spawn(async move {
        if let Some((_, wait)) = previous {
            let _ = wait.await;
        }
        let result = operation.await;
        let mut queue = QUEUE.lock().await;
        if queue.tails.get(&key).is_some_and(|(tail, _)| *tail == id) {
            queue.tails.remove(&key);
        }
        let _ = release.send(());
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::aborted;
    use crate::text;
    #[cfg(unix)]
    use felan_runtime::CancellationToken;
    use serde_json::json;
    use std::{
        sync::{Arc, Mutex as StdMutex},
        time::Duration,
    };
    #[cfg(unix)]
    #[tokio::test]
    async fn alias_waits_for_cancelled_io_but_another_path_does_not() {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        let target = tmp.path().join("target");
        std::fs::write(&target, []).unwrap();
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(&target, &alias).unwrap();
        let independent = tmp.path().join("independent");
        let events = Arc::new(StdMutex::new(Vec::new()));
        let record = {
            let events = events.clone();
            move |s: String| events.lock().unwrap().push(s)
        };
        let signal = CancellationToken::new();
        let (entered, start) = oneshot::channel();
        let (resume, wait) = oneshot::channel();
        let write = tokio::spawn(run(target.clone(), {
            let record = record.clone();
            let signal = signal.clone();
            async move {
                record("entered".into());
                entered.send(()).unwrap();
                wait.await.unwrap();
                tokio::fs::write(target, b"settled").await.unwrap();
                record("settled".into());
                aborted(&signal)?;
                Ok(text("", None))
            }
        }));
        start.await.unwrap();
        signal.cancel();
        let second = run(alias.clone(), {
            let record = record.clone();
            async move {
                record(format!(
                    "alias read {}",
                    tokio::fs::read_to_string(alias).await.unwrap()
                ));
                Ok(text("", None))
            }
        });
        let other = async move {
            run(independent, async move {
                record("independent".into());
                Ok(text("", None))
            })
            .await
            .unwrap();
            resume.send(()).unwrap();
        };
        tokio::time::timeout(Duration::from_secs(30), async {
            let (result, ()) = tokio::join!(biased; second,other);
            result.unwrap();
        })
        .await
        .expect("independent path could not release held write");
        let error = write.await.unwrap().unwrap_err();
        let expected = felan_json::parse(include_str!("../tests/queue.json")).unwrap();
        let actual = json!({"events":*events.lock().unwrap(),"error":error});
        assert_eq!(
            felan_json::to_string(&actual),
            felan_json::to_string(&expected)
        );
    }

    async fn missing_path_case(windows: bool, reference: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("Äntwort.txt");
        let alternate = tmp.path().join("äNTWORT.TXT");
        let events = Arc::new(StdMutex::new(Vec::new()));
        let record = {
            let events = events.clone();
            move |event| events.lock().unwrap().push(event)
        };
        let (entered, start) = oneshot::channel();
        let (resume, wait) = oneshot::channel();
        let first = tokio::spawn(run_with_path_case(
            target.clone(),
            {
                let record = record.clone();
                let target = target.clone();
                async move {
                    record("entered");
                    entered.send(()).unwrap();
                    wait.await.unwrap();
                    record("first write");
                    tokio::fs::write(target, b"first").await.unwrap();
                    Ok(text("", None))
                }
            },
            windows,
        ));
        start.await.unwrap();
        let second_path = if windows && cfg!(windows) {
            alternate.clone()
        } else {
            target.clone()
        };
        let second = run_with_path_case(
            alternate,
            {
                let record = record.clone();
                async move {
                    record("second write");
                    tokio::fs::write(second_path, b"second").await.unwrap();
                    Ok(text("", None))
                }
            },
            windows,
        );
        let unblock = async {
            run_with_path_case(
                tmp.path().join("independent"),
                async move {
                    record("independent");
                    Ok(text("", None))
                },
                windows,
            )
            .await
            .unwrap();
            resume.send(()).unwrap();
        };
        tokio::time::timeout(Duration::from_secs(30), async {
            if windows {
                let (result, ()) = tokio::join!(biased; second, unblock);
                result.unwrap();
            } else {
                second.await.unwrap();
                unblock.await;
            }
            first.await.unwrap().unwrap();
        })
        .await
        .expect("independent path could not release held write");
        let expected = felan_json::parse(include_str!("../tests/queue-missing.json")).unwrap();
        let content = tokio::fs::read_to_string(target).await.unwrap();
        let actual = json!({"events":*events.lock().unwrap(),"content":content});
        assert_eq!(
            felan_json::to_string(&actual),
            felan_json::to_string(&expected[reference]),
        );
    }

    #[tokio::test]
    async fn missing_path_case_sensitive_names_keep_independent_queues() {
        missing_path_case(false, "caseSensitive").await;
    }

    #[tokio::test]
    async fn missing_windows_path_spellings_wait_for_the_first_write() {
        missing_path_case(true, "windows").await;
    }

    #[test]
    fn canonical_windows_paths_keep_the_missing_path_key() {
        let expected = felan_json::parse(include_str!("../tests/queue-missing.json")).unwrap();
        for case in expected["canonicalWindows"].as_array().unwrap() {
            let canonical = Path::new(case["verbatim"].as_str().unwrap());
            let missing = Path::new(case["ordinary"].as_str().unwrap());
            let key = case["key"].as_str();
            assert_eq!(windows_comparison_key(canonical, true).to_str(), key);
            assert_eq!(windows_comparison_key(missing, false).to_str(), key);
        }
    }
}
