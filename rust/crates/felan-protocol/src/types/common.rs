use super::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Never {}

pub type AbsolutePath = String;

pub type Counter = u64;

pub type Cursor = String;

pub type DiagnosticText = String;

pub type Id = String;

pub type Name = String;

pub type Path = String;

pub type Revision = u64;

pub type StepTimeout = u64;

strings!(ClientKind { Tui="tui",Acp="acp",Headless="headless" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonIdentity {
    pub namespace_id: String,
    pub instance_id: String,
    pub agent_dir: String,
    pub root_set: DaemonIdentityRootSet,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DaemonTarget {
    Production(Box<DaemonTargetProduction>),
    Isolated(Box<DaemonTargetIsolated>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostBlocked {
    pub recoverable: bool,
    pub since: u64,
    pub message: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub step: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub session: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub pid: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostHeld {
    pub action: HostHeldAction,
    pub since: u64,
    pub until: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub runs: Option<u64>,
}

strings!(HostMode { Drain="drain",Force="force",Hold="hold" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub provider: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageRequest {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit: Option<serde_json::Number>,
}

strings!(Thinking { Off="off",Minimal="minimal",Low="low",Medium="medium",High="high",Xhigh="xhigh",Max="max" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmptyObject {}

pub type DaemonIdentityRootSet = Vec<String>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonTargetProduction {
    pub kind: literal::Production,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonTargetIsolated {
    pub kind: literal::Isolated,
    pub runtime_dir: String,
    pub fixture_root: String,
}

strings!(HostHeldAction { Stop="stop",Restart="restart" });
