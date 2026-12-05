use rusqlite::{Connection, TransactionBehavior, params};
use std::{error::Error, time::Instant};

const COMMITS: usize = 200;

fn batch(settings: &str, data: &str) -> Result<(f64, f64), Box<dyn Error>> {
    let directory = tempfile::Builder::new()
        .prefix("felan-perf-audit-")
        .tempdir_in("/tmp")?;
    let mut db = Connection::open(directory.path().join("control.sqlite"))?;
    db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 1000;")?;
    db.execute_batch(settings)?;
    db.set_prepared_statement_cache_capacity(48);
    db.execute_batch(
        "CREATE TABLE rows (id TEXT PRIMARY KEY, ord INTEGER NOT NULL, data TEXT NOT NULL) STRICT;
         CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;",
    )?;
    let mut commits = [0.0; COMMITS];
    for (i, elapsed) in commits.iter_mut().enumerate() {
        let id = i.to_string();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.prepare_cached("INSERT INTO rows VALUES (?1, ?2, ?3)")?
            .execute(params![id, i as i64, data])?;
        let mut meta = tx.prepare_cached("INSERT OR REPLACE INTO meta VALUES (?1, ?2)")?;
        for (key, value) in [
            ("namespace", "fixture"),
            ("agentDir", "/tmp"),
            ("clock", &id),
        ] {
            meta.execute([key, value])?;
        }
        drop(meta);
        let start = Instant::now();
        tx.commit()?;
        *elapsed = start.elapsed().as_secs_f64() * 1e6;
    }
    let start = Instant::now();
    let busy: i32 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
    let checkpoint = start.elapsed().as_secs_f64() * 1e6;
    if busy != 0 {
        return Err("The isolated SQLite checkpoint reported a busy connection.".into());
    }
    commits.sort_by(f64::total_cmp);
    Ok((
        (commits[COMMITS / 2 - 1] + commits[COMMITS / 2]) / 2.0,
        checkpoint,
    ))
}

pub(super) fn measure(data: &str) -> Result<(), Box<dyn Error>> {
    println!("\nSQLite WAL, {COMMITS} commits per batch, one row and three metadata writes");
    for (label, settings) in [
        (
            "NORMAL, both fullfsync ON",
            "PRAGMA synchronous = NORMAL; PRAGMA fullfsync = ON; PRAGMA checkpoint_fullfsync = ON;",
        ),
        (
            "NORMAL, both fullfsync OFF",
            "PRAGMA synchronous = NORMAL; PRAGMA fullfsync = OFF; PRAGMA checkpoint_fullfsync = OFF;",
        ),
        (
            "FULL, both fullfsync ON",
            "PRAGMA synchronous = FULL; PRAGMA fullfsync = ON; PRAGMA checkpoint_fullfsync = ON;",
        ),
    ] {
        println!("{label}");
        batch(settings, data)?;
        let mut commits = [0.0; super::RUNS];
        let mut checkpoints = [0.0; super::RUNS];
        for (commit, checkpoint) in commits.iter_mut().zip(&mut checkpoints) {
            (*commit, *checkpoint) = batch(settings, data)?;
        }
        super::report("COMMIT median", commits);
        super::report("TRUNCATE checkpoint", checkpoints);
    }
    Ok(())
}
