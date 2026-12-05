use crate::{Compaction, estimate_tokens};
use felan_session::SessionProjection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    Manual,
    Threshold,
    Overflow,
}

impl Reason {
    pub fn start_event(self) -> Value {
        json!({"type":"compaction_start","reason":self})
    }
    pub fn session_compact_event(
        self,
        entry: &Value,
        will_retry: bool,
        from_extension: bool,
    ) -> Value {
        json!({"type":"session_compact","compactionEntry":entry,"fromExtension":from_extension,"reason":self,"willRetry":will_retry})
    }
    pub fn success_event(
        self,
        compaction: &Compaction,
        after: &SessionProjection,
        will_retry: bool,
    ) -> Value {
        let result = json!({"summary":compaction.summary,"firstKeptEntryId":compaction.first_kept_entry_id,"tokensBefore":compaction.tokens_before,"estimatedTokensAfter":after.messages.iter().map(estimate_tokens).sum::<u64>(),"usage":compaction.usage,"details":compaction.details});
        json!({"type":"compaction_end","reason":self,"result":result,"aborted":false,"willRetry":will_retry})
    }
    pub fn failure_events(self, message: &str, aborted: bool, from_extension: bool) -> [Value; 2] {
        let mut event =
            json!({"type":"compaction_end","reason":self,"aborted":aborted,"willRetry":false});
        if !aborted {
            let label = match self {
                Self::Manual => "Compaction failed",
                Self::Overflow => "Context overflow recovery failed",
                Self::Threshold => "Auto-compaction failed",
            };
            event["errorMessage"] = json!(format!("{label}: {message}"));
        }
        let mut hook = json!({"type":"session_compact_failed","reason":self});
        if let Some(error) = event.get("errorMessage") {
            hook["errorMessage"] = error.clone();
        }
        hook["aborted"] = json!(aborted);
        hook["willRetry"] = json!(false);
        hook["fromExtension"] = json!(from_extension);
        [event, hook]
    }
}
