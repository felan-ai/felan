use crate::paths::{self, Pin, open_file, prepare_control_directory, sync_owned_directory};
use crate::{Cause, MAX_SAFE, Ownership, Result, StoreError, digest, failure, invalid, timestamp};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde::Serialize;
use serde_json::json;
use std::{
    cell::Cell,
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Table {
    Sessions,
    Requests,
    Interactions,
    Continuations,
    Resources,
    Projections,
}
impl Table {
    pub const ROWS: [Self; 5] = [
        Self::Sessions,
        Self::Requests,
        Self::Interactions,
        Self::Continuations,
        Self::Resources,
    ];
    pub const ALL: [Self; 6] = [
        Self::Sessions,
        Self::Requests,
        Self::Interactions,
        Self::Continuations,
        Self::Resources,
        Self::Projections,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Sessions => "sessions",
            Self::Requests => "requests",
            Self::Interactions => "interactions",
            Self::Continuations => "continuations",
            Self::Resources => "resources",
            Self::Projections => "projections",
        }
    }
    fn upsert(self) -> String {
        format!(
            "INSERT INTO {} (id, ord, data) VALUES (?, ?, ?) ON CONFLICT(id) DO UPDATE SET ord = excluded.ord, data = excluded.data",
            self.name()
        )
    }
    fn delete(self) -> String {
        format!("DELETE FROM {} WHERE id = ?", self.name())
    }
    fn select(self) -> String {
        format!("SELECT id, ord, data FROM {} ORDER BY ord", self.name())
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct ControlRow {
    pub id: String,
    pub ord: i64,
    pub data: String,
}
#[derive(Debug)]
pub struct ControlMeta {
    pub namespace: String,
    pub agent_dir: String,
    pub clock: i64,
}
pub struct StoredControl {
    pub meta: ControlMeta,
    pub rows: HashMap<Table, Vec<ControlRow>>,
}
pub struct ControlChanges {
    pub meta: ControlMeta,
    pub upserts: Vec<(Table, ControlRow)>,
    pub deletes: Vec<(Table, String)>,
}
#[derive(Debug, PartialEq, Serialize)]
pub struct OutboxRow {
    pub seq: i64,
    pub bytes: i64,
    pub data: String,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PersistenceBoundary {
    BeforeCommit,
    AfterCommit,
}
pub type Fault = Arc<dyn Fn(PersistenceBoundary) -> Result<()> + Send + Sync>;
const AUX:&str="CREATE TABLE IF NOT EXISTS remote_records (kind TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY (kind, id)) STRICT;
  CREATE TABLE IF NOT EXISTS remote_outbox (session TEXT NOT NULL, seq INTEGER NOT NULL, bytes INTEGER NOT NULL, data TEXT NOT NULL, PRIMARY KEY (session, seq)) STRICT;
  CREATE TABLE IF NOT EXISTS held_runs (session TEXT PRIMARY KEY, data TEXT NOT NULL) STRICT;";
const META: &str = "INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value";
const RECORD: &str = "SELECT data FROM remote_records WHERE kind = ? AND id = ?";
const RECORDS: &str = "SELECT id, data FROM remote_records WHERE kind = ? ORDER BY id";
const PUT: &str = "INSERT INTO remote_records (kind, id, data) VALUES (?, ?, ?) ON CONFLICT(kind, id) DO UPDATE SET data = excluded.data";
const REMOVE: &str = "DELETE FROM remote_records WHERE kind = ? AND id = ?";
const OUTBOX: &str =
    "SELECT seq, bytes, data FROM remote_outbox WHERE session = ? AND seq > ? ORDER BY seq LIMIT ?";
const INSERT: &str = "INSERT INTO remote_outbox (session, seq, bytes, data) VALUES (?, ?, ?, ?)";
const TRIM: &str = "DELETE FROM remote_outbox WHERE session = ? AND seq <= ?";
const HELD: &str = "SELECT session, data FROM held_runs ORDER BY session";
const PUT_HELD: &str = "INSERT INTO held_runs (session, data) VALUES (?, ?) ON CONFLICT(session) DO UPDATE SET data = excluded.data";
const REMOVE_HELD: &str = "DELETE FROM held_runs WHERE session = ?";
const EXTENSIONS: [&str; 4] = ["", "-wal", "-shm", "-journal"];

pub struct ControlDatabase {
    pub(crate) owner: Arc<dyn Ownership>,
    directory: PathBuf,
    initialization: PathBuf,
    store_id: String,
    db: Option<Connection>,
    watch: Option<Box<dyn Send + Sync>>,
    init_pin: Option<Pin>,
    file_pin: Option<Pin>,
    rebuilt: bool,
    poisoned: Cell<bool>,
    fault: Option<Fault>,
}
impl ControlDatabase {
    pub fn open(owner: Arc<dyn Ownership>, directory: &Path, fault: Option<Fault>) -> Result<Self> {
        let directory = owner.assert_owns_path(directory)?;
        if owner.agent_dir().starts_with(&directory) {
            return Err(invalid(
                "Control state cannot contain its independent initialization record.",
            ));
        }
        let initialization = owner.agent_dir().join(format!(
            ".control-initialized-{}.json",
            digest(path_str(&directory)?)
        ));
        let mut s = Self {
            owner,
            directory,
            initialization,
            store_id: String::new(),
            db: None,
            watch: None,
            init_pin: None,
            file_pin: None,
            rebuilt: false,
            poisoned: Cell::new(false),
            fault,
        };
        if let Err(e) = s.initialize() {
            s.close();
            s.owner.assert_current()?;
            if !integrity(&e) {
                return Err(unreadable(e));
            }
            s.rebuilt = true;
            ignore_missing(fs::rename(
                &s.directory,
                s.directory
                    .with_added_extension(format!("corrupt-{}", timestamp())),
            ))?;
            ignore_missing(fs::remove_file(&s.initialization))?;
            s.initialize()
                .map_err(|_| failure("Control store cannot be created."))?;
        }
        Ok(s)
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn open_peer(&self) -> Result<Self> {
        self.assert_current()?;
        let mut peer = Self {
            owner: self.owner.clone(),
            directory: self.directory.clone(),
            initialization: self.initialization.clone(),
            store_id: self.store_id.clone(),
            db: None,
            watch: None,
            init_pin: Some(Pin::new(&self.initialization)?),
            file_pin: None,
            rebuilt: self.rebuilt,
            poisoned: Cell::new(false),
            fault: None,
        };
        peer.connect()?;
        self.assert_current()?;
        Ok(peer)
    }
    pub fn rebuilt(&self) -> bool {
        self.rebuilt
    }
    fn path(&self, suffix: &str) -> PathBuf {
        self.directory.join(format!("control.sqlite{suffix}"))
    }
    fn initialize(&mut self) -> Result<()> {
        self.watch.take();
        self.init_pin = None;
        let initialized = match open_file(self.owner.as_ref(), &self.initialization, false, false) {
            Ok(mut f) => {
                let mut buf = String::new();
                f.read_to_string(&mut buf)?;
                let parsed = felan_json::parse(buf.trim_start_matches('\u{feff}'))
                    .map_err(|_| StoreError::integrity())?;
                let id = parsed["storeId"].as_str().unwrap_or("");
                if parsed["version"].as_f64() != Some(1.)
                    || id.len() != 36
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f' | b'-'))
                    || parsed["directory"] != path_str(&self.directory)?
                {
                    return Err(StoreError::integrity());
                }
                self.store_id = id.to_owned();
                true
            }
            Err(e) if matches!(e.cause, Cause::Io(io::ErrorKind::NotFound, _)) => false,
            Err(e) => return Err(e),
        };
        if !initialized {
            if let Some(parent) = self.directory.parent() {
                let prefix = format!(
                    "{}.corrupt-",
                    self.directory
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                );
                self.rebuilt |= entries(parent)?.iter().any(|e| e.starts_with(&prefix));
            }
            if !entries(&self.directory)?.is_empty() {
                return Err(StoreError::integrity());
            }
            self.store_id = Uuid::new_v4().to_string();
            let mut f = open_file(self.owner.as_ref(), &self.initialization, true, true)?;
            f.write_all(
                felan_json::to_string(
                    &json!({"version":1,"storeId":self.store_id,"directory":self.directory}),
                )
                .as_bytes(),
            )?;
            paths::sync(&f)?;
            drop(f);
            sync_owned_directory(self.owner.as_ref(), self.owner.agent_dir())?;
            prepare_control_directory(self.owner.as_ref(), &self.directory)?;
        }
        self.init_pin = Some(Pin::new(&self.initialization)?);
        self.watch = Some(self.owner.watch_path(&self.directory)?);
        let files = EXTENSIONS
            .map(|e| self.path(e))
            .iter()
            .map(|p| match fs::symlink_metadata(p) {
                Ok(m) => Ok(Some(m)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            })
            .collect::<io::Result<Vec<_>>>()?;
        if files.iter().flatten().any(|m| !m.is_file()) {
            self.quarantine_files()?;
        } else if files[0].is_some() {
            open_file(self.owner.as_ref(), &self.path(""), true, false)?;
            match self.connect() {
                Ok(()) => return Ok(()),
                Err(e)
                    if matches!(e.cause, Cause::Integrity)
                        || matches!(e.cause,Cause::Sql(code) if !matches!(code &255,3|5|6|7|8|10|13|14)) =>
                {
                    self.disconnect();
                    self.quarantine_files()?
                }
                Err(e) => return Err(e),
            }
        } else if files[1..].iter().any(Option::is_some) {
            self.quarantine_files()?;
        }
        self.rebuilt |= initialized;
        self.create()
    }
    fn open_sqlite(&self) -> Result<Connection> {
        let db = Connection::open_with_flags(
            self.path(""),
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(std::time::Duration::ZERO)?;
        db.execute_batch("PRAGMA journal_mode = WAL")?;
        let sync = if paths::durable() {
            "PRAGMA synchronous = NORMAL; PRAGMA fullfsync = ON; PRAGMA checkpoint_fullfsync = ON"
        } else {
            "PRAGMA synchronous = OFF"
        };
        db.execute_batch(sync)?;
        db.execute_batch("PRAGMA busy_timeout = 1000")?;
        db.set_prepared_statement_cache_capacity(48);
        Ok(db)
    }
    fn connect(&mut self) -> Result<()> {
        let db = self.open_sqlite()?;
        let quick: String = db.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if quick != "ok" {
            return Err(StoreError::integrity());
        }
        let tables = db
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<std::collections::HashSet<String>>>()?;
        if !tables.contains("meta") || Table::ALL.iter().any(|t| !tables.contains(t.name())) {
            return Err(StoreError::integrity());
        }
        let meta = metadata(&db)?;
        if meta.get("format").map(String::as_str) != Some("1")
            || meta.get("storeId") != Some(&self.store_id)
        {
            return Err(StoreError::integrity());
        }
        for t in Table::ALL {
            if !meta.contains_key("namespace")
                && db
                    .prepare(&format!("SELECT 1 FROM {} LIMIT 1", t.name()))?
                    .exists([])?
            {
                return Err(StoreError::integrity());
            }
        }
        self.rebuilt = meta.get("remoteRebuilt").is_some_and(|s| s == "true");
        self.file_pin = Some(Pin::new(&self.path(""))?);
        self.db = Some(db);
        let db = self.conn()?;
        db.execute_batch("BEGIN IMMEDIATE")?;
        db.execute_batch(AUX)?;
        self.assert_current()?;
        db.execute_batch("COMMIT")?;
        self.assert_current()?;
        prepare(db)?;
        Ok(())
    }
    fn create(&mut self) -> Result<()> {
        open_file(self.owner.as_ref(), &self.path(""), true, true)?;
        let db = self.open_sqlite()?;
        db.execute_batch(
            "BEGIN IMMEDIATE; CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT",
        )?;
        for t in Table::ALL {
            db.execute_batch(&format!("CREATE TABLE {} (id TEXT PRIMARY KEY, ord INTEGER NOT NULL, data TEXT NOT NULL) STRICT",t.name()))?;
        }
        db.execute_batch(AUX)?;
        prepare(&db)?;
        db.execute(META, ["format", "1"])?;
        db.execute(META, ["storeId", &self.store_id])?;
        if self.rebuilt {
            db.execute(META, ["remoteRebuilt", "true"])?;
        }
        db.execute_batch("COMMIT")?;
        sync_owned_directory(self.owner.as_ref(), &self.directory)?;
        self.file_pin = Some(Pin::new(&self.path(""))?);
        self.db = Some(db);
        Ok(())
    }
    fn disconnect(&mut self) {
        self.db.take();
        self.file_pin.take();
    }
    pub fn close(&mut self) {
        self.disconnect();
        self.watch.take();
        self.init_pin.take();
    }
    fn conn(&self) -> Result<&Connection> {
        self.db
            .as_ref()
            .filter(|_| !self.poisoned.get())
            .ok_or_else(|| failure("Control store is closed or fenced after a failed commit."))
    }
    pub fn assert_current(&self) -> Result<()> {
        self.conn()?;
        self.owner.assert_current()?;
        for pin in self.init_pin.iter().chain(&self.file_pin) {
            pin.check()?;
        }
        Ok(())
    }
    fn quarantine_files(&mut self) -> Result<()> {
        self.rebuilt = true;
        let suffix = format!(
            "control-corrupt-{}-{}.sqlite",
            timestamp(),
            &Uuid::new_v4().to_string()[..8]
        );
        for ext in EXTENSIONS {
            ignore_missing(fs::rename(
                self.path(ext),
                self.directory.join(format!("{suffix}{ext}")),
            ))?;
        }
        self.file_pin = None;
        sync_owned_directory(self.owner.as_ref(), &self.directory)
    }
    pub fn quarantine(&mut self) -> Result<()> {
        self.assert_current()?;
        self.disconnect();
        self.quarantine_files()?;
        self.create()
    }
    pub fn read(&self) -> Result<Option<StoredControl>> {
        self.assert_current()?;
        let db = self.conn()?;
        let mut meta = metadata(db)?;
        let (Some(namespace), Some(agent_dir)) =
            (meta.remove("namespace"), meta.remove("agentDir"))
        else {
            return Ok(None);
        };
        let clock = meta
            .get("clock")
            .and_then(|v| number(v))
            .filter(|n| n.is_finite() && n.fract() == 0. && *n >= 0. && *n <= MAX_SAFE as f64)
            .map_or(-1, |n| n as i64);
        let mut rows = HashMap::new();
        for t in Table::ALL {
            let records = db
                .prepare_cached(&t.select())?
                .query_map([], |r| {
                    Ok(ControlRow {
                        id: r.get(0)?,
                        ord: r.get(1)?,
                        data: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for record in &records {
                safe_read(record.ord)?;
            }
            rows.insert(t, records);
        }
        self.assert_current()?;
        Ok(Some(StoredControl {
            meta: ControlMeta {
                namespace,
                agent_dir,
                clock,
            },
            rows,
        }))
    }
    pub fn write(&self, c: &ControlChanges) -> Result<()> {
        self.transaction(|s| {
            let db = s.conn()?;
            for (t, id) in &c.deletes {
                db.prepare_cached(&t.delete())?.execute([id])?;
            }
            for (t, row) in &c.upserts {
                db.prepare_cached(&t.upsert())?
                    .execute(params![row.id, row.ord, row.data])?;
            }
            let mut meta = db.prepare_cached(META)?;
            for (k, v) in [
                ("namespace", &c.meta.namespace),
                ("agentDir", &c.meta.agent_dir),
                ("clock", &c.meta.clock.to_string()),
            ] {
                meta.execute([k, v])?;
            }
            Ok(())
        })
        .map_err(|_| self.fence())
    }
    fn fence(&self) -> StoreError {
        self.poisoned.set(true);
        failure(
            "Control commit failed; outcome is uncertain. Stop admission and reopen only after writers settle.",
        )
    }
    fn boundary(&self, b: PersistenceBoundary) -> Result<()> {
        if let Some(f) = &self.fault {
            f(b)?;
        }
        self.assert_current()
    }
    pub fn transaction<T>(&self, f: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        self.assert_current()?;
        let db = self.conn()?;
        if !db.is_autocommit() {
            return Err(invalid("Nested control transactions are not supported."));
        }
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)
            .map_err(|_| failure("Control transaction could not begin; retry the operation."))?;
        let result = match f(self) {
            Ok(r) => r,
            Err(e) => {
                tx.rollback().map_err(|_| self.fence())?;
                return Err(e);
            }
        };
        self.boundary(PersistenceBoundary::BeforeCommit)
            .and_then(|()| Ok(tx.commit()?))
            .and_then(|()| self.boundary(PersistenceBoundary::AfterCommit))
            .map_err(|_| self.fence())?;
        Ok(result)
    }
    fn writable(&self) -> Result<&Connection> {
        self.assert_current()?;
        let db = self.conn()?;
        if db.is_autocommit() {
            Err(invalid("Remote writes require a transaction."))
        } else {
            Ok(db)
        }
    }
    pub fn record(&self, kind: &str, id: &str) -> Result<Option<String>> {
        self.assert_current()?;
        let r = self
            .conn()?
            .prepare_cached(RECORD)?
            .query_row([kind, id], |r| r.get(0))
            .optional()?;
        self.assert_current()?;
        Ok(r)
    }
    fn pairs(&self, sql: &str, params: impl rusqlite::Params) -> Result<Vec<(String, String)>> {
        self.assert_current()?;
        let r = self
            .conn()?
            .prepare_cached(sql)?
            .query_map(params, |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        self.assert_current()?;
        Ok(r)
    }
    pub fn records(&self, kind: &str) -> Result<Vec<(String, String)>> {
        self.pairs(RECORDS, [kind])
    }
    pub fn put_record(&self, kind: &str, id: &str, data: &str) -> Result<()> {
        self.writable()?
            .prepare_cached(PUT)?
            .execute([kind, id, data])?;
        Ok(())
    }
    pub fn delete_record(&self, kind: &str, id: &str) -> Result<()> {
        self.writable()?
            .prepare_cached(REMOVE)?
            .execute([kind, id])?;
        Ok(())
    }
    pub fn outbox(
        &self,
        session: &str,
        after: Option<i64>,
        limit: Option<i64>,
    ) -> Result<Vec<OutboxRow>> {
        self.assert_current()?;
        let after = after.unwrap_or(-1);
        let limit = limit.unwrap_or(-1);
        if !(-1..=MAX_SAFE).contains(&after) || !(-1..=MAX_SAFE).contains(&limit) {
            return Err(invalid("Invalid outbox range."));
        }
        let rows: Vec<OutboxRow> = self
            .conn()?
            .prepare_cached(OUTBOX)?
            .query_map(params![session, after, limit], |r| {
                Ok(OutboxRow {
                    seq: r.get(0)?,
                    bytes: r.get(1)?,
                    data: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        for row in &rows {
            safe_read(row.seq)?;
            safe_read(row.bytes)?;
        }
        self.assert_current()?;
        Ok(rows)
    }
    pub fn insert_outbox(&self, session: &str, seq: i64, bytes: i64, data: &str) -> Result<()> {
        let db = self.writable()?;
        if !(0..=MAX_SAFE).contains(&seq) || !(0..=MAX_SAFE).contains(&bytes) {
            return Err(invalid("Invalid outbox sequence or byte count."));
        }
        db.prepare_cached(INSERT)?
            .execute(params![session, seq, bytes, data])?;
        Ok(())
    }
    pub fn delete_outbox(&self, session: &str, through: Option<i64>) -> Result<()> {
        let db = self.writable()?;
        let through = through.unwrap_or(MAX_SAFE);
        if !(0..=MAX_SAFE).contains(&through) {
            return Err(invalid("Invalid outbox sequence."));
        }
        db.prepare_cached(TRIM)?
            .execute(params![session, through])?;
        Ok(())
    }
    pub fn held_runs(&self) -> Result<Vec<(String, String)>> {
        self.pairs(HELD, [])
    }
    pub fn write_held_runs(&self, put: &[(String, String)], remove: &[String]) -> Result<()> {
        self.transaction(|s| {
            let db = s.conn()?;
            for id in remove {
                db.prepare_cached(REMOVE_HELD)?.execute([id])?;
            }
            for (id, data) in put {
                db.prepare_cached(PUT_HELD)?.execute([id, data])?;
            }
            Ok(())
        })
    }
    #[cfg(test)]
    pub(crate) fn connection(&self) -> &Connection {
        self.conn().unwrap()
    }
}
fn prepare(db: &Connection) -> Result<()> {
    for t in Table::ALL {
        for sql in [t.upsert(), t.delete(), t.select()] {
            db.prepare_cached(&sql)?;
        }
    }
    for sql in [
        META,
        RECORD,
        RECORDS,
        PUT,
        REMOVE,
        OUTBOX,
        INSERT,
        TRIM,
        HELD,
        PUT_HELD,
        REMOVE_HELD,
    ] {
        db.prepare_cached(sql)?;
    }
    Ok(())
}
fn metadata(db: &Connection) -> Result<HashMap<String, String>> {
    Ok(db
        .prepare_cached("SELECT key, value FROM meta")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}
fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| invalid("Target paths must be bounded absolute paths without NUL."))
}
fn entries(dir: &Path) -> io::Result<Vec<String>> {
    match fs::read_dir(dir) {
        Ok(rows) => rows
            .map(|r| r.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e),
    }
}
fn ignore_missing(r: io::Result<()>) -> io::Result<()> {
    r.or_else(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(e)
        }
    })
}
fn integrity(e: &StoreError) -> bool {
    match e.cause {
        Cause::Integrity => true,
        Cause::Io(
            io::ErrorKind::NotFound
            | io::ErrorKind::NotADirectory
            | io::ErrorKind::IsADirectory
            | io::ErrorKind::AlreadyExists
            | io::ErrorKind::InvalidData,
            _,
        ) => true,
        #[cfg(unix)]
        Cause::Io(_, Some(nix::libc::ELOOP)) => true,
        _ => false,
    }
}
fn unreadable(e: StoreError) -> StoreError {
    let code: String = match e.cause {
        Cause::Control => return e,
        #[cfg(unix)]
        Cause::Io(_, Some(code)) => format!("{:?}", nix::errno::Errno::from_raw(code)),
        #[cfg(windows)]
        Cause::Io(_, Some(32 | 33)) => "EBUSY".into(),
        Cause::Io(io::ErrorKind::PermissionDenied, _) => "EACCES".into(),
        Cause::Io(io::ErrorKind::StorageFull, _) => "ENOSPC".into(),
        Cause::Io(io::ErrorKind::ReadOnlyFilesystem, _) => "EROFS".into(),
        Cause::Io(io::ErrorKind::OutOfMemory, _) => "ENOMEM".into(),
        Cause::Sql(_) => "ERR_SQLITE_ERROR".into(),
        _ => "unknown".into(),
    };
    failure(&format!(
        "Control state could not be read ({code}); it was left in place. Retry starting the daemon."
    ))
}

fn number(s: &str) -> Option<f64> {
    let s = s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if s.is_empty() {
        return Some(0.);
    }
    for (prefix, radix) in [("0x", 16), ("0b", 2), ("0o", 8)] {
        if s.get(..2).is_some_and(|p| p.eq_ignore_ascii_case(prefix)) {
            return u64::from_str_radix(&s[2..], radix).ok().map(|n| n as f64);
        }
    }
    s.parse().ok()
}

fn safe_read(n: i64) -> Result<()> {
    if (-MAX_SAFE..=MAX_SAFE).contains(&n) {
        Ok(())
    } else {
        Err(StoreError::new(
            "ERR_OUT_OF_RANGE",
            format!("Value is too large to be represented as a JavaScript number: {n}"),
        ))
    }
}
