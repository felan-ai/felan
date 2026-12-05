use async_trait::async_trait;
use felan_extension::{
    Result,
    services::{ModelCallOptions, TextModelInfo},
};
use felan_models::{AssistantMessage, Context};
use felan_runtime::CancellationToken;

pub use felan_extension::Mode as SessionTitleMode;

#[derive(Clone, Copy, Default)]
pub struct SessionTitleExtensionOptions {
    pub max_attempts: Option<f64>,
}

pub struct SessionTitlePreparationRequest<'a> {
    pub session_id: &'a str,
    pub prompt: &'a str,
    pub mode: SessionTitleMode,
    pub current_model: Option<&'a TextModelInfo>,
    pub parent_session: Option<&'a str>,
    pub signal: &'a CancellationToken,
}

pub struct SessionTitlePreparation {
    pub prompt: String,
    pub provider: String,
    pub models: Vec<TextModelInfo>,
    pub preferred_model: Option<TextModelInfo>,
}

pub struct SessionTitleCompletionRequest<'a> {
    pub session_id: &'a str,
    pub request_id: &'a str,
    pub model: &'a TextModelInfo,
    pub context: Context,
    pub options: ModelCallOptions,
}

pub struct SessionTitlePersistenceRequest<'a> {
    pub session_id: &'a str,
    pub request_id: &'a str,
    pub title: &'a str,
    pub response: &'a AssistantMessage,
}

macro_rules! names {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }
    };
}

names!(SessionTitleFailureStage {
    Prepare => "prepare",
    Complete => "complete",
    Persist => "persist",
});

names!(SessionTitleSkipReason {
    NonTuiMode => "non-tui-mode",
    ForkedSession => "forked-session",
    ResumedSession => "resumed-session",
    ModelUnavailable => "model-unavailable",
    HostDeclined => "host-declined",
    NoTextModels => "no-text-models",
    EmptyPrompt => "empty-prompt",
    EmptyResponse => "empty-response",
    EmptyTitle => "empty-title",
    UnexpectedStopReason => "unexpected-stop-reason",
    TitleAlreadySet => "title-already-set",
    PersistDeclined => "persist-declined",
    Aborted => "aborted",
});

pub struct SessionTitleSkip<'a> {
    pub session_id: &'a str,
    pub reason: SessionTitleSkipReason,
    pub detail: Option<&'a str>,
}

pub struct SessionTitleFailure<'a> {
    pub session_id: &'a str,
    pub stage: SessionTitleFailureStage,
    pub error: &'a str,
}

#[async_trait]
pub trait SessionTitleHost: Send + Sync {
    async fn prepare(
        &self,
        request: SessionTitlePreparationRequest<'_>,
    ) -> Result<Option<SessionTitlePreparation>>;

    async fn complete(
        &self,
        request: SessionTitleCompletionRequest<'_>,
    ) -> Result<AssistantMessage>;

    async fn set_title_if_missing(&self, _: SessionTitlePersistenceRequest<'_>) -> Result<bool> {
        Ok(true)
    }

    async fn report_error(&self, _: SessionTitleFailure<'_>) -> Option<Result<()>> {
        None
    }

    async fn report_skip(&self, _: SessionTitleSkip<'_>) -> Result<()> {
        Ok(())
    }
}
