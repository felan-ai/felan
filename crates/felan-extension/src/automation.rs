use crate::{ExtensionContext, Result};
use async_trait::async_trait;
use felan_models::ModelReference;
use felan_runtime::{CancellationToken, ClassifierEvaluation, ClassifierQuestions};
use serde_json::{Map, Value};
use std::sync::Arc;

pub enum SavingsCategory {
    OutputOptimization,
    ModelRouting,
    ContextManagement,
    Other,
}
pub enum ComparisonKind {
    ObservedComparison,
    EstimatedBaseline,
}
pub struct TokenUsage {
    pub input: f64,
    pub output: f64,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
    pub cache_write_1h: Option<f64>,
}
pub struct SavingsOutcome {
    pub cost_usd: Option<f64>,
    pub model: Option<ModelReference>,
    pub tokens: Option<TokenUsage>,
}
pub struct SavingsMeasurement {
    pub category: SavingsCategory,
    pub operation: Option<String>,
    pub baseline: SavingsOutcome,
    pub actual: SavingsOutcome,
    pub kind: ComparisonKind,
    pub method: String,
    pub calls: Option<u32>,
    pub tool: Option<String>,
    pub techniques: Option<Vec<String>>,
}
#[async_trait]
pub trait SavingsReporter: Send + Sync {
    async fn report(&self, measurement: SavingsMeasurement) -> Result<()>;
}
pub type Release = Box<dyn Fn() + Send + Sync>;
pub trait SelectionAutomation: Send + Sync {
    fn owner(&self) -> Option<String>;
    fn is_automated(&self) -> bool;
    fn acquire(&self, owner: &str) -> Release;
    fn on_manual_thinking_selection(&self, listener: Arc<dyn Fn() + Send + Sync>) -> Release;
}
pub struct ClassificationRequest {
    pub prompt: String,
    pub image_count: usize,
}
pub enum EvidenceRole {
    User,
    Assistant,
    Summary,
}
pub struct ConversationEvidence {
    pub role: EvidenceRole,
    pub text: String,
}
pub enum ToolOutcome {
    Ok,
    Failed,
}
pub struct ToolEvidence {
    pub tool: String,
    pub input: String,
    pub result: Option<ToolOutcome>,
    pub exit_code: Option<i32>,
    pub task_status: Option<String>,
}
pub struct SessionEvidence {
    pub conversation: Vec<ConversationEvidence>,
    pub tool_activity: Vec<ToolEvidence>,
}
pub struct Preparation {
    pub state: Option<Map<String, Value>>,
    pub questions: ClassifierQuestions,
}
#[async_trait]
pub trait ClassificationContribution: Send + Sync {
    fn id(&self) -> &str;
    async fn prepare(
        &self,
        request: &ClassificationRequest,
        session: &SessionEvidence,
        ctx: &ExtensionContext,
        signal: &CancellationToken,
    ) -> Result<Option<Preparation>>;
}
#[async_trait]
pub trait TurnClassification: Send + Sync {
    fn register(&self, contribution: Arc<dyn ClassificationContribution>) -> Result<()>;
    async fn result(
        &self,
        id: &str,
        request: &ClassificationRequest,
        ctx: &ExtensionContext,
    ) -> Result<Option<ClassifierEvaluation>>;
}
#[derive(Clone, Default)]
pub struct Automation {
    pub savings: Option<Arc<dyn SavingsReporter>>,
    pub selection: Option<Arc<dyn SelectionAutomation>>,
    pub turn_classification: Option<Arc<dyn TurnClassification>>,
}
