#![cfg(unix)]

use felan_runtime::{AgentRuntimeStorage, create_local_runtime_storage};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    time::Duration,
};

const PREFIX: &str = "completion.json.daemon";

#[tokio::test]
async fn reader_sees_only_complete_records_during_replacement() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let storage = create_local_runtime_storage(dir.path());
    let path = Path::new("info.json");
    let record = |c: &str| format!("{{\"command\":\"{}\"}}\n", c.repeat(512 * 1024));
    let first = record("a");
    let second = record("b");
    storage.write_file(path, first.as_bytes()).await.unwrap();
    let (done, mut completed) = tokio::sync::oneshot::channel();

    let (_, reads) = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(
            async {
                for content in [&second, &first].into_iter().cycle().take(256) {
                    storage
                        .replace_file(path, content.as_bytes(), PREFIX)
                        .await
                        .unwrap();
                }
                done.send(()).unwrap();
            },
            async {
                let mut reads = 0;
                while completed.try_recv() == Err(tokio::sync::oneshot::error::TryRecvError::Empty)
                {
                    let bytes = storage.read_file(path, &Default::default()).await.unwrap();
                    assert!(
                        bytes == first.as_bytes() || bytes == second.as_bytes(),
                        "read {reads} returned {} bytes instead of a whole record",
                        bytes.len()
                    );
                    reads += 1;
                }
                reads
            }
        )
    })
    .await
    .expect("finished reading and replacing records within 30 seconds");
    assert!(reads > 1, "only {reads} reads overlapped writes");
    assert_eq!(fs::read(dir.path().join(path)).unwrap(), first.as_bytes());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn replacement_matches_write_file_bytes_and_modes() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let storage = create_local_runtime_storage(dir.path());
    let original = Path::new("original.json");
    let replacement = Path::new("completion.json");
    let check = |content: &[u8]| {
        let original = dir.path().join(original);
        let replacement = dir.path().join(replacement);
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        assert_eq!(fs::read(original.as_path()).unwrap(), content);
        assert_eq!(fs::read(replacement.as_path()).unwrap(), content);
        assert_eq!(mode(&replacement), mode(&original));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    };

    storage.write_file(original, b"initial\n").await.unwrap();
    storage
        .replace_file(replacement, b"initial\n", PREFIX)
        .await
        .unwrap();
    check(b"initial\n");

    for path in [original, replacement] {
        fs::set_permissions(dir.path().join(path), fs::Permissions::from_mode(0o640)).unwrap();
    }
    storage.write_file(original, b"updated\n").await.unwrap();
    storage
        .replace_file(replacement, b"updated\n", PREFIX)
        .await
        .unwrap();
    check(b"updated\n");
}

#[tokio::test]
async fn replacement_checks_storage_containment_and_follows_internal_links() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let root = dir.path().join("storage");
    fs::create_dir(&root).unwrap();
    fs::write(dir.path().join("outside"), b"outside").unwrap();
    symlink("../outside", root.join("escape")).unwrap();
    symlink("target", root.join("link")).unwrap();
    let storage = create_local_runtime_storage(&root);

    for path in ["../outside", "escape"] {
        assert!(
            storage
                .replace_file(Path::new(path), b"changed", PREFIX)
                .await
                .is_err()
        );
    }
    assert!(
        storage
            .replace_file(Path::new("target"), b"changed", "../bad")
            .await
            .is_err()
    );
    assert_eq!(fs::read(dir.path().join("outside")).unwrap(), b"outside");
    storage
        .replace_file(Path::new("link"), b"inside", PREFIX)
        .await
        .unwrap();
    assert_eq!(
        fs::read_link(root.join("link")).unwrap(),
        Path::new("target")
    );
    assert_eq!(fs::read(root.join("target")).unwrap(), b"inside");
}
