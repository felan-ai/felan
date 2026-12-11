use std::sync::{Arc, Mutex};

use felan_ext_memory::local::dreamer::MemoryWorkerRequest;
use felan_extension::Result;
use felan_session::{SessionEntry, Sources, SystemSources, Transcript, load_entries_from_file};
use serde_json::Value;
use time::OffsetDateTime;

struct Clock(fn() -> OffsetDateTime);

impl Sources for Clock {
    fn session_id(&mut self) -> std::io::Result<String> {
        SystemSources.session_id()
    }
    fn entry_uuid(&mut self) -> String {
        SystemSources.entry_uuid()
    }
    fn now_ms(&mut self) -> i64 {
        ((self.0)().unix_timestamp_nanos() / 1_000_000) as i64
    }
}

pub struct TestTranscript(Mutex<Transcript>);

impl TestTranscript {
    pub fn new(request: &MemoryWorkerRequest, thinking: &str, now: fn() -> OffsetDateTime) -> Self {
        let entries = load_entries_from_file(&request.transcript_path).unwrap();
        let mut transcript = Transcript::in_memory_with(
            request.runtime.cwd(),
            Default::default(),
            entries,
            Box::new(Clock(now)),
        )
        .unwrap();
        transcript
            .append_model_change(&request.model.provider, &request.model.id)
            .unwrap();
        transcript.append_thinking_level_change(thinking).unwrap();
        Self(Mutex::new(transcript))
    }

    pub fn entries(&self) -> Result<Arc<Vec<Arc<SessionEntry>>>> {
        Ok(self.0.lock().unwrap().shared_entries())
    }

    pub fn append_custom(&self, custom_type: &str, data: Option<Value>) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .append_custom_entry(custom_type, data)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    pub fn append_message(&self, message: Value) {
        self.0.lock().unwrap().append_message(message).unwrap();
    }
}
