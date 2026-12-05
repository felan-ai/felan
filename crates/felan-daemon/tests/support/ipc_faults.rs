use super::*;
use crate::test_support as support;
use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
};
use support::{REF, isolated};
#[tokio::test]
async fn unix_authentication_and_delivery() -> Result<()> {
    let Some(f) = isolated("ipc::tests::unix_authentication_and_delivery") else {
        return Ok(());
    };
    let o = f.owner()?;
    let (path, bound) = bind_owned(&o).await?;
    let counter = AtomicUsize::new(0);
    let calls = Arc::new(AtomicUsize::new(0));
    let n = calls.clone();
    let lookup = move |s: &UnixStream| match counter.fetch_add(1, Ordering::SeqCst) {
        0 => Ok(account_uid()? + 1),
        1 => Err(Error::new("native_failure", "peer lookup failed")),
        _ => peer_uid(s),
    };
    use crate::native_ownership::account_uid;
    let server = start_listener(path, bound, lookup, move |mut s| {
        let n = n.clone();
        async move {
            assert!(
                FdFlag::from_bits_truncate(fcntl(&s, FcntlArg::F_GETFD).unwrap())
                    .contains(FdFlag::FD_CLOEXEC)
            );
            assert!(
                OFlag::from_bits_truncate(fcntl(&s, FcntlArg::F_GETFL).unwrap())
                    .contains(OFlag::O_NONBLOCK)
            );
            n.fetch_add(1, Ordering::SeqCst);
            s.write_all(b"ok").await.unwrap();
        }
    })?;
    for _ in 0..2 {
        let mut p = connect_local_ipc(o.target()).await?;
        assert_eq!(p.read(&mut [0]).await?, 0);
    }
    let mut p = connect_local_ipc(o.target()).await?;
    let mut result = String::new();
    p.read_to_string(&mut result).await?;
    assert_eq!(result, "ok");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    server.close().await;
    let (path, bound) = bind_owned(&o).await?;
    let lock = o.target().directory().join(".felan-store.lock");
    let lookup = move |s: &UnixStream| {
        let uid = peer_uid(s)?;
        fs::rename(&lock, lock.with_extension("old"))?;
        Ok(uid)
    };
    let delivered = calls.clone();
    let server = start_listener(path, bound, lookup, move |_| {
        delivered.fetch_add(1, Ordering::SeqCst);
        async {}
    })?;
    let mut p = connect_local_ipc(o.target()).await?;
    assert_eq!(p.read(&mut [0]).await?, 0);
    assert_eq!(o.assert_current().unwrap_err().code, REF["fenced"]);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    server.close().await;
    o.release()
}
#[tokio::test]
async fn interrupted_listener_setup() -> Result<()> {
    let Some(f) = isolated("ipc::tests::interrupted_listener_setup") else {
        return Ok(());
    };
    let o = f.owner()?;
    assert_eq!(
        connect_native(o.target(), PROBE).await.unwrap_err().code,
        REF["noSocket"]
    );
    let (path, bound) = bind_owned(&o).await?;
    let endpoint = o.target().endpoint();
    fs::rename(endpoint, endpoint.with_extension("old"))?;
    fs::write(endpoint, "replacement")?;
    assert!(start_listener(path, bound, peer_uid, |_| async {}).is_err());
    assert_eq!(fs::read(endpoint)?, b"replacement");
    fs::remove_file(endpoint)?;
    let (path, bound) = bind_owned(&o).await?;
    fs::rename(
        o.target().directory().join(".felan-store.lock"),
        f.input().directory.join("old-store-lock"),
    )?;
    assert_eq!(
        start_listener(path, bound, peer_uid, |_| async {})
            .err()
            .unwrap()
            .code,
        REF["fenced"]
    );
    assert_eq!(
        connect_native(o.target(), PROBE).await.unwrap_err().code,
        "stale_endpoint"
    );
    o.release()
}
