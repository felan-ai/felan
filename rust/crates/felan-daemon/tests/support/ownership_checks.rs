use super::*;
use crate::test_support as support;
#[test]
fn advisory_probe_and_hourly_refresh() -> Result<()> {
    let Some(f) = support::isolated("ownership::tests::advisory_probe_and_hourly_refresh") else {
        return Ok(());
    };
    let o = f.owner()?;
    let t = o.target();
    let claim = ledger(t.coordinator()).pop().unwrap();
    let e = Error::new("native_failure", "synthetic flock failure");
    assert_eq!(active(t, &claim, |_| Err(e.clone())).unwrap_err(), e);
    assert!(active(t, &claim, try_lock)?);
    let file = t.directory.join(STORE_LOCK);
    let mut s = o.0.state.lock().unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1800000000);
    refresh_timestamps(t, &mut s, old)?;
    let mtime = || fs::metadata(&file)?.modified();
    assert_eq!(mtime()?, old);
    refresh_timestamps(t, &mut s, old + Duration::from_secs(5))?;
    assert_eq!(mtime()?, old);
    let next = old + Duration::from_secs(7200);
    refresh_timestamps(t, &mut s, next)?;
    assert_eq!(mtime()?, next);
    drop(s);
    assert_eq!(
        json!(t.principal() == t.uid().to_string()),
        support::REF["principal"]
    );
    let owner = o.clone();
    let join = thread::spawn(move || owner.release());
    o.release()?;
    join.join().unwrap()?;
    Ok(())
}
