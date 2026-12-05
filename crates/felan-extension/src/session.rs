use crate::{
    ExtensionContext, RegisteredTool, Result,
    hooks::{Compaction, PromptOptions, StreamingBehavior},
};
use async_trait::async_trait;
use felan_models::{ContentBlock, Model};
use felan_session::Transcript;
use serde_json::Value;

#[derive(Default)]
pub struct UserMessage {
    pub text: String,
    pub images: Option<Vec<ContentBlock>>,
    pub deliver_as: Option<StreamingBehavior>,
    pub expand_prompt_templates: bool,
}
#[derive(Clone)]
pub struct ScopedModel {
    pub model: Model,
    pub thinking_level: Option<String>,
}
pub struct ContextUsage {
    pub context_window: f64,
    pub tokens: Option<f64>,
    pub percent: Option<f64>,
}
pub enum CommandSource {
    Extension,
    Skill,
    Prompt,
}
pub struct CommandInfo {
    pub name: String,
    pub description: Option<String>,
    pub source: CommandSource,
    pub path: Option<String>,
}

#[async_trait]
pub trait SessionAccess: Send + Sync {
    fn visit_transcript(&self, read: &mut (dyn FnMut(&Transcript) + Send)) -> Result<()>;
    fn scoped_models(&self) -> Result<Vec<ScopedModel>>;
    fn all_tools(&self) -> Result<Vec<RegisteredTool>>;
    fn commands(&self) -> Result<Vec<CommandInfo>>;
    fn settings(&self) -> Result<Value>;
    fn system_prompt_options(&self) -> Result<PromptOptions>;
    fn context_usage(&self) -> Result<Option<ContextUsage>>;
    fn is_idle(&self) -> Result<bool>;
    fn has_pending_messages(&self) -> Result<bool>;
    async fn wait_for_idle(&self) -> Result<()>;
    async fn send_user_message(&self, message: UserMessage) -> Result<()>;
    fn append_entry(&self, custom_type: &str, data: Option<Value>) -> Result<()>;
    async fn set_session_name(&self, name: &str) -> Result<()>;
    fn set_label(&self, entry_id: &str, label: Option<&str>) -> Result<()>;
    async fn compact(&self, _instructions: Option<&str>) -> Result<Compaction> {
        Err("Compaction is unavailable".into())
    }
}
impl ExtensionContext {
    pub fn session(&self) -> Result<&dyn SessionAccess> {
        self.session_access
            .as_deref()
            .ok_or_else(|| "Session is unavailable".into())
    }
    pub fn read_transcript<T: Send>(
        &self,
        mut read: impl FnMut(&Transcript) -> T + Send,
    ) -> Result<T> {
        let mut result = None;
        self.session()?
            .visit_transcript(&mut |t| result = Some(read(t)))?;
        result.ok_or_else(|| "Session is unavailable".into())
    }
}
