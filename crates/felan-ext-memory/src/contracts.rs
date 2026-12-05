use async_trait::async_trait;
use felan_extension::services::ServiceContract;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

pub const MEMORY_ARTIFACT_VERSION: u32 = 1;
pub const MEMORY_INPUT_MANIFEST_VERSION: u32 = 1;
pub const MEMORY_INPUT_PROJECTION_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryRole {
    Root,
    Reader,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryArtifact {
    pub version: u32,
    pub files: Vec<MemoryFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySnapshot {
    pub version: u32,
    pub files: Vec<MemoryFile>,
    pub fingerprint: String,
    pub memory_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCheckpoint {
    pub session_id: String,
    pub session_file: String,
    pub leaf_id: Option<String>,
    pub transcript_digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryInputRelation {
    Initial,
    Unchanged,
    Appended,
    Diverged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryInputProjection {
    pub version: u32,
    pub relation: MemoryInputRelation,
    pub included_entry_count: usize,
    pub evidence_record_count: usize,
    pub removed_entry_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_checkpoint: Option<SessionCheckpoint>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryProcessingState {
    #[default]
    Disabled,
    Idle,
    Scheduled,
    Processing,
    Blocked,
    Error,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryStatus {
    pub enabled: bool,
    pub state: MemoryProcessingState,
    pub pending_checkpoints: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_processed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMemoryStatus {
    #[serde(flatten)]
    pub status: MemoryStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consecutive_failures: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_retry_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_disabled: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySchedulerProjectStatus {
    pub project_root: String,
    pub status: LocalMemoryStatus,
}

#[async_trait]
pub trait MemorySchedulerService: Send + Sync {
    async fn status(&self) -> Result<Vec<MemorySchedulerProjectStatus>, String>;
}

pub static MEMORY_SCHEDULER_SERVICE: LazyLock<ServiceContract<dyn MemorySchedulerService>> =
    LazyLock::new(|| {
        ServiceContract::new("felan.memory.scheduler", 1).expect("valid built-in memory service ID")
    });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryInputSession {
    pub checkpoint: SessionCheckpoint,
    pub metadata_path: String,
    pub transcript_path: String,
    pub materialized_digest: String,
    pub byte_length: usize,
    pub redaction_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projection: Option<MemoryInputProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryInputManifest {
    pub version: u32,
    pub created_at: String,
    pub base_memory_fingerprint: String,
    pub sessions: Vec<MemoryInputSession>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryArtifactLimits {
    pub max_files: usize,
    pub max_file_bytes: usize,
    pub max_total_bytes: usize,
}

pub const DEFAULT_MEMORY_ARTIFACT_LIMITS: MemoryArtifactLimits = MemoryArtifactLimits {
    max_files: 256,
    max_file_bytes: 256 * 1024,
    max_total_bytes: 4 * 1024 * 1024,
};
