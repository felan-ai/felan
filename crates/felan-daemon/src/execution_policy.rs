use crate::{Result, commands::reject, registry::Registry};
use serde_json::{Value, json};

pub(crate) fn initial_mode(params: &Value) -> &'static str {
    if params["requirePolicy"] == "acp-strict" {
        "acp-strict"
    } else {
        "host-default"
    }
}

impl Registry {
    pub(crate) fn set_tree_policy(&self, root: &str, effective: &str) -> Result<()> {
        self.check()?;
        let rows = self
            .input
            .store
            .lock()
            .unwrap()
            .session_metadatas_for_root(root)?;
        for row in rows.iter().filter(|row| row["state"] == "open") {
            if row["policy"]["effective"] == effective {
                continue;
            }
            let id = row["id"]
                .as_str()
                .ok_or_else(|| reject("invalid_request"))?;
            let generation = row["policy"]["generation"]
                .as_u64()
                .and_then(|current| current.checked_add(1))
                .ok_or_else(|| reject("invalid_request"))?;
            let policy = json!({"effective":effective,"generation":generation});
            if let Ok(entry) = self.entry(id) {
                entry.projection.with_state(|projection, _, store| {
                    projection.publish(
                        store,
                        json!({"type":"policy.updated","policy":policy}),
                        Some(json!({"policy":policy})),
                    )
                })?;
                entry.publish_queued()?;
            } else {
                self.input
                    .store
                    .lock()
                    .unwrap()
                    .update_session(id, json!({"policy":policy}))?;
            }
        }
        Ok(())
    }
}
