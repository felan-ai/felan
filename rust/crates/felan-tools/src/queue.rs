use crate::Outcome;
use std::fmt::Write as _;
use std::{collections::HashMap, future::Future, io::ErrorKind, path::PathBuf, sync::LazyLock};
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
    let mut queue = QUEUE.lock().await;
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(null_path_error(&path.to_string_lossy()));
    }
    let key = match tokio::fs::canonicalize(&path).await {
        Ok(p) => p,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => path,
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{aborted, text};
    use felan_runtime::CancellationToken;
    use serde_json::json;
    use std::{
        sync::{Arc, Mutex as StdMutex},
        time::Duration,
    };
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
}
