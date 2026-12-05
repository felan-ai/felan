use crate::{
    SessionEntry, Transcript,
    context::{edited_content, system_checkpoint},
    js_trim,
    source::iso,
    text,
};
use serde_json::{Value, json};
use std::io;

#[derive(Default)]
pub struct SummaryOptions {
    pub details: Option<Value>,
    pub from_hook: Option<bool>,
    pub usage: Option<Value>,
}
impl SummaryOptions {
    fn add_to(self, e: &mut Value) {
        if let Some(v) = self.details {
            e["details"] = v;
        }
        if let Some(v) = self.usage {
            e["usage"] = v;
        }
        if let Some(v) = self.from_hook {
            e["fromHook"] = json!(v);
        }
    }
}

impl Transcript {
    fn add_metadata(&mut self, entry: &mut Value) -> io::Result<()> {
        entry["id"] = json!(self.next_id());
        entry["parentId"] = json!(self.leaf_id());
        entry["timestamp"] = json!(iso(self.sources.now_ms())?);
        Ok(())
    }
    fn base(&mut self, kind: &str) -> io::Result<Value> {
        let mut e = json!({"type":kind});
        self.add_metadata(&mut e)?;
        Ok(e)
    }
    pub fn append_message(&mut self, message: Value) -> io::Result<String> {
        let mut e = self.base("message")?;
        e["message"] = message;
        self.append_entry(e)
    }
    pub fn append_thinking_level_change(&mut self, level: &str) -> io::Result<String> {
        let mut e = self.base("thinking_level_change")?;
        e["thinkingLevel"] = json!(level);
        self.append_entry(e)
    }
    pub fn append_model_change(&mut self, provider: &str, model_id: &str) -> io::Result<String> {
        let mut e = self.base("model_change")?;
        e["provider"] = json!(provider);
        e["modelId"] = json!(model_id);
        self.append_entry(e)
    }
    pub fn append_usage(
        &mut self,
        kind: &str,
        provider: &str,
        model: &str,
        usage: Value,
        note: Option<&str>,
    ) -> io::Result<&SessionEntry> {
        let mut e = self.base("usage")?;
        e["kind"] = json!(kind);
        e["provider"] = json!(provider);
        e["model"] = json!(model);
        e["usage"] = usage;
        if let Some(note) = note.filter(|s| !s.is_empty()) {
            e["note"] = json!(note);
        }
        let id = self.append_entry(e)?;
        self.require_entry(&id)
    }
    pub fn append_compaction(
        &mut self,
        summary: &str,
        first_kept_entry_id: Option<&str>,
        tokens_before: u64,
        options: SummaryOptions,
    ) -> io::Result<String> {
        let ms = self.sources.now_ms();
        let checkpoint = system_checkpoint(&self.build_session_projection().messages, ms);
        let id = self.next_id();
        let mut e = json!({"type":"compaction","id":id,"parentId":self.leaf_id(),"timestamp":iso(ms)?,"summary":summary,"firstKeptEntryId":first_kept_entry_id.unwrap_or(&id),"tokensBefore":tokens_before});
        options.add_to(&mut e);
        if let Some(m) = checkpoint {
            e["systemMessage"] = m;
        }
        self.append_entry(e)
    }
    pub fn append_custom_entry(
        &mut self,
        custom_type: &str,
        data: Option<Value>,
    ) -> io::Result<String> {
        let mut e = json!({"type":"custom","customType":custom_type});
        if let Some(v) = data {
            e["data"] = v;
        }
        self.add_metadata(&mut e)?;
        self.append_entry(e)
    }
    pub fn append_session_info(&mut self, name: &str) -> io::Result<String> {
        let mut cleaned = String::new();
        let mut newline = false;
        for c in name.chars() {
            if matches!(c, '\r' | '\n') {
                if !newline {
                    cleaned.push(' ');
                }
                newline = true;
            } else {
                cleaned.push(c);
                newline = false;
            }
        }
        let mut e = self.base("session_info")?;
        e["name"] = json!(js_trim(&cleaned));
        self.append_entry(e)
    }
    pub fn append_custom_message_entry(
        &mut self,
        custom_type: &str,
        content: Value,
        display: bool,
        details: Option<Value>,
    ) -> io::Result<String> {
        let mut e = json!({"type":"custom_message","customType":custom_type,"content":content,"display":display});
        if let Some(v) = details {
            e["details"] = v;
        }
        self.add_metadata(&mut e)?;
        self.append_entry(e)
    }
    pub fn append_context_edit(
        &mut self,
        target_id: &str,
        mut replacement: Value,
    ) -> io::Result<String> {
        if !replacement.is_null()
            && !(replacement["content"].is_string() || replacement["content"].is_array())
        {
            return Err(io::Error::other(
                "Context edit replacement must be null or contain string/array content",
            ));
        }
        let target = self.require_entry(target_id)?;
        if !self.get_branch(None).iter().any(|e| e["id"] == target_id) {
            return Err(io::Error::other(format!(
                "Entry {target_id} is not on the active branch"
            )));
        }
        let role = match text(target, "type") {
            "custom_message" => "custom",
            "message"
                if matches!(
                    text(&target["message"], "role"),
                    "assistant" | "toolResult" | "user"
                ) =>
            {
                text(&target["message"], "role")
            }
            _ => {
                return Err(io::Error::other(format!(
                    "Entry {target_id} does not contribute editable model content"
                )));
            }
        };
        if matches!(role, "assistant" | "toolResult") && replacement["content"].is_string() {
            replacement = json!({"content":edited_content(role,&replacement["content"])});
        }
        let mut e = self.base("context_edit")?;
        e["targetId"] = json!(target_id);
        e["replacement"] = replacement;
        self.append_entry(e)
    }
    pub fn append_label_change(
        &mut self,
        target_id: &str,
        label: Option<&str>,
    ) -> io::Result<String> {
        self.require_entry(target_id)?;
        let mut e = self.base("label")?;
        e["targetId"] = json!(target_id);
        if let Some(s) = label {
            e["label"] = json!(s);
        }
        self.append_entry(e)
    }
    pub fn branch_with_summary(
        &mut self,
        branch_from_id: Option<&str>,
        summary: &str,
        options: SummaryOptions,
    ) -> io::Result<String> {
        let from = self.leaf_id().unwrap_or("root").to_owned();
        if let Some(id) = branch_from_id {
            self.branch(id)?;
        } else {
            self.reset_leaf();
        }
        let mut e = self.base("branch_summary")?;
        e["fromId"] = json!(from);
        e["summary"] = json!(summary);
        options.add_to(&mut e);
        self.append_entry(e)
    }
}
