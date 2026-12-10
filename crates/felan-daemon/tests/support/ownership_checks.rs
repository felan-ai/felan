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

#[cfg(feature = "production-target")]
#[test]
fn production_loads_a_missing_known_root_outside_the_agent_directory() -> Result<()> {
    let Some(f) = support::isolated(
        "ownership::tests::production_loads_a_missing_known_root_outside_the_agent_directory",
    ) else {
        return Ok(());
    };
    let mut input = f.input();
    input.store_roots = Some(vec![]);
    let owner = DaemonOwnership::acquire(&input, &f.coord())?;
    let mut production = owner.target().clone();
    production.namespace_id = "production".into();
    production.directory = production.agent.clone();
    let missing = f.0.join("missing/sessions");
    let roots = json!([missing, production.coordinator, production.runtime]);
    fs::write(production.agent.join(KNOWN), felan_json::to_string(&roots))?;
    let locked = production.root_set();
    load_known_roots(owner.target(), &locked);
    assert_eq!(owner.roots(), locked);
    load_known_roots(&production, &locked);
    assert_eq!(
        production.root_set(),
        [locked, vec![missing.clone()]].concat()
    );
    assert!(!missing.exists());
    assert_eq!(read_json(&production.agent.join(KNOWN)), Some(roots));
    owner.release()
}
