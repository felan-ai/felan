pub const CONTROL_VERSION: usize = 1;
pub const ERROR_CODES: &[&str] = &[
    "invalid_request",
    "unsupported_operation",
    "protocol_mismatch",
    "unavailable",
    "authentication_required",
    "busy",
    "request_conflict",
    "stale_request",
    "expired",
    "not_found",
    "forbidden",
    "already_resolved",
    "storage_failure",
    "ownership_lost",
    "resync_required",
    "indeterminate",
    "request_capacity",
    "target_mismatch",
];
pub const HOST_PAIRING_ERROR_CODES: &[&str] = &[
    "authorization_pending",
    "slow_down",
    "access_denied",
    "expired_token",
    "unsupported_schema",
    "rate_limited",
];
pub const HOST_PAIRING_USER_CODE_PATTERN: &str =
    "^[BCDFGHJKLMNPQRSTVWXZ]{4}-[BCDFGHJKLMNPQRSTVWXZ]{4}$";
pub const HOST_TOKEN_ERROR_CODES: &[&str] = &[
    "invalid_pat",
    "not_a_member",
    "host_revoked",
    "unsupported_schema",
    "rate_limited",
];
pub const INTERACTION_KINDS: &[&str] = &[
    "select",
    "confirm",
    "input",
    "editor",
    "tool_approval",
    "dependency",
    "form",
];
pub const KNOWN_CHANGE_TYPES: &[&str] = &[
    "message.completed",
    "tool.updated",
    "run.updated",
    "queue.updated",
    "interaction.requested",
    "interaction.resolved",
    "metadata.updated",
    "model.updated",
    "branch.updated",
    "policy.updated",
    "child.updated",
    "executions.changed",
    "process.updated",
    "tasks.updated",
    "presentation.updated",
    "presentation.removed",
    "catalog.updated",
    "stream.completion_only",
];
pub mod limits {
    pub const DEPTH: usize = 32;
    pub const ID_BYTES: usize = 128;
    pub const COMMAND_BYTES: usize = 128;
    pub const PATH_BYTES: usize = 4096;
    pub const STRUCTURED_BYTES: usize = 65536;
    pub const UI_HINT_BYTES: usize = 131072;
    pub const ACTIVE_STREAM_BYTES: usize = 1048576;
    pub const ACTIVE_STREAMS_BYTES: usize = 4194304;
    pub const ACTIVE_STREAMS: usize = 8;
    pub const PROCESS_READ_BYTES: usize = 65536;
    pub const PROCESS_WRITE_BYTES: usize = 16384;
    pub const PAGE_ENTRIES: usize = 256;
    pub const PAGE_BYTES: usize = 12582912;
    pub const UNSENT_BYTES: usize = 33554432;
    pub const INFLIGHT_REQUESTS: usize = 64;
    pub const CATALOG_ENTRIES: usize = 1024;
    pub const REQUEST_RETENTION_MS: usize = 604800000;
    pub const DEFERRED_INTERACTION_TTL_MS: usize = 1800000;
    pub const DARWIN_SOCKET_PATH_BYTES: usize = 103;
    pub const LINUX_SOCKET_PATH_BYTES: usize = 107;
    pub const WINDOWS_PIPE_CHARACTERS: usize = 240;
    pub const STATUS_TEXT_BYTES: usize = 65536;
    pub const INSTRUCTIONS_BYTES: usize = 16384;
}
pub const MESSAGE_DISPLAY_ID: &str = "felan.message-display";
pub const MESSAGE_DISPLAY_KEY: &str = "felanMessage";
pub const PROTOCOL_VERSION: usize = 1;
pub mod publication_limits {
    pub const EVENTS_PER_BATCH: usize = 500;
    pub const BATCH_BYTES: usize = 4194304;
    pub const CHANGE_BYTES: usize = 1048576;
    pub const TEXT_CHUNK_BYTES: usize = 32768;
}
pub const PUBLISHED_CHANGE_TYPES: &[&str] = &[
    "message.completed",
    "tool.updated",
    "run.updated",
    "queue.updated",
    "interaction.requested",
    "interaction.resolved",
    "metadata.updated",
    "model.updated",
    "child.updated",
    "stream.completion_only",
];
pub mod published_task_text_bytes {
    pub const DESCRIPTION: usize = 16000;
    pub const ACCEPTANCE_CRITERIA: usize = 16000;
    pub const NOTES: usize = 32000;
    pub const RESULT: usize = 32000;
    pub const BLOCKED_REASON: usize = 8000;
}
pub const PUBLISHED_TOOL_OUTPUT_CHARACTERS: usize = 4096;
pub const REMOTE_FEATURES: &[&str] =
    &["sessions.create.instructions", "sessions.create.session-id"];
pub const ROW_SCHEMA_VERSION: usize = 1;
pub const UI_CAPABILITIES: &[&str] = &[
    "ui.status",
    "ui.progress",
    "ui.document",
    "ui.view",
    "ui.action",
    "native.events",
];
pub const UUID_V7_PATTERN: &str =
    "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-7[0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$";
#[derive(Debug, Clone, Copy)]
pub struct OperationDefinition {
    pub scope: &'static str,
    pub mutation: bool,
    pub storage: &'static str,
}
pub fn operation_definition(op: &str) -> Option<OperationDefinition> {
    let (scope, mutation, storage) = match op {
        "hello" => ("host", false, "connection"),
        "host.status" => ("host", false, "none"),
        "remote.status" => ("host", false, "none"),
        "remote.configure" => ("host", true, "connection"),
        "sessions.list" => ("host", false, "none"),
        "sessions.create" => ("host", true, "durable"),
        "attach" => ("session", true, "connection"),
        "detach" => ("session", true, "connection"),
        "close" => ("session", true, "durable"),
        "prompt" => ("session", true, "durable"),
        "steer" => ("session", true, "durable"),
        "follow_up" => ("session", true, "durable"),
        "cancel" => ("session", true, "durable"),
        "set_model" => ("session", true, "durable"),
        "set_thinking" => ("session", true, "durable"),
        "compact" => ("session", true, "durable"),
        "fork" => ("session", true, "durable"),
        "command.invoke" => ("session", true, "durable"),
        "interaction.answer" => ("either", true, "durable"),
        "session.rename" => ("session", true, "durable"),
        "ui.action" => ("session", true, "durable"),
        "session.remote" => ("session", true, "durable"),
        "session.tree" => ("session", false, "none"),
        "session.branch.select" => ("session", true, "durable"),
        "session.entry.label" => ("session", true, "durable"),
        "session.clone" => ("session", true, "durable"),
        "session.import" => ("host", true, "durable"),
        "session.export" => ("session", true, "durable"),
        "session.delete" => ("session", true, "durable"),
        "session.history" => ("session", false, "none"),
        "queue.update" => ("session", true, "durable"),
        "queue.clear" => ("session", true, "durable"),
        "shell.execute" => ("session", true, "durable"),
        "config.get" => ("either", false, "none"),
        "config.set" => ("either", true, "durable"),
        "session.reload" => ("session", true, "durable"),
        "host.setup.catalog" | "host.setup.status" => ("host", false, "none"),
        "host.setup.start" => ("host", true, "durable"),
        "host.setup.read" => ("host", false, "none"),
        "host.setup.answer" => ("host", true, "connection"),
        "host.setup.cancel" => ("host", true, "connection"),
        "host.open_interaction" => ("host", true, "durable"),
        "host.setup.open_link" => ("host", true, "durable"),
        "host.subscriptions" => ("host", false, "none"),
        "host.voice.models" | "host.voice.route" => ("host", false, "none"),
        "host.voice.connect" => ("host", true, "none"),
        "processes.list" => ("session", false, "none"),
        "processes.read" => ("session", false, "none"),
        "processes.write" => ("session", true, "durable"),
        "processes.stop" => ("session", true, "durable"),
        "host.stop" => ("host", true, "durable"),
        "executions.list" => ("session", false, "none"),
        "executions.read" => ("session", false, "none"),
        "executions.steer" => ("session", true, "durable"),
        "executions.cancel" => ("session", true, "durable"),
        "host.restart" => ("host", true, "durable"),
        "host.logs" => ("host", false, "none"),
        _ => return None,
    };
    Some(OperationDefinition {
        scope,
        mutation,
        storage,
    })
}
