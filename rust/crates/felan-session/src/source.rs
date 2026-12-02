use std::{io, sync::Mutex};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

pub trait Sources: Send + Sync {
    fn session_id(&mut self) -> io::Result<String>;
    fn entry_uuid(&mut self) -> String;
    fn now_ms(&mut self) -> i64;
}

#[derive(Default)]
pub struct SystemSources;

#[derive(Default)]
struct Sequence {
    timestamp: i64,
    counter: Option<u64>,
}
impl Sequence {
    fn next(&mut self, now: i64, mut bytes: [u8; 16]) -> io::Result<String> {
        if !(0..=0xffffffffffff).contains(&now) {
            return Err(io::Error::other(
                "UUIDv7 timestamp must be an integer between 0 and 281474976710655",
            ));
        }
        self.timestamp = self.timestamp.max(now);
        let n = match self.counter {
            None => bytes[1..6].iter().fold(0, |n, b| n << 8 | u64::from(*b)),
            Some(0x1ffffffffff) => {
                return Err(io::Error::other("UUIDv7 generator sequence exhausted"));
            }
            Some(n) => n + 1,
        };
        self.counter = Some(n);
        bytes[..6].copy_from_slice(&self.timestamp.to_be_bytes()[2..]);
        bytes[6] = 0x70 | ((n >> 37) as u8 & 15);
        bytes[7] = (n >> 29) as u8;
        bytes[8] = 0x80 | ((n >> 23) as u8 & 63);
        bytes[9] = (n >> 15) as u8;
        bytes[10] = (n >> 7) as u8;
        bytes[11] = ((n as u8) << 1) | (bytes[11] & 1);
        Ok(Uuid::from_bytes(bytes).to_string())
    }
}
impl Sources for SystemSources {
    fn session_id(&mut self) -> io::Result<String> {
        static STATE: Mutex<Sequence> = Mutex::new(Sequence {
            timestamp: 0,
            counter: None,
        });
        STATE
            .lock()
            .map_err(|_| io::Error::other("Session ID generator unavailable"))?
            .next(self.now_ms(), Uuid::new_v4().into_bytes())
    }
    fn entry_uuid(&mut self) -> String {
        Uuid::new_v4().to_string()
    }
    fn now_ms(&mut self) -> i64 {
        (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
    }
}

pub(crate) fn generate_id(source: &mut dyn Sources, exists: impl Fn(&str) -> bool) -> String {
    for _ in 0..100 {
        let uuid = source.entry_uuid();
        let short = uuid.get(..8).unwrap_or(&uuid);
        if !exists(short) {
            return short.to_owned();
        }
    }
    source.entry_uuid()
}

pub(crate) fn iso(ms: i64) -> std::io::Result<String> {
    let t = OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .map_err(std::io::Error::other)?;
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    ))
}

pub(crate) fn millis(s: &str) -> Option<i64> {
    OffsetDateTime::parse(s, &Rfc3339)
        .ok()
        .map(|t| (t.unix_timestamp_nanos() / 1_000_000) as i64)
}

#[cfg(test)]
mod tests {
    use super::Sequence;
    #[test]
    fn pi_session_id_counter_and_backwards_clock() {
        let cases = felan_json::parse(include_str!("../tests/fixtures/session-ids.json")).unwrap();
        let mut state = Sequence::default();
        for c in cases.as_array().unwrap() {
            let bytes = std::array::from_fn(|i| c["bytes"][i].as_u64().unwrap() as u8);
            assert_eq!(
                state.next(c["ms"].as_i64().unwrap(), bytes).unwrap(),
                c["id"]
            );
        }
    }
}
