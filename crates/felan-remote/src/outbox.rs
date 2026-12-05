use crate::{Error, Result, content::published_event, state::uuid};
use felan_store::{ControlDatabase, MAX_SAFE, OutboxRow};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap};

#[derive(Clone, Copy, Default)]
struct Cursor {
    acked: i64,
    last: i64,
    dropped: bool,
    bytes: i64,
}
impl Cursor {
    fn data(self) -> String {
        felan_json::to_string(
            &json!({"version":1,"acked":self.acked,"lastSeq":self.last,"dropped":self.dropped}),
        )
    }
}
pub struct RemoteOutbox<'a> {
    db: &'a ControlDatabase,
    cursors: RefCell<HashMap<String, Cursor>>,
    total: std::cell::Cell<Option<i64>>,
}
impl<'a> RemoteOutbox<'a> {
    pub fn new(db: &'a ControlDatabase) -> Result<Self> {
        db.assert_current()?;
        Ok(Self {
            db,
            cursors: RefCell::default(),
            total: Default::default(),
        })
    }
    fn cursor(&self, id: &str) -> Result<Cursor> {
        self.db.assert_current()?;
        if let Some(c) = self.cursors.borrow().get(id) {
            return Ok(*c);
        }
        let mut c = Cursor::default();
        if let Some(raw) = self.db.record("outbox_cursor", id)? {
            let v = felan_json::parse(&raw)?;
            let err = || Error::new("storage_failure", "Invalid remote acknowledgement cursor.");
            c.acked = v["acked"].as_i64().ok_or_else(err)?;
            c.last = v["lastSeq"].as_i64().ok_or_else(err)?;
            c.dropped = v["dropped"].as_bool().ok_or_else(err)?;
            if v["version"] != 1
                || !(0..=MAX_SAFE).contains(&c.last)
                || !(0..=c.last).contains(&c.acked)
            {
                return Err(err());
            }
        }
        let mut last = c.acked;
        loop {
            let rows = self.db.outbox(
                id,
                if last == c.acked { None } else { Some(last) },
                Some(64),
            )?;
            let n = rows.len();
            for row in rows {
                if c.dropped || row.seq != last + 1 {
                    return Err(Error::new(
                        "storage_failure",
                        "Remote outbox sequence is not contiguous.",
                    ));
                }
                entry(id, &row)?;
                c.bytes += row.bytes;
                last = row.seq;
            }
            if n < 64 {
                break;
            }
        }
        if last != c.last {
            return Err(Error::new(
                "storage_failure",
                "Remote outbox is missing unacknowledged entries.",
            ));
        }
        self.cursors.borrow_mut().insert(id.into(), c);
        Ok(c)
    }
    fn total(&self) -> Result<i64> {
        if let Some(n) = self.total.get() {
            return Ok(n);
        }
        let mut n = 0;
        for (id, _) in self.db.records("outbox_cursor")? {
            n += self.cursor(&id)?.bytes;
        }
        self.total.set(Some(n));
        Ok(n)
    }
    fn update(&self, id: &str, old: Cursor, c: Cursor) {
        self.cursors.borrow_mut().insert(id.into(), c);
        self.total
            .set(self.total.get().map(|n| n + c.bytes - old.bytes));
    }
    pub fn initialize(&self, id: &str, items: &[Value]) -> Result<()> {
        let id = uuid(id)?;
        let c = self.cursor(&id)?;
        if c.dropped {
            return Err(dropped());
        }
        if c.last == 0 {
            self.append_to(&id, c, items)?;
        }
        Ok(())
    }
    pub fn append(&self, id: &str, items: &[Value]) -> Result<()> {
        let id = uuid(id)?;
        let c = self.cursor(&id)?;
        if c.dropped {
            return Err(dropped());
        }
        if !items.is_empty() {
            self.append_to(&id, c, items)?;
        }
        Ok(())
    }
    fn append_to(&self, id: &str, old: Cursor, items: &[Value]) -> Result<()> {
        let mut c = old;
        let mut rows = Vec::new();
        for item in items {
            c.last = next(c.last)?;
            let e = published_event(
                id,
                &json!({"seq":c.last,"rev":item["rev"],"occurredAt":item["occurredAt"],"change":item["change"]}),
            )?;
            let r = encode(&e)?;
            c.bytes += r.bytes;
            rows.push(r);
        }
        if c.bytes > 64 * 1024 * 1024 || self.total()? + c.bytes - old.bytes > 256 * 1024 * 1024 {
            return Err(Error::new(
                "request_capacity",
                if c.bytes > 64 * 1024 * 1024 {
                    "Remote outbox pending data exceeds the 64 MiB per-session limit."
                } else {
                    "Remote outbox pending data exceeds the 256 MiB total limit."
                },
            ));
        }
        self.db.transaction(|db| {
            for row in rows {
                db.insert_outbox(id, row.seq, row.bytes, &row.data)?;
            }
            db.put_record("outbox_cursor", id, &c.data())
        })?;
        self.update(id, old, c);
        Ok(())
    }
    pub fn next_seq(&self, id: &str) -> Result<i64> {
        let c = self.cursor(&uuid(id)?)?;
        if c.dropped {
            return Err(dropped());
        }
        next(c.last)
    }
    pub fn acked(&self, id: &str) -> Result<i64> {
        Ok(self.cursor(&uuid(id)?)?.acked)
    }
    pub fn pending(&self, id: &str) -> Result<Vec<Value>> {
        let id = uuid(id)?;
        let c = self.cursor(&id)?;
        let mut items = Vec::new();
        let mut bytes = 0;
        let mut after = c.acked;
        while after < c.last && items.len() < 500 {
            let rows = self.db.outbox(&id, Some(after), Some(8))?;
            if rows.is_empty() {
                return Err(Error::new(
                    "storage_failure",
                    "Remote outbox is missing unacknowledged entries.",
                ));
            }
            for row in rows {
                bytes += row.bytes;
                if !items.is_empty() && (bytes > 4194304 || items.len() == 500) {
                    return Ok(items);
                }
                after = row.seq;
                items.push(entry(&id, &row)?);
            }
        }
        Ok(items)
    }
    pub fn acknowledge(&self, id: &str, seq: i64) -> Result<()> {
        let id = uuid(id)?;
        let old = self.cursor(&id)?;
        if !(0..=old.last).contains(&seq) {
            return Err(Error::msg(
                "Acknowledgement exceeds the highest appended sequence.",
            ));
        }
        if seq <= old.acked {
            return Ok(());
        }
        let mut c = old;
        while c.acked < seq {
            let rows = self
                .db
                .outbox(&id, Some(c.acked), Some((seq - c.acked).min(16)))?;
            if rows.is_empty() {
                return Err(Error::new(
                    "storage_failure",
                    "Remote outbox is missing unacknowledged entries.",
                ));
            }
            for row in rows {
                c.acked = row.seq;
                c.bytes -= row.bytes;
            }
        }
        self.db.transaction(|db| {
            db.delete_outbox(&id, Some(seq))?;
            db.put_record("outbox_cursor", &id, &c.data())
        })?;
        self.update(&id, old, c);
        Ok(())
    }
    pub fn fast_forward(&self, id: &str, seq: i64) -> Result<()> {
        let id = uuid(id)?;
        let old = self.cursor(&id)?;
        if old.dropped {
            return Err(dropped());
        }
        if seq <= old.last || seq > MAX_SAFE - (old.last - old.acked) {
            return Err(Error::msg(
                "Platform sequence must be at least the next remote outbox sequence.",
            ));
        }
        let mut rows = self.db.outbox(&id, None, None)?;
        let mut c = Cursor {
            acked: seq,
            last: seq,
            ..Default::default()
        };
        for row in &mut rows {
            let mut v = entry(&id, row)?;
            c.last = next(c.last)?;
            v["seq"] = json!(c.last);
            *row = encode(&v)?;
            c.bytes += row.bytes;
        }
        self.db.transaction(|db| {
            db.delete_outbox(&id, None)?;
            for row in rows {
                db.insert_outbox(&id, row.seq, row.bytes, &row.data)?;
            }
            db.put_record("outbox_cursor", &id, &c.data())
        })?;
        self.update(&id, old, c);
        Ok(())
    }
    pub fn drop_session(&self, id: &str) -> Result<()> {
        let id = uuid(id)?;
        let old = self.cursor(&id)?;
        let c = Cursor {
            acked: old.last,
            last: old.last,
            dropped: true,
            bytes: 0,
        };
        self.db.transaction(|db| {
            db.delete_outbox(&id, None)?;
            db.put_record("outbox_cursor", &id, &c.data())
        })?;
        self.update(&id, old, c);
        Ok(())
    }
    pub fn discard(&self, id: &str) -> Result<()> {
        let id = uuid(id)?;
        let c = self.cursor(&id)?;
        if c.acked != 0 || c.dropped {
            return Err(Error::msg(
                "Only an unpublished remote outbox can be discarded.",
            ));
        }
        self.db.transaction(|db| {
            db.delete_outbox(&id, None)?;
            db.delete_record("outbox_cursor", &id)
        })?;
        self.update(&id, c, Cursor::default());
        Ok(())
    }
    pub fn pending_count(&self) -> Result<i64> {
        self.sessions()?.into_iter().try_fold(0, |sum, id| {
            let cursor = self.cursor(&id)?;
            Ok(sum + cursor.last - cursor.acked)
        })
    }
    pub fn sessions(&self) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        for (id, _) in self.db.records("outbox_cursor")? {
            let c = self.cursor(&id)?;
            if !c.dropped && c.last > c.acked {
                ids.push(id);
            }
        }
        Ok(ids)
    }
}
fn dropped() -> Error {
    Error::msg("Remote outbox session was dropped permanently.")
}
fn next(last: i64) -> Result<i64> {
    if last >= MAX_SAFE {
        Err(Error::msg("Remote publication sequence exhausted."))
    } else {
        Ok(last + 1)
    }
}
fn encode(e: &Value) -> Result<OutboxRow> {
    let seq = e["seq"]
        .as_i64()
        .ok_or_else(|| Error::msg("Invalid remote sequence."))?;
    let data = felan_json::to_string(
        &json!({"seq":seq,"rev":e["rev"],"occurredAt":e["occurredAt"],"change":e["change"]}),
    );
    Ok(OutboxRow {
        seq,
        bytes: data.len() as i64 + 1,
        data,
    })
}
fn entry(id: &str, r: &OutboxRow) -> Result<Value> {
    let v = felan_json::parse(&r.data)?;
    if v["seq"] != r.seq || r.bytes != r.data.len() as i64 + 1 {
        return Err(Error::new(
            "storage_failure",
            "Remote outbox contains an invalid record.",
        ));
    }
    published_event(id, &v)?;
    Ok(v)
}
