use super::*;

macro_rules! def {
    ($name:ident, $base:expr $(, $field:ident = $value:expr)* $(,)?) => {
        static $name: LazyLock<Arc<Schema>> = LazyLock::new(|| {
            Arc::new(Schema { $($field: $value,)* ..$base })
        });
    };
}
macro_rules! field {
    (required) => {
        true
    };
    (optional) => {
        false
    };
}
macro_rules! object {
    ($($presence:ident $key:literal: $child:ident),* $(,)?) => {{
        let fields: &[(&str, bool, &Arc<Schema>)] = &[$(($key, field!($presence), &$child)),*];
        Schema {
            kind: "object".into(),
            properties: fields.iter().map(|(key, _, s)| ((*key).into(), Arc::clone(s))).collect(),
            required: fields.iter().filter(|(_, req, _)| *req).map(|(key, _, _)| (*key).into()).collect(),
            ..Schema::default()
        }
    }};
}
macro_rules! union {
    ($($child:ident),+ $(,)?) => {
        Schema { any_of: Some(vec![$(Arc::clone(&$child)),+]), ..Schema::default() }
    };
}
fn kind(t: &str) -> Schema {
    Schema {
        kind: t.into(),
        ..Schema::default()
    }
}

def!(
    VOICE_DISPLAY_TEXT,
    kind("string"),
    min_length = Some(1),
    max_length = Some(256),
    max_bytes = Some(256),
    pattern = DIAGNOSTIC_TEXT.pattern.clone()
);
def!(
    VOICE_MODEL,
    object! {
        required "provider": ID,
        required "id": ID,
        required "label": VOICE_DISPLAY_TEXT,
        required "login": VOICE_DISPLAY_TEXT,
        required "billing": VOICE_BILLING,
        required "available": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "reason": DIAGNOSTIC_TEXT,
        required "voices": VOICE_IDS,
        optional "defaultVoice": ID,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_BILLING,
    Schema::default(),
    choices = Some(vec![json!("plan"), json!("api")])
);
def!(
    VOICE_IDS,
    kind("array"),
    items = Some(Arc::clone(&ID)),
    max_items = Some(32)
);
def!(
    HOST_VOICE_MODELS,
    object! { required "models": VOICE_MODELS },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_MODELS,
    kind("array"),
    items = Some(Arc::clone(&VOICE_MODEL)),
    max_items = Some(32)
);
def!(
    VOICE_TOOL,
    object! {
        required "type": VOICE_TOOL_TYPE,
        required "name": VOICE_TOOL_NAME,
        required "description": VOICE_DESCRIPTION,
        required "parameters": VOICE_TOOL_PARAMETERS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_TOOL_TYPE,
    kind("string"),
    literal = Some(json!("function"))
);
def!(
    VOICE_TOOL_NAME,
    kind("string"),
    pattern = Some("^[A-Za-z0-9_-]{1,64}$".into())
);
def!(
    VOICE_DESCRIPTION,
    kind("string"),
    min_length = Some(0),
    max_length = Some(4096),
    max_bytes = Some(4096)
);
def!(
    VOICE_TOOL_PARAMETERS,
    kind("object"),
    additional_properties = Some(Extra::Schema(Arc::clone(&JSON_VALUE))),
    max_encoded_bytes = Some(limits::STRUCTURED_BYTES)
);
def!(
    VOICE_INITIAL_ITEM,
    object! {
        required "role": VOICE_ROLE,
        required "text": VOICE_INITIAL_TEXT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_ROLE,
    Schema::default(),
    choices = Some(vec![json!("user"), json!("assistant")])
);
def!(
    VOICE_INITIAL_TEXT,
    kind("string"),
    min_length = Some(1),
    max_length = Some(2048),
    max_bytes = Some(2048)
);
def!(
    VOICE_INITIAL_ITEMS,
    kind("array"),
    items = Some(Arc::clone(&VOICE_INITIAL_ITEM)),
    max_items = Some(48)
);
def!(
    HOST_VOICE_CONNECT_PARAMS,
    object! {
        required "provider": ID,
        required "model": ID,
        required "offer": VOICE_SDP,
        required "instructions": VOICE_ROUTER_TEXT,
        optional "voice": ID,
        optional "initialItems": VOICE_INITIAL_ITEMS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_SDP,
    kind("string"),
    min_length = Some(1),
    max_length = Some(65536),
    max_bytes = Some(65536)
);
def!(
    HOST_VOICE_CONNECT_RESULT,
    object! { required "answer": VOICE_SDP },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_ROUTER_TEXT,
    kind("string"),
    min_length = Some(0),
    max_length = Some(16384),
    max_bytes = Some(16384)
);
def!(
    VOICE_CALL_ID,
    kind("string"),
    min_length = Some(1),
    max_length = Some(256),
    max_bytes = Some(256),
    pattern = Some("^[^\\s\u{0000}-\u{001f}\u{007f}-\u{009f}]+$".into())
);
def!(
    VOICE_MESSAGE_TYPE,
    kind("string"),
    literal = Some(json!("message"))
);
def!(
    VOICE_CALL_TYPE,
    kind("string"),
    literal = Some(json!("function_call"))
);
def!(
    VOICE_OUTPUT_TYPE,
    kind("string"),
    literal = Some(json!("function_call_output"))
);
def!(
    VOICE_ROUTER_MESSAGE,
    object! {
        required "type": VOICE_MESSAGE_TYPE,
        required "text": VOICE_ROUTER_TEXT,
        required "role": VOICE_ROLE,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_ROUTER_CALL,
    object! {
        required "type": VOICE_CALL_TYPE,
        required "callId": VOICE_CALL_ID,
        required "name": VOICE_TOOL_NAME,
        required "arguments": VOICE_ROUTER_TEXT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_ROUTER_OUTPUT,
    object! {
        required "type": VOICE_OUTPUT_TYPE,
        required "callId": VOICE_CALL_ID,
        required "output": VOICE_ROUTER_TEXT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_ROUTER_ITEM,
    union![VOICE_ROUTER_MESSAGE, VOICE_ROUTER_CALL, VOICE_ROUTER_OUTPUT]
);
def!(
    HOST_VOICE_ROUTE_PARAMS,
    object! {
        required "provider": ID,
        required "instructions": VOICE_ROUTE_INSTRUCTIONS,
        required "tools": VOICE_TOOLS,
        required "input": VOICE_ROUTER_INPUT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_ROUTE_INSTRUCTIONS,
    kind("string"),
    min_length = Some(0),
    max_length = Some(32768),
    max_bytes = Some(32768)
);
def!(
    VOICE_TOOLS,
    kind("array"),
    items = Some(Arc::clone(&VOICE_TOOL)),
    max_items = Some(32)
);
def!(
    VOICE_ROUTER_INPUT,
    kind("array"),
    items = Some(Arc::clone(&VOICE_ROUTER_ITEM)),
    min_items = Some(1),
    max_items = Some(64)
);
def!(
    VOICE_ROUTER_RESULT_MESSAGE,
    object! {
        required "type": VOICE_MESSAGE_TYPE,
        required "text": VOICE_ROUTER_TEXT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_ROUTER_RESULT_ITEM,
    union![VOICE_ROUTER_RESULT_MESSAGE, VOICE_ROUTER_CALL]
);
def!(
    VOICE_ROUTER_RESULT_ITEMS,
    kind("array"),
    items = Some(Arc::clone(&VOICE_ROUTER_RESULT_ITEM)),
    max_items = Some(16)
);
def!(
    HOST_VOICE_ROUTE_RESULT,
    object! { required "output": VOICE_ROUTER_RESULT_ITEMS },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_CONFIG,
    object! {
        optional "model": VOICE_MODEL_REFERENCE,
        optional "voice": ID,
        optional "key": VOICE_KEY,
        optional "updates": VOICE_UPDATES,
        optional "language": VOICE_LANGUAGE,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    VOICE_MODEL_REFERENCE,
    kind("string"),
    min_length = Some(3),
    max_length = Some(257),
    max_bytes = Some(257),
    pattern = Some("^[^/\\s\u{0000}-\u{001f}\u{007f}-\u{009f}]+/[^/\\s\u{0000}-\u{001f}\u{007f}-\u{009f}]+(?:/[^/\\s\u{0000}-\u{001f}\u{007f}-\u{009f}]+)*$".into())
);
def!(
    VOICE_KEY,
    kind("string"),
    min_length = Some(0),
    max_length = Some(32),
    max_bytes = Some(32)
);
def!(
    VOICE_UPDATES,
    Schema::default(),
    choices = Some(vec![json!("immediate"), json!("after-you-speak")])
);
def!(
    VOICE_LANGUAGE,
    Schema::default(),
    choices = Some(
        crate::VoiceLanguage::ALL
            .iter()
            .map(|language| json!(language.as_str()))
            .collect()
    )
);
def!(
    CLIENT_ENVELOPE_HOST_VOICE_MODELS,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_HOST_VOICE_MODELS_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_VOICE_CONNECT,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_HOST_VOICE_CONNECT_OP,
        required "params": HOST_VOICE_CONNECT_PARAMS,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_VOICE_ROUTE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_HOST_VOICE_ROUTE_OP,
        required "params": HOST_VOICE_ROUTE_PARAMS,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_VOICE_MODELS_OP,
    kind("string"),
    literal = Some(json!("host.voice.models"))
);
def!(
    CLIENT_ENVELOPE_HOST_VOICE_CONNECT_OP,
    kind("string"),
    literal = Some(json!("host.voice.connect"))
);
def!(
    CLIENT_ENVELOPE_HOST_VOICE_ROUTE_OP,
    kind("string"),
    literal = Some(json!("host.voice.route"))
);

def!(
    ID,
    kind("string"),
    min_length = Some(1),
    max_length = Some(128),
    max_bytes = Some(128)
);
def!(
    COUNTER,
    kind("integer"),
    minimum = Some(0_f64),
    maximum = Some(9007199254740991_f64)
);
def!(JSON_VALUE, Schema::default(), json_value = true);
def!(
    ABSOLUTE_PATH,
    kind("string"),
    min_length = Some(1),
    max_length = Some(4096),
    pattern = Some("^(?:/|[a-zA-Z]:[\\\\/]|\\\\\\\\)[^\u{0000}]*$".into()),
    max_bytes = Some(4096),
);
def!(
    DIAGNOSTIC_TEXT,
    kind("string"),
    min_length = Some(0),
    max_length = Some(4096),
    max_bytes = Some(4096),
    pattern = Some("^[^\u{0000}-\u{001f}\u{007f}-\u{009f}]*$".into()),
);
def!(
    PROMPT,
    object! {
        required "text": PROMPT_TEXT,
        optional "attachments": PROMPT_ATTACHMENTS,
    }
);
def!(
    SESSION_SNAPSHOT,
    object! {
        required "session": ID,
        required "root": ID,
        optional "parent": ID,
        required "revision": COUNTER,
        required "cwd": ABSOLUTE_PATH,
        required "title": PROMPT_TEXT,
        required "state": SESSION_SNAPSHOT_STATE,
        required "residency": SESSION_SNAPSHOT_RESIDENCY,
        required "branch": ID,
        required "history": HISTORY_PAGE,
        required "model": MODEL,
        required "thinking": THINKING,
        required "queue": SESSION_SNAPSHOT_QUEUE,
        required "run": RUN,
        required "catalog": CATALOG,
        required "policy": POLICY,
        required "interactions": SESSION_SNAPSHOT_INTERACTIONS,
        required "children": SESSION_SNAPSHOT_CHILDREN,
        required "processes": SESSION_SNAPSHOT_PROCESSES,
        required "tools": SESSION_SNAPSHOT_TOOLS,
        required "presentation": SESSION_SNAPSHOT_PRESENTATION,
        required "activeStreams": SESSION_SNAPSHOT_ACTIVE_STREAMS,
        required "completionOnlyStreams": SESSION_SNAPSHOT_COMPLETION_ONLY_STREAMS,
        optional "cursor": CURSOR,
        optional "executionsGeneration": SESSION_SNAPSHOT_EXECUTIONS_GENERATION,
    }
);
def!(
    MODEL,
    object! {
        required "provider": ID,
        required "id": ID,
    }
);
def!(
    ACTIVE_MESSAGE_DISPLAY,
    object! {
        required "message": ID,
        required "display": ASSISTANT_DISPLAY,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    ACTIVE_STREAM,
    object! {
        required "message": ID,
        required "id": ID,
        required "kind": ACTIVE_STREAM_KIND,
        required "text": ACTIVE_STREAM_TEXT,
        required "offset": COUNTER,
    }
);
def!(
    ASSISTANT_DISPLAY,
    object! {
        required "kind": ASSISTANT_DISPLAY_KIND,
        required "timestamp": COUNTER,
        required "api": AUTOMATION_SOURCE,
        required "provider": AUTOMATION_SOURCE,
        required "model": AUTOMATION_SOURCE,
        required "stopReason": STOP_REASON,
        optional "errorMessage": PROMPT_TEXT,
        required "usage": ASSISTANT_DISPLAY_USAGE,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    AUTOMATION_SOURCE,
    kind("string"),
    min_length = Some(1),
    max_length = Some(256),
    max_bytes = Some(256)
);
def!(
    BASE64,
    kind("string"),
    pattern = Some("^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$".into())
);
def!(
    BOOTSTRAP_HELLO,
    object! {
        required "v": BOOTSTRAP_HELLO_V,
        required "id": ID,
        required "op": BOOTSTRAP_HELLO_OP,
        required "params": BOOTSTRAP_HELLO_PARAMS,
    }
);
def!(
    CATALOG,
    object! {
        required "tools": CATALOG_TOOLS,
        required "commands": CATALOG_COMMANDS,
        required "models": CATALOG_MODELS,
        optional "cursor": CURSOR,
    }
);
def!(
    CHANNEL_PROVIDER,
    kind("string"),
    min_length = Some(1),
    max_length = Some(64),
    pattern = Some("^[a-z][a-z0-9_-]*$".into()),
    max_bytes = Some(64),
);
def!(
    CHILD,
    object! {
        required "session": ID,
        required "parent": ID,
        required "root": ID,
        required "title": PROMPT_TEXT,
        required "run": RUN,
        required "state": SESSION_SNAPSHOT_STATE,
    }
);
def!(
    CLIENT_ENVELOPE,
    union![
        CLIENT_ENVELOPE_HELLO,
        CLIENT_ENVELOPE_HOST_STATUS,
        CLIENT_ENVELOPE_REMOTE_STATUS,
        CLIENT_ENVELOPE_REMOTE_CONFIGURE,
        CLIENT_ENVELOPE_SESSIONS_LIST,
        CLIENT_ENVELOPE_SESSIONS_CREATE,
        CLIENT_ENVELOPE_ATTACH,
        CLIENT_ENVELOPE_DETACH,
        CLIENT_ENVELOPE_CLOSE,
        CLIENT_ENVELOPE_PROMPT,
        CLIENT_ENVELOPE_STEER,
        CLIENT_ENVELOPE_FOLLOW_UP,
        CLIENT_ENVELOPE_CANCEL,
        CLIENT_ENVELOPE_SET_MODEL,
        CLIENT_ENVELOPE_SET_THINKING,
        CLIENT_ENVELOPE_COMPACT,
        CLIENT_ENVELOPE_FORK,
        CLIENT_ENVELOPE_COMMAND_INVOKE,
        CLIENT_ENVELOPE_INTERACTION_ANSWER,
        CLIENT_ENVELOPE_UI_ACTION,
        CLIENT_ENVELOPE_SESSION_REMOTE,
        CLIENT_ENVELOPE_SESSION_RENAME,
        CLIENT_ENVELOPE_SESSION_TREE,
        CLIENT_ENVELOPE_SESSION_BRANCH_SELECT,
        CLIENT_ENVELOPE_SESSION_ENTRY_LABEL,
        CLIENT_ENVELOPE_SESSION_CLONE,
        CLIENT_ENVELOPE_SESSION_IMPORT,
        CLIENT_ENVELOPE_SESSION_EXPORT,
        CLIENT_ENVELOPE_SESSION_DELETE,
        CLIENT_ENVELOPE_SESSION_HISTORY,
        CLIENT_ENVELOPE_QUEUE_UPDATE,
        CLIENT_ENVELOPE_QUEUE_CLEAR,
        CLIENT_ENVELOPE_SHELL_EXECUTE,
        CLIENT_ENVELOPE_CONFIG_GET,
        CLIENT_ENVELOPE_CONFIG_SET,
        CLIENT_ENVELOPE_HOST_SETUP_CATALOG,
        CLIENT_ENVELOPE_HOST_SETUP_STATUS,
        CLIENT_ENVELOPE_HOST_SETUP_START,
        CLIENT_ENVELOPE_HOST_SETUP_READ,
        CLIENT_ENVELOPE_HOST_SETUP_ANSWER,
        CLIENT_ENVELOPE_HOST_SETUP_CANCEL,
        CLIENT_ENVELOPE_HOST_SETUP_OPEN_LINK,
        CLIENT_ENVELOPE_HOST_OPEN_INTERACTION,
        CLIENT_ENVELOPE_HOST_SUBSCRIPTIONS,
        CLIENT_ENVELOPE_HOST_VOICE_MODELS,
        CLIENT_ENVELOPE_HOST_VOICE_CONNECT,
        CLIENT_ENVELOPE_HOST_VOICE_ROUTE,
        CLIENT_ENVELOPE_SESSION_RELOAD,
        CLIENT_ENVELOPE_PROCESSES_LIST,
        CLIENT_ENVELOPE_PROCESSES_READ,
        CLIENT_ENVELOPE_PROCESSES_WRITE,
        CLIENT_ENVELOPE_PROCESSES_STOP,
        CLIENT_ENVELOPE_EXECUTIONS_LIST,
        CLIENT_ENVELOPE_EXECUTIONS_READ,
        CLIENT_ENVELOPE_EXECUTIONS_STEER,
        CLIENT_ENVELOPE_EXECUTIONS_CANCEL,
        CLIENT_ENVELOPE_HOST_STOP,
        CLIENT_ENVELOPE_HOST_RESTART,
        CLIENT_ENVELOPE_HOST_LOGS,
    ]
);
def!(
    CLIENT_KIND,
    Schema::default(),
    choices = Some(vec![json!("tui"), json!("acp"), json!("headless")])
);
def!(
    COMMAND_CATALOG_ENTRY,
    object! {
        required "name": ID,
        required "description": PROMPT_TEXT,
        required "source": ID,
        required "kind": COMMAND_CATALOG_ENTRY_KIND,
        optional "scope": COMMAND_CATALOG_ENTRY_SCOPE,
    }
);
def!(
    COMPLETION_ONLY_STREAM,
    object! {
        required "message": ID,
        required "id": ID,
        required "kind": ACTIVE_STREAM_KIND,
        required "reason": COMPLETION_ONLY_STREAM_REASON,
    }
);
def!(
    CONFIG_SCOPE,
    Schema::default(),
    choices = Some(vec![json!("session"), json!("project"), json!("global")])
);
def!(
    CONFIG_VALUES,
    object! {
        optional "extensionConfig": CONFIG_VALUES_EXTENSION_CONFIG,
        optional "codemode": CONFIG_VALUES_CODEMODE,
        optional "imageAutoResize": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "blockImages": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "autoCompact": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "skillCommands": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "steeringMode": CONFIG_VALUES_STEERING_MODE,
        optional "followUpMode": CONFIG_VALUES_STEERING_MODE,
        optional "transport": CONFIG_VALUES_TRANSPORT,
        optional "cacheWarming": CONFIG_VALUES_CACHE_WARMING,
        optional "httpIdleTimeoutMs": CONFIG_VALUES_HTTP_IDLE_TIMEOUT_MS,
        optional "modelThinkingLevels": CONFIG_VALUES_MODEL_THINKING_LEVELS,
        optional "scopedModels": CONFIG_VALUES_SCOPED_MODELS,
        optional "defaultModel": ID,
        optional "defaultThinking": THINKING,
        optional "classifierModel": ID,
        optional "voice": VOICE_CONFIG,
        optional "builtinExtensions": CONFIG_VALUES_BUILTIN_EXTENSIONS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    CONTENT,
    union![
        CONTENT_TEXT,
        CONTENT_THINKING,
        PROMPT_ATTACHMENT,
        CONTENT_TOOL_CALL,
        CONTENT_TOOL_RESULT,
    ]
);
def!(
    CONTROL_REQUEST,
    union![CONTROL_REQUEST_HOST_STATUS, CONTROL_REQUEST_1,]
);
def!(
    CONTROL_RESPONSE,
    object! {
        required "control": CONTROL_RESPONSE_CONTROL,
        required "re": ID,
        required "daemonVersion": ID,
        required "supportedProtocol": BOOTSTRAP_HELLO_V,
        required "identity": DAEMON_IDENTITY,
        required "state": CONTROL_RESPONSE_STATE,
        optional "blocked": HOST_BLOCKED,
        optional "held": HOST_HELD,
        optional "stopModes": CONTROL_RESPONSE_STOP_MODES,
        optional "holdsRuns": CONTROL_RESPONSE_HOLDS_RUNS,
        required "outcome": CONTROL_RESPONSE_OUTCOME,
        optional "error": PROTOCOL_ERROR,
    }
);
def!(
    CURSOR,
    kind("string"),
    min_length = Some(1),
    max_length = Some(4096),
    max_bytes = Some(4096)
);
def!(
    DAEMON_IDENTITY,
    object! {
        required "namespaceId": ID,
        required "instanceId": ID,
        required "agentDir": ABSOLUTE_PATH,
        required "rootSet": DAEMON_IDENTITY_ROOT_SET,
    }
);
def!(
    DAEMON_TARGET,
    union![DAEMON_TARGET_PRODUCTION, DAEMON_TARGET_ISOLATED,]
);
def!(
    EXECUTION,
    object! {
        required "id": ID,
        optional "parent": ID,
        optional "label": EXECUTION_LABEL,
        optional "description": EXECUTION_DESCRIPTION,
        optional "completionPending": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "createdAt": EXECUTION_CREATED_AT,
        optional "startedAt": EXECUTION_CREATED_AT,
        optional "completedAt": EXECUTION_CREATED_AT,
        optional "session": EXECUTION_SESSION,
        required "state": EXECUTION_STATE,
        optional "model": MODEL,
        optional "result": EXECUTION_RESULT,
        optional "usage": EXECUTION_USAGE,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    EXECUTIONS_PAGE,
    object! {
        required "items": EXECUTIONS_PAGE_ITEMS,
        optional "nextCursor": CURSOR,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    EXTENSION_SETTINGS,
    kind("array"),
    items = Some(Arc::clone(&EXTENSION_SETTINGS_ITEMS))
);
def!(
    HELLO_RESULT,
    object! {
        required "attachmentId": ID,
        required "principal": ID,
        required "daemonVersion": ID,
        required "protocol": CONTROL_RESPONSE_CONTROL,
        required "identity": DAEMON_IDENTITY,
        optional "composition": HOST_COMPOSITION,
        required "operations": CONFIG_VALUES_SCOPED_MODELS,
        required "interactionKinds": HELLO_RESULT_INTERACTION_KINDS,
        optional "capabilities": HELLO_RESULT_CAPABILITIES,
    }
);
def!(
    HISTORY_PAGE,
    object! {
        required "revision": COUNTER,
        required "branch": ID,
        required "entries": HISTORY_PAGE_ENTRIES,
        optional "cursor": CURSOR,
    }
);
def!(
    HOST_BLOCKED,
    object! {
        required "recoverable": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "since": COUNTER,
        required "message": DIAGNOSTIC_TEXT,
        optional "step": ID,
        optional "session": ID,
        optional "pid": HOST_BLOCKED_PID,
    }
);
def!(
    HOST_CAPABILITIES,
    object! {
        required "operations": HOST_CAPABILITIES_OPERATIONS,
        required "interactionKinds": HOST_CAPABILITIES_INTERACTION_KINDS,
        optional "features": HOST_CAPABILITIES_FEATURES,
    }
);
def!(
    HOST_COMPOSITION,
    object! {
        required "managerPackage": AUTOMATION_SOURCE,
        required "managerVersion": ID,
        required "providerDigest": HOST_COMPOSITION_PROVIDER_DIGEST,
        required "configDigest": HOST_COMPOSITION_PROVIDER_DIGEST,
        optional "restartRequired": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    }
);
def!(
    HOST_HELD,
    object! {
        required "action": HOST_HELD_ACTION,
        required "since": COUNTER,
        required "until": COUNTER,
        optional "runs": COUNTER,
    }
);
def!(
    HOST_MODE,
    Schema::default(),
    choices = Some(vec![json!("drain"), json!("force"), json!("hold")])
);
def!(
    HOST_PAIRING_ERROR,
    object! {
        required "code": HOST_PAIRING_ERROR_CODE,
        required "message": DIAGNOSTIC_TEXT,
        optional "supported": HOST_PAIRING_ERROR_SUPPORTED,
    }
);
def!(
    HOST_PAIRING_POLL_REQUEST,
    object! {
        required "deviceCode": HOST_PAIRING_POLL_REQUEST_DEVICE_CODE,
    }
);
def!(
    HOST_PAIRING_POLL_RESPONSE,
    object! {
        required "credential": HOST_PAIRING_POLL_RESPONSE_CREDENTIAL,
        required "host": HOST_PAIRING_POLL_RESPONSE_HOST,
    }
);
def!(
    HOST_PAIRING_START_REQUEST,
    object! {
        required "installId": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "name": ID,
        required "daemonVersion": ID,
        required "protocol": CONTROL_RESPONSE_CONTROL,
        required "rowSchemaVersion": COUNTER,
    }
);
def!(
    HOST_PAIRING_START_RESPONSE,
    object! {
        required "deviceCode": HOST_PAIRING_POLL_REQUEST_DEVICE_CODE,
        required "userCode": HOST_PAIRING_START_RESPONSE_USER_CODE,
        required "verificationUri": HOST_PAIRING_START_RESPONSE_VERIFICATION_URI,
        required "verificationUriComplete": HOST_PAIRING_START_RESPONSE_VERIFICATION_URI,
        required "interval": HOST_PAIRING_START_RESPONSE_INTERVAL,
        required "expiresAt": COUNTER,
    }
);
def!(
    HOST_PROJECT,
    object! {
        required "id": ID,
        required "name": AUTOMATION_SOURCE,
        required "path": CURSOR,
    }
);
def!(
    HOST_REGISTRATION,
    object! {
        required "name": ID,
        required "daemonVersion": ID,
        required "rowSchemaVersion": COUNTER,
        required "capabilities": HOST_CAPABILITIES,
        required "projects": HOST_REGISTRATION_PROJECTS,
    }
);
def!(
    HOST_STATUS,
    object! {
        required "state": CONTROL_RESPONSE_STATE,
        required "identity": DAEMON_IDENTITY,
        required "daemonVersion": ID,
        required "protocol": CONTROL_RESPONSE_CONTROL,
        optional "composition": HOST_COMPOSITION,
        optional "blocked": HOST_BLOCKED,
        optional "held": HOST_HELD,
        optional "stopModes": CONTROL_RESPONSE_STOP_MODES,
        optional "holdsRuns": CONTROL_RESPONSE_HOLDS_RUNS,
        required "active": HOST_STATUS_ACTIVE,
        required "setupNeeds": HOST_STATUS_SETUP_NEEDS,
    }
);
def!(
    HOST_SUBSCRIPTIONS,
    object! {
        required "subscriptions": HOST_SUBSCRIPTIONS_SUBSCRIPTIONS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    HOST_TOKEN_CLAIMS,
    object! {
        required "iss": HOST_PAIRING_START_RESPONSE_VERIFICATION_URI,
        required "aud": HOST_TOKEN_CLAIMS_AUD,
        required "role": HOST_TOKEN_CLAIMS_AUD,
        required "sub": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "iat": COUNTER,
        required "exp": COUNTER,
        required "felan": HOST_TOKEN_CLAIMS_FELAN,
    }
);
def!(
    HOST_TOKEN_ERROR,
    object! {
        required "code": ID,
        required "message": DIAGNOSTIC_TEXT,
        optional "supported": HOST_PAIRING_ERROR_SUPPORTED,
    }
);
def!(
    HOST_TOKEN_RESPONSE,
    object! {
        required "token": UI_FALLBACK,
        required "expiresAt": COUNTER,
        required "refreshAt": COUNTER,
        required "host": HOST_TOKEN_RESPONSE_HOST,
        required "supabase": HOST_TOKEN_RESPONSE_SUPABASE,
    }
);
def!(
    INTERACTION_ANSWER,
    union![
        INTERACTION_ANSWER_SELECT,
        INTERACTION_ANSWER_CONFIRM,
        INTERACTION_ANSWER_INPUT,
        INTERACTION_ANSWER_EDITOR,
        INTERACTION_ANSWER_TOOL_APPROVAL,
        INTERACTION_ANSWER_DEPENDENCY,
        UI_FORM_ANSWER,
    ]
);
def!(
    INTERACTION_AUTHORITY,
    Schema::default(),
    choices = Some(vec![json!("owner"), json!("local-console")])
);
def!(
    INTERACTION_CANCELLATION,
    object! {
        required "cancelled": CONTROL_RESPONSE_HOLDS_RUNS,
        required "reason": INTERACTION_CANCELLATION_REASON,
    }
);
def!(
    INTERACTION_KIND,
    Schema::default(),
    choices = Some(vec![
        json!("select"),
        json!("confirm"),
        json!("input"),
        json!("editor"),
        json!("tool_approval"),
        json!("dependency"),
        json!("form")
    ]),
);
def!(
    INTERACTION_NOTIFICATION,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "interaction": INTERACTION,
    }
);
def!(
    INTERACTION_REQUEST,
    union![
        INTERACTION_REQUEST_SELECT,
        INTERACTION_REQUEST_CONFIRM,
        INTERACTION_REQUEST_INPUT,
        INTERACTION_REQUEST_EDITOR,
        INTERACTION_REQUEST_TOOL_APPROVAL,
        INTERACTION_REQUEST_DEPENDENCY,
        UI_FORM_REQUEST,
    ]
);
def!(
    INTERACTION,
    union![
        INTERACTION_WAITING,
        INTERACTION_DEFERRED,
        INTERACTION_ANSWERED,
        INTERACTION_3,
    ]
);
def!(
    KNOWN_SESSION_CHANGE,
    union![
        KNOWN_SESSION_CHANGE_MESSAGE_COMPLETED,
        KNOWN_SESSION_CHANGE_TOOL_UPDATED,
        KNOWN_SESSION_CHANGE_RUN_UPDATED,
        KNOWN_SESSION_CHANGE_QUEUE_UPDATED,
        KNOWN_SESSION_CHANGE_INTERACTION_REQUESTED,
        KNOWN_SESSION_CHANGE_INTERACTION_RESOLVED,
        KNOWN_SESSION_CHANGE_METADATA_UPDATED,
        KNOWN_SESSION_CHANGE_MODEL_UPDATED,
        KNOWN_SESSION_CHANGE_BRANCH_UPDATED,
        KNOWN_SESSION_CHANGE_POLICY_UPDATED,
        KNOWN_SESSION_CHANGE_CHILD_UPDATED,
        KNOWN_SESSION_CHANGE_EXECUTIONS_CHANGED,
        KNOWN_SESSION_CHANGE_PROCESS_UPDATED,
        KNOWN_SESSION_CHANGE_TASKS_UPDATED,
        KNOWN_SESSION_CHANGE_PRESENTATION_UPDATED,
        KNOWN_SESSION_CHANGE_PRESENTATION_REMOVED,
        KNOWN_SESSION_CHANGE_CATALOG_UPDATED,
        KNOWN_SESSION_CHANGE_STREAM_COMPLETION_ONLY,
    ]
);
def!(MESSAGE_DISPLAY, union![ASSISTANT_DISPLAY, TOOL_DISPLAY,]);
def!(
    MESSAGE,
    object! {
        required "id": ID,
        required "entryId": ID,
        optional "parentEntryId": ID,
        required "role": MESSAGE_ROLE,
        required "content": MESSAGE_CONTENT,
        required "timestamp": COUNTER,
        optional "customType": ID,
        optional "details": JSON_VALUE,
        optional "origin": ORIGIN,
    }
);
def!(
    ORIGIN,
    union![ORIGIN_0, ORIGIN_AUTOMATION, ORIGIN_WEB, ORIGIN_CHANNEL,]
);
def!(
    PAGE_REQUEST,
    object! {
        optional "cursor": CURSOR,
        optional "limit": PAGE_REQUEST_LIMIT,
    }
);
def!(
    PATH,
    kind("string"),
    min_length = Some(1),
    max_length = Some(4096),
    pattern = Some("^[^\u{0000}]+$".into()),
    max_bytes = Some(4096),
);
def!(
    POLICY,
    object! {
        required "effective": POLICY_EFFECTIVE,
        required "generation": COUNTER,
    }
);
def!(
    PRESENTATION_EVENT,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "session": ID,
        required "presentationEvent": PRESENTATION_EVENT_PRESENTATION_EVENT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    PRESENTATION,
    union![
        PRESENTATION_NOTIFICATION,
        PRESENTATION_TITLE,
        PRESENTATION_WIDGET,
        PRESENTATION_MESSAGE_DISPLAY,
        UI_PRESENTATION,
    ]
);
def!(
    PROCESS_PAGE,
    object! {
        required "entries": SESSION_SNAPSHOT_PROCESSES,
        optional "cursor": CURSOR,
    }
);
def!(
    PROCESS,
    object! {
        required "id": ID,
        required "session": ID,
        required "root": ID,
        required "kind": PROCESS_KIND,
        required "state": PROCESS_STATE,
        required "command": PROMPT_TEXT,
        required "startedAt": COUNTER,
        optional "exitCode": PROCESS_EXIT_CODE,
        required "controllable": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "outputOffset": COUNTER,
    }
);
def!(
    PROMPT_ATTACHMENT,
    union![
        PROMPT_ATTACHMENT_TEXT,
        PROMPT_ATTACHMENT_IMAGE,
        PROMPT_ATTACHMENT_RESOURCE_LINK,
    ]
);
def!(
    PROTOCOL_ERROR,
    object! {
        required "code": ID,
        required "message": DIAGNOSTIC_TEXT,
        required "retryable": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    }
);
def!(
    PUBLISHED_EVENT,
    object! {
        required "schemaVersion": CONTROL_RESPONSE_CONTROL,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "seq": BOOTSTRAP_HELLO_V,
        required "rev": BOOTSTRAP_HELLO_V,
        required "change": KNOWN_SESSION_CHANGE,
        required "occurredAt": COUNTER,
    }
);
def!(
    PUBLISHED_PROCESS,
    object! {
        required "id": ID,
        required "command": PUBLISHED_PROCESS_COMMAND,
        required "kind": PROCESS_KIND,
        required "state": PROCESS_STATE,
        required "startedAt": COUNTER,
        optional "exitCode": PROCESS_EXIT_CODE,
    }
);
def!(
    PUBLISHED_SESSION,
    object! {
        required "schemaVersion": CONTROL_RESPONSE_CONTROL,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        optional "parent": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "directory": EXECUTION_LABEL,
        required "shared": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "title": PUBLISHED_PROCESS_COMMAND,
        required "state": SESSION_SNAPSHOT_STATE,
        required "runState": PUBLISHED_SESSION_RUN_STATE,
        optional "lastActivity": COUNTER,
        optional "skills": PUBLISHED_SESSION_SKILLS,
        optional "processes": PUBLISHED_SESSION_PROCESSES,
        optional "tasks": PUBLISHED_SESSION_TASKS,
    }
);
def!(
    PUBLISHED_SKILL,
    object! {
        required "name": ID,
        required "description": PUBLISHED_PROCESS_COMMAND,
        required "path": PUBLISHED_SKILL_PATH,
        required "scope": PUBLISHED_SKILL_SCOPE,
    }
);
def!(
    PUBLISHED_TASK_DETAIL,
    object! {
        required "id": ID,
        optional "description": PUBLISHED_TASK_DETAIL_DESCRIPTION,
        optional "acceptanceCriteria": PUBLISHED_TASK_DETAIL_DESCRIPTION,
        optional "notes": PUBLISHED_TASK_DETAIL_NOTES,
        optional "result": PUBLISHED_TASK_DETAIL_NOTES,
        optional "blockedReason": PUBLISHED_TASK_DETAIL_BLOCKED_REASON,
    }
);
def!(
    PUBLISHED_TASK_DETAILS,
    object! {
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "tasks": PUBLISHED_TASK_DETAILS_TASKS,
    }
);
def!(
    PUBLISHED_TASK,
    object! {
        required "id": ID,
        required "title": PUBLISHED_TASK_TITLE,
        required "status": PUBLISHED_TASK_STATUS,
        required "blockedBy": PUBLISHED_TASK_BLOCKED_BY,
        optional "priority": PUBLISHED_TASK_PRIORITY,
        optional "ownerSessionId": ID,
        optional "createdAt": COUNTER,
        optional "updatedAt": COUNTER,
        optional "claimedAt": COUNTER,
        optional "completedAt": COUNTER,
    }
);
def!(
    QUEUE_ITEM,
    object! {
        required "id": ID,
        required "kind": QUEUE_ITEM_KIND,
        required "prompt": PROMPT,
        required "origin": ORIGIN,
    }
);
def!(
    REALTIME_NOTIFICATION,
    union![
        REALTIME_NOTIFICATION_COMMAND,
        REALTIME_NOTIFICATION_EVENTS,
        REALTIME_NOTIFICATION_OUTCOME,
    ]
);
def!(
    REMOTE_COMMAND_OUTCOME,
    union![RESPONSE, REMOTE_COMMAND_OUTCOME_EXPIRED,]
);
def!(
    REMOTE_COMMAND_ROW,
    object! {
        required "id": REMOTE_COMMAND_ROW_ID,
        required "host": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        optional "requester": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "command": REMOTE_COMMAND,
        required "createdAt": COUNTER,
        required "expiresAt": COUNTER,
        optional "channel": REMOTE_COMMAND_ROW_CHANNEL,
        optional "automation": REMOTE_COMMAND_ROW_AUTOMATION,
    }
);
def!(
    REMOTE_COMMAND,
    union![
        REMOTE_COMMAND_SESSIONS_CREATE,
        REMOTE_COMMAND_PROMPT,
        REMOTE_COMMAND_STEER,
        REMOTE_COMMAND_FOLLOW_UP,
        REMOTE_COMMAND_COMMAND_INVOKE,
        REMOTE_COMMAND_CANCEL,
        REMOTE_COMMAND_INTERACTION_ANSWER,
        REMOTE_COMMAND_SET_MODEL,
        REMOTE_COMMAND_SET_THINKING,
        REMOTE_COMMAND_COMPACT,
    ]
);
def!(
    REMOTE_CONFIGURE_PARAMS,
    union![
        REMOTE_CONFIGURE_PARAMS_LOGIN,
        REMOTE_CONFIGURE_PARAMS_LOGOUT,
        REMOTE_CONFIGURE_PARAMS_CANCEL_PAIRING,
        REMOTE_CONFIGURE_PARAMS_SHARE,
        REMOTE_CONFIGURE_PARAMS_OPEN_PROJECT,
        REMOTE_CONFIGURE_PARAMS_CLOSE_PROJECT,
    ]
);
def!(
    REMOTE_OPERATION,
    Schema::default(),
    choices = Some(vec![
        json!("sessions.create"),
        json!("prompt"),
        json!("steer"),
        json!("follow_up"),
        json!("command.invoke"),
        json!("cancel"),
        json!("interaction.answer"),
        json!("set_model"),
        json!("set_thinking"),
        json!("compact")
    ]),
);
def!(
    REMOTE_STATUS,
    object! {
        required "configured": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "share": REMOTE_STATUS_SHARE,
        required "state": REMOTE_STATUS_STATE,
        optional "reason": REMOTE_STATUS_REASON,
        optional "message": DIAGNOSTIC_TEXT,
        optional "pairing": REMOTE_STATUS_PAIRING,
        optional "host": REMOTE_STATUS_HOST,
        required "apiUrl": REMOTE_STATUS_API_URL,
        required "projects": REMOTE_STATUS_PROJECTS,
        required "pending": COUNTER,
        required "sessions": COUNTER,
        optional "supported": HOST_PAIRING_ERROR_SUPPORTED,
    }
);
def!(RESPONSE, union![RESPONSE_ACCEPTED, REJECTED_RESPONSE,]);
def!(
    RUN,
    object! {
        required "state": PUBLISHED_SESSION_RUN_STATE,
        optional "id": ID,
        optional "turnId": ID,
        optional "origin": ORIGIN,
    }
);
def!(
    SERVER_ENVELOPE,
    union![
        RESPONSE,
        SESSION_EVENT,
        TEXT_STREAM_EVENT,
        INTERACTION_NOTIFICATION,
        PRESENTATION_EVENT,
    ]
);
def!(
    SESSION_CHANGE,
    union![KNOWN_SESSION_CHANGE, UNKNOWN_SESSION_CHANGE,]
);
def!(
    SESSION_COMMAND,
    union![
        SESSION_COMMAND_ATTACH,
        SESSION_COMMAND_DETACH,
        SESSION_COMMAND_CLOSE,
        SESSION_COMMAND_PROMPT,
        SESSION_COMMAND_STEER,
        SESSION_COMMAND_FOLLOW_UP,
        SESSION_COMMAND_CANCEL,
        SESSION_COMMAND_SET_MODEL,
        SESSION_COMMAND_SET_THINKING,
        SESSION_COMMAND_COMPACT,
        SESSION_COMMAND_FORK,
        SESSION_COMMAND_COMMAND_INVOKE,
        SESSION_COMMAND_INTERACTION_ANSWER,
        SESSION_COMMAND_UI_ACTION,
        SESSION_COMMAND_SESSION_REMOTE,
        SESSION_COMMAND_SESSION_RENAME,
        SESSION_COMMAND_SESSION_TREE,
        SESSION_COMMAND_SESSION_BRANCH_SELECT,
        SESSION_COMMAND_SESSION_ENTRY_LABEL,
        SESSION_COMMAND_SESSION_CLONE,
        SESSION_COMMAND_SESSION_EXPORT,
        SESSION_COMMAND_SESSION_DELETE,
        SESSION_COMMAND_SESSION_HISTORY,
        SESSION_COMMAND_QUEUE_UPDATE,
        SESSION_COMMAND_QUEUE_CLEAR,
        SESSION_COMMAND_SHELL_EXECUTE,
        SESSION_COMMAND_CONFIG_GET,
        SESSION_COMMAND_CONFIG_SET,
        SESSION_COMMAND_SESSION_RELOAD,
        SESSION_COMMAND_PROCESSES_LIST,
        SESSION_COMMAND_PROCESSES_READ,
        SESSION_COMMAND_PROCESSES_WRITE,
        SESSION_COMMAND_PROCESSES_STOP,
        SESSION_COMMAND_EXECUTIONS_LIST,
        SESSION_COMMAND_EXECUTIONS_READ,
        SESSION_COMMAND_EXECUTIONS_STEER,
        SESSION_COMMAND_EXECUTIONS_CANCEL,
    ]
);
def!(
    SESSION_EVENT,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "session": ID,
        required "rev": BOOTSTRAP_HELLO_V,
        required "change": SESSION_CHANGE,
    }
);
def!(
    SESSION_SUMMARY,
    object! {
        required "session": ID,
        required "root": ID,
        optional "parent": ID,
        required "cwd": ABSOLUTE_PATH,
        required "state": SESSION_SNAPSHOT_STATE,
        required "residency": SESSION_SNAPSHOT_RESIDENCY,
        required "title": PROMPT_TEXT,
        optional "preview": PROMPT_TEXT,
        optional "model": MODEL,
        required "lastActivity": COUNTER,
        required "run": RUN,
        required "policy": POLICY,
        required "revision": COUNTER,
    }
);
def!(
    SESSIONS_PAGE,
    object! {
        required "entries": SESSIONS_PAGE_ENTRIES,
        optional "cursor": CURSOR,
    }
);
def!(
    SETUP_CATALOG,
    object! {
        required "providers": SETUP_CATALOG_PROVIDERS,
        required "credentials": SETUP_CATALOG_CREDENTIALS,
        required "dependencies": SETUP_CATALOG_DEPENDENCIES,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_STATUS,
    object! {
        required "providers": SETUP_CATALOG_PROVIDERS,
        required "credentials": SETUP_CATALOG_CREDENTIALS,
        required "dependencies": SETUP_STATUS_DEPENDENCIES,
        optional "dependencyInstalls": DEPENDENCY_INSTALLS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    DEPENDENCY_INSTALLS,
    Schema::default(),
    choices = Some(vec![json!("allow"), json!("ask"), json!("deny")])
);
def!(
    SETUP_JOB,
    object! {
        required "id": ID,
        required "kind": SETUP_JOB_KIND,
        required "state": SETUP_JOB_STATE,
        required "message": PROMPT_TEXT,
        optional "prompt": SETUP_PROMPT,
        optional "links": SETUP_JOB_LINKS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_PROMPT,
    union![SETUP_PROMPT_INPUT, SETUP_PROMPT_SELECT,]
);
def!(
    SETUP_START,
    union![
        SETUP_START_LOGOUT,
        SETUP_START_LOGIN,
        SETUP_START_DEPENDENCIES,
    ]
);
def!(
    STEP_TIMEOUT,
    kind("integer"),
    minimum = Some(1_f64),
    maximum = Some(600000_f64)
);
def!(
    STOP_REASON,
    Schema::default(),
    choices = Some(vec![
        json!("stop"),
        json!("length"),
        json!("toolUse"),
        json!("error"),
        json!("aborted")
    ]),
);
def!(
    STORED_EVENT_ROW,
    object! {
        required "schemaVersion": CONTROL_RESPONSE_CONTROL,
        required "session": ID,
        required "rev": BOOTSTRAP_HELLO_V,
        required "change": SESSION_CHANGE,
    }
);
def!(
    STORED_REQUEST_RECORD,
    object! {
        required "schemaVersion": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "owner": ID,
        optional "session": ID,
        required "admittedAt": COUNTER,
        required "retainUntil": COUNTER,
        required "payload": UI_FALLBACK,
        required "state": STORED_REQUEST_RECORD_STATE,
    }
);
def!(
    SUBSCRIPTION_PROVIDER,
    Schema::default(),
    choices = Some(vec![
        json!("anthropic"),
        json!("codex"),
        json!("xai"),
        json!("openai")
    ]),
);
def!(
    SUBSCRIPTION_USAGE,
    object! {
        required "provider": SUBSCRIPTION_PROVIDER,
        required "modelProvider": ID,
        required "label": SUBSCRIPTION_USAGE_LABEL,
        required "windows": SUBSCRIPTION_USAGE_WINDOWS,
        optional "updatedAt": COUNTER,
        optional "error": SUBSCRIPTION_USAGE_ERROR,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SUBSCRIPTION_USAGE_WINDOW,
    object! {
        required "label": SUBSCRIPTION_USAGE_LABEL,
        required "usedPercent": SUBSCRIPTION_USAGE_WINDOW_USED_PERCENT,
        optional "resetAt": SUBSCRIPTION_USAGE_WINDOW_RESET_AT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    TEXT_STREAM_EVENT,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "session": ID,
        required "stream": TEXT_STREAM_EVENT_STREAM,
        required "text": ACTIVE_STREAM_TEXT,
    }
);
def!(
    THINKING,
    Schema::default(),
    choices = Some(vec![
        json!("off"),
        json!("minimal"),
        json!("low"),
        json!("medium"),
        json!("high"),
        json!("xhigh"),
        json!("max")
    ]),
);
def!(
    TOOL_CATALOG_ENTRY,
    object! {
        required "name": ID,
        required "label": PROMPT_TEXT,
        required "description": PROMPT_TEXT,
        required "parameters": JSON_VALUE,
        required "provenance": TOOL_CATALOG_ENTRY_PROVENANCE,
        required "source": ID,
        required "active": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    }
);
def!(
    TOOL_DISPLAY,
    object! {
        required "kind": TOOL_DISPLAY_KIND,
        required "timestamp": COUNTER,
        required "name": AUTOMATION_SOURCE,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    TOOL_STATE,
    object! {
        required "id": ID,
        required "name": ID,
        required "message": ID,
        required "state": TOOL_STATE_STATE,
        required "output": TOOL_STATE_OUTPUT,
        required "truncated": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "details": JSON_VALUE,
    }
);
def!(
    TREE_PAGE,
    object! {
        required "revision": COUNTER,
        required "branch": ID,
        required "entries": TREE_PAGE_ENTRIES,
        optional "cursor": CURSOR,
    }
);
def!(
    UI_ACTION_REQUEST,
    object! {
        required "elementId": ID,
        required "revision": BOOTSTRAP_HELLO_V,
        required "actionId": ID,
        required "outcome": UI_ACTION_REQUEST_OUTCOME,
        optional "itemId": ID,
        required "values": UI_VALUES,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_ACTION,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        optional "description": PROMPT_TEXT,
        optional "destructive": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "target": UI_ACTION_TARGET,
        required "outcome": UI_ACTION_REQUEST_OUTCOME,
        optional "input": UI_INPUT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_CAPABILITY,
    Schema::default(),
    choices = Some(vec![
        json!("ui.status"),
        json!("ui.progress"),
        json!("ui.document"),
        json!("ui.view"),
        json!("ui.action"),
        json!("native.events")
    ]),
);
def!(
    UI_DOCUMENT,
    object! {
        required "id": ID,
        required "revision": BOOTSTRAP_HELLO_V,
        required "fallback": UI_FALLBACK,
        optional "hint": UI_HINT,
        required "kind": UI_DOCUMENT_KIND,
        required "title": UI_FALLBACK,
        required "markdown": UI_FALLBACK,
        optional "data": UI_VALUES,
        required "actions": UI_DOCUMENT_ACTIONS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(UI_FALLBACK, kind("string"), min_length = Some(1));
def!(
    UI_FIELD,
    union![
        UI_FIELD_STRING,
        UI_FIELD_BOOLEAN,
        UI_FIELD_NUMBER,
        UI_FIELD_ENUM,
        UI_FIELD_MULTI_SELECT,
    ]
);
def!(
    UI_FORM_ANSWER,
    object! {
        required "kind": UI_FORM_ANSWER_KIND,
        required "actionId": ID,
        required "outcome": UI_ACTION_REQUEST_OUTCOME,
        required "values": UI_VALUES,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_FORM_REQUEST,
    object! {
        required "kind": UI_FORM_ANSWER_KIND,
        required "form": UI_FORM,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_FORM,
    object! {
        required "title": UI_FALLBACK,
        optional "description": PROMPT_TEXT,
        optional "markdown": PROMPT_TEXT,
        required "fallback": UI_FALLBACK,
        required "input": UI_INPUT,
        required "actions": UI_FORM_ACTIONS,
        optional "hint": UI_HINT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_HINT,
    object! {
        required "id": ID,
        required "version": ID,
        optional "data": JSON_VALUE,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_INPUT,
    object! {
        required "fields": UI_INPUT_FIELDS,
        optional "defaults": UI_VALUES,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_PRESENTATION,
    union![UI_DOCUMENT, UI_VIEW, UI_PROGRESS, UI_STATUS,]
);
def!(
    UI_PROGRESS,
    object! {
        required "id": ID,
        required "revision": BOOTSTRAP_HELLO_V,
        required "fallback": UI_FALLBACK,
        optional "hint": UI_HINT,
        required "kind": UI_PROGRESS_KIND,
        required "label": UI_FALLBACK,
        required "state": UI_PROGRESS_STATE,
        optional "fraction": UI_PROGRESS_FRACTION,
        required "actions": UI_DOCUMENT_ACTIONS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_STATUS,
    object! {
        required "id": ID,
        required "kind": UI_STATUS_KIND,
        required "key": ID,
        required "value": UI_STATUS_VALUE,
        optional "severity": UI_STATUS_SEVERITY,
        required "fallback": UI_FALLBACK,
        optional "hint": UI_HINT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_STATUS_VALUE,
    union![
        UI_STATUS_VALUE_TEXT,
        UI_STATUS_VALUE_TOKENS,
        UI_STATUS_VALUE_PERCENT,
        UI_STATUS_VALUE_MONEY,
        UI_STATUS_VALUE_DURATION,
    ]
);
def!(
    UI_VALUES,
    kind("object"),
    pattern_properties = [("^.*$".into(), Arc::clone(&UI_VALUES_ENTRY))].into()
);
def!(
    UI_VIEW,
    object! {
        required "id": ID,
        required "revision": BOOTSTRAP_HELLO_V,
        required "fallback": UI_FALLBACK,
        optional "hint": UI_HINT,
        required "kind": UI_VIEW_KIND,
        required "title": UI_FALLBACK,
        required "fields": UI_VIEW_FIELDS,
        required "items": UI_VIEW_ITEMS,
        required "actions": UI_DOCUMENT_ACTIONS,
        optional "query": UI_VIEW_QUERY,
        optional "paging": UI_VIEW_PAGING,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UNKNOWN_SESSION_CHANGE,
    object! {
        required "type": UNKNOWN_SESSION_CHANGE_TYPE,
    },
    additional_properties = Some(Extra::Schema(Arc::clone(&JSON_VALUE)))
);
def!(
    USER_CANCELLATION,
    object! {
        required "cancelled": CONTROL_RESPONSE_HOLDS_RUNS,
        required "reason": USER_CANCELLATION_REASON,
    }
);
def!(
    ACCEPTED_RESPONSE_HEADER,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "re": ID,
        required "outcome": ACCEPTED_RESPONSE_HEADER_OUTCOME,
    }
);
def!(
    REJECTED_RESPONSE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "re": ID,
        required "outcome": REJECTED_RESPONSE_OUTCOME,
        required "error": PROTOCOL_ERROR,
    }
);
def!(
    UNKNOWN_PRESENTATION,
    object! {
        required "id": ID,
        required "kind": UNKNOWN_PRESENTATION_KIND,
        required "fallback": UI_FALLBACK,
    }
);
def!(
    PARAMS_HELLO,
    object! {
        required "clientVersion": ID,
        required "protocol": CONTROL_RESPONSE_CONTROL,
        required "kind": CLIENT_KIND,
        required "interactionKinds": HELLO_RESULT_INTERACTION_KINDS,
        optional "capabilities": HELLO_RESULT_CAPABILITIES,
        required "target": DAEMON_TARGET,
    }
);
def!(PARAMS_HOST_STATUS, object! {});
def!(
    PARAMS_SESSIONS_LIST,
    object! {
        optional "cursor": CURSOR,
        optional "limit": PAGE_REQUEST_LIMIT,
        optional "cwd": ABSOLUTE_PATH,
        optional "root": ID,
    }
);
def!(
    PARAMS_SESSIONS_CREATE,
    object! {
        required "cwd": ABSOLUTE_PATH,
        optional "sessionDir": ABSOLUTE_PATH,
        optional "model": MODEL,
        optional "thinking": THINKING,
        optional "config": CONFIG_VALUES,
        optional "requirePolicy": PARAMS_SESSIONS_CREATE_REQUIRE_POLICY,
        optional "extensions": PARAMS_SESSIONS_CREATE_EXTENSIONS,
        optional "instructions": PARAMS_SESSIONS_CREATE_INSTRUCTIONS,
    }
);
def!(
    RESULT_SESSIONS_CREATE,
    object! {
        required "sessionId": ID,
    }
);
def!(
    PARAMS_ATTACH,
    object! {
        required "expected": DAEMON_IDENTITY,
        optional "requirePolicy": PARAMS_SESSIONS_CREATE_REQUIRE_POLICY,
        optional "sessionDir": ABSOLUTE_PATH,
    }
);
def!(
    RESULT_ATTACH,
    object! {
        required "attachmentId": ID,
        required "snapshot": SESSION_SNAPSHOT,
    }
);
def!(
    PARAMS_DETACH,
    object! {
        required "attachmentId": ID,
    }
);
def!(
    RESULT_PROMPT,
    object! {
        required "runId": ID,
    }
);
def!(RESULT_STEER, union![RESULT_STEER_0, RESULT_STEER_HANDLED,]);
def!(
    PARAMS_CANCEL,
    object! {
        optional "runId": ID,
    }
);
def!(
    PARAMS_SET_THINKING,
    object! {
        required "thinking": THINKING,
    }
);
def!(
    PARAMS_COMPACT,
    object! {
        optional "instructions": PROMPT_TEXT,
        optional "method": ID,
    }
);
def!(
    PARAMS_FORK,
    object! {
        required "from": PARAMS_FORK_FROM,
    }
);
def!(
    PARAMS_COMMAND_INVOKE,
    object! {
        required "name": ID,
        required "arguments": PROMPT_TEXT,
        optional "attachments": PROMPT_ATTACHMENTS,
        optional "delivery": QUEUE_ITEM_KIND,
    }
);
def!(
    RESULT_COMMAND_INVOKE,
    object! {
        optional "runId": ID,
        optional "itemId": ID,
        required "status": RESULT_COMMAND_INVOKE_STATUS,
    }
);
def!(
    PARAMS_INTERACTION_ANSWER,
    object! {
        required "interactionId": ID,
        required "answer": PARAMS_INTERACTION_ANSWER_ANSWER,
    }
);
def!(
    PARAMS_SESSION_RENAME,
    object! {
        required "name": UI_FALLBACK,
    }
);
def!(
    PARAMS_SESSION_REMOTE,
    object! {
        required "shared": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    }
);
def!(
    PARAMS_SESSION_BRANCH_SELECT,
    object! {
        required "entryId": ID,
        optional "summarize": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    }
);
def!(
    PARAMS_SESSION_ENTRY_LABEL,
    object! {
        required "entryId": ID,
        required "label": PROMPT_TEXT,
    }
);
def!(
    PARAMS_SESSION_IMPORT,
    object! {
        required "path": ABSOLUTE_PATH,
        required "cwd": ABSOLUTE_PATH,
        optional "requirePolicy": PARAMS_SESSIONS_CREATE_REQUIRE_POLICY,
    }
);
def!(
    PARAMS_SESSION_EXPORT,
    object! {
        required "format": PARAMS_SESSION_EXPORT_FORMAT,
        required "destination": ABSOLUTE_PATH,
    }
);
def!(
    RESULT_SESSION_EXPORT,
    object! {
        required "destination": ABSOLUTE_PATH,
    }
);
def!(
    PARAMS_SESSION_HISTORY,
    object! {
        optional "cursor": CURSOR,
        optional "limit": PAGE_REQUEST_LIMIT,
        required "revision": COUNTER,
        required "branch": ID,
    }
);
def!(
    PARAMS_QUEUE_UPDATE,
    object! {
        required "kind": QUEUE_ITEM_KIND,
        required "expectedRevision": COUNTER,
        required "edits": PARAMS_QUEUE_UPDATE_EDITS,
    }
);
def!(
    RESULT_QUEUE_CLEAR,
    object! {
        required "steering": RESULT_QUEUE_CLEAR_STEERING,
        required "followUp": RESULT_QUEUE_CLEAR_STEERING,
    }
);
def!(
    PARAMS_SHELL_EXECUTE,
    object! {
        required "command": UI_FALLBACK,
        required "includeInContext": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    }
);
def!(
    RESULT_SHELL_EXECUTE,
    object! {
        required "resourceId": ID,
        required "runId": ID,
    }
);
def!(
    PARAMS_CONFIG_GET,
    object! {
        required "scope": CONFIG_SCOPE,
    }
);
def!(
    RESULT_CONFIG_GET,
    object! {
        required "writable": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "values": CONFIG_VALUES,
        optional "extensions": EXTENSION_SETTINGS,
        optional "catalog": CATALOG,
        optional "credentialSetup": RESULT_CONFIG_GET_CREDENTIAL_SETUP,
    }
);
def!(
    PARAMS_CONFIG_SET,
    object! {
        required "scope": CONFIG_SCOPE,
        required "values": CONFIG_VALUES,
    }
);
def!(
    PARAMS_HOST_SETUP_READ,
    object! {
        required "jobId": ID,
    }
);
def!(
    PARAMS_HOST_SETUP_ANSWER,
    object! {
        required "jobId": ID,
        required "promptId": ID,
        required "text": PROMPT_TEXT,
    }
);
def!(
    PARAMS_HOST_OPEN_INTERACTION,
    object! {
        required "interactionId": ID,
    }
);
def!(
    PARAMS_HOST_SETUP_OPEN_LINK,
    object! {
        required "jobId": ID,
        required "index": PARAMS_HOST_SETUP_OPEN_LINK_INDEX,
    }
);
def!(
    PARAMS_PROCESSES_LIST,
    object! {
        optional "cursor": CURSOR,
        optional "limit": PAGE_REQUEST_LIMIT,
        required "root": ID,
    }
);
def!(
    PARAMS_PROCESSES_READ,
    object! {
        required "root": ID,
        required "resourceId": ID,
        required "offset": COUNTER,
        required "limit": PARAMS_PROCESSES_READ_LIMIT,
    }
);
def!(
    RESULT_PROCESSES_READ,
    object! {
        required "resourceId": ID,
        required "offset": COUNTER,
        required "nextOffset": COUNTER,
        required "data": RESULT_PROCESSES_READ_DATA,
        required "state": PROCESS_STATE,
        optional "exitCode": PROCESS_EXIT_CODE,
    }
);
def!(
    PARAMS_PROCESSES_WRITE,
    object! {
        required "root": ID,
        required "resourceId": ID,
        required "data": PARAMS_PROCESSES_WRITE_DATA,
    }
);
def!(
    RESULT_PROCESSES_WRITE,
    object! {
        required "writtenBytes": RESULT_PROCESSES_WRITE_WRITTEN_BYTES,
    }
);
def!(
    PARAMS_PROCESSES_STOP,
    object! {
        required "root": ID,
        required "resourceId": ID,
        required "signal": PARAMS_PROCESSES_STOP_SIGNAL,
    }
);
def!(
    PARAMS_HOST_STOP,
    object! {
        required "expected": DAEMON_IDENTITY,
        required "mode": HOST_MODE,
        optional "stepTimeoutMs": STEP_TIMEOUT,
    }
);
def!(
    RESULT_HOST_STOP,
    object! {
        required "state": CONTROL_RESPONSE_STATE,
        optional "held": HOST_HELD,
    }
);
def!(
    PARAMS_EXECUTIONS_LIST,
    object! {
        optional "cursor": CURSOR,
        optional "limit": PAGE_REQUEST_LIMIT,
        optional "includeDescendants": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    }
);
def!(
    PARAMS_EXECUTIONS_READ,
    object! {
        required "executionId": ID,
    }
);
def!(
    PARAMS_EXECUTIONS_STEER,
    object! {
        required "executionId": ID,
        required "message": UI_FALLBACK,
    }
);
def!(
    PARAMS_EXECUTIONS_CANCEL,
    object! {
        required "executionId": ID,
        optional "reason": PROMPT_TEXT,
    }
);
def!(
    RESULT_HOST_LOGS,
    object! {
        required "entries": RESULT_HOST_LOGS_ENTRIES,
        optional "cursor": UI_FALLBACK,
    }
);
def!(PROMPT_TEXT, kind("string"), min_length = Some(0));
def!(
    PROMPT_ATTACHMENTS,
    kind("array"),
    items = Some(Arc::clone(&PROMPT_ATTACHMENT))
);
def!(
    SESSION_SNAPSHOT_STATE,
    Schema::default(),
    choices = Some(vec![json!("open"), json!("closed")])
);
def!(
    SESSION_SNAPSHOT_RESIDENCY,
    Schema::default(),
    choices = Some(vec![json!("warm"), json!("evicted")])
);
def!(
    SESSION_SNAPSHOT_QUEUE,
    kind("array"),
    items = Some(Arc::clone(&QUEUE_ITEM))
);
def!(
    SESSION_SNAPSHOT_INTERACTIONS,
    kind("array"),
    items = Some(Arc::clone(&INTERACTION))
);
def!(
    SESSION_SNAPSHOT_CHILDREN,
    kind("array"),
    items = Some(Arc::clone(&CHILD))
);
def!(
    SESSION_SNAPSHOT_PROCESSES,
    kind("array"),
    items = Some(Arc::clone(&PROCESS))
);
def!(
    SESSION_SNAPSHOT_TOOLS,
    kind("array"),
    items = Some(Arc::clone(&TOOL_STATE))
);
def!(
    SESSION_SNAPSHOT_PRESENTATION,
    kind("array"),
    items = Some(Arc::clone(&PRESENTATION))
);
def!(
    SESSION_SNAPSHOT_ACTIVE_STREAMS,
    kind("array"),
    items = Some(Arc::clone(&ACTIVE_STREAM)),
    max_items = Some(8)
);
def!(
    SESSION_SNAPSHOT_COMPLETION_ONLY_STREAMS,
    kind("array"),
    items = Some(Arc::clone(&COMPLETION_ONLY_STREAM)),
    max_items = Some(8),
);
def!(
    SESSION_SNAPSHOT_EXECUTIONS_GENERATION,
    kind("string"),
    min_length = Some(64),
    max_length = Some(64),
    max_bytes = Some(64),
);
def!(
    ACTIVE_STREAM_KIND,
    Schema::default(),
    choices = Some(vec![json!("assistant"), json!("thinking")])
);
def!(
    ACTIVE_STREAM_TEXT,
    kind("string"),
    min_length = Some(0),
    max_length = Some(1048576),
    max_bytes = Some(1048576)
);
def!(
    ASSISTANT_DISPLAY_KIND,
    kind("string"),
    literal = Some(json!("assistant"))
);
def!(
    ASSISTANT_DISPLAY_USAGE,
    object! {
        required "input": COUNTER,
        required "output": COUNTER,
        required "cacheRead": COUNTER,
        required "cacheWrite": COUNTER,
        required "totalTokens": COUNTER,
        required "cost": ASSISTANT_DISPLAY_USAGE_COST,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    BOOTSTRAP_HELLO_V,
    kind("integer"),
    minimum = Some(1_f64),
    maximum = Some(9007199254740991_f64)
);
def!(
    BOOTSTRAP_HELLO_OP,
    kind("string"),
    literal = Some(json!("hello"))
);
def!(
    BOOTSTRAP_HELLO_PARAMS,
    object! {
        required "protocol": BOOTSTRAP_HELLO_V,
        required "clientVersion": ID,
    }
);
def!(
    CATALOG_TOOLS,
    kind("array"),
    items = Some(Arc::clone(&TOOL_CATALOG_ENTRY))
);
def!(
    CATALOG_COMMANDS,
    kind("array"),
    items = Some(Arc::clone(&COMMAND_CATALOG_ENTRY))
);
def!(
    CATALOG_MODELS,
    kind("array"),
    items = Some(Arc::clone(&CATALOG_MODELS_ITEMS))
);
def!(
    CLIENT_ENVELOPE_HELLO,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": BOOTSTRAP_HELLO_OP,
        required "params": PARAMS_HELLO,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_STATUS,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_HOST_STATUS_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_REMOTE_STATUS,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_REMOTE_STATUS_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_REMOTE_CONFIGURE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_REMOTE_CONFIGURE_OP,
        required "params": REMOTE_CONFIGURE_PARAMS,
    }
);
def!(
    CLIENT_ENVELOPE_SESSIONS_LIST,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_SESSIONS_LIST_OP,
        required "params": PARAMS_SESSIONS_LIST,
    }
);
def!(
    CLIENT_ENVELOPE_SESSIONS_CREATE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SESSIONS_CREATE_OP,
        required "params": PARAMS_SESSIONS_CREATE,
    }
);
def!(
    CLIENT_ENVELOPE_ATTACH,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_ATTACH_OP,
        required "session": ID,
        required "params": PARAMS_ATTACH,
    }
);
def!(
    CLIENT_ENVELOPE_DETACH,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_DETACH_OP,
        required "session": ID,
        required "params": PARAMS_DETACH,
    }
);
def!(
    CLIENT_ENVELOPE_CLOSE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_CLOSE_OP,
        required "session": ID,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_PROMPT,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_PROMPT_OP,
        required "session": ID,
        required "params": PROMPT,
    }
);
def!(
    CLIENT_ENVELOPE_STEER,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_STEER_OP,
        required "session": ID,
        required "params": PROMPT,
    }
);
def!(
    CLIENT_ENVELOPE_FOLLOW_UP,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_FOLLOW_UP_OP,
        required "session": ID,
        required "params": PROMPT,
    }
);
def!(
    CLIENT_ENVELOPE_CANCEL,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_CANCEL_OP,
        required "session": ID,
        required "params": PARAMS_CANCEL,
    }
);
def!(
    CLIENT_ENVELOPE_SET_MODEL,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SET_MODEL_OP,
        required "session": ID,
        required "params": MODEL,
    }
);
def!(
    CLIENT_ENVELOPE_SET_THINKING,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SET_THINKING_OP,
        required "session": ID,
        required "params": PARAMS_SET_THINKING,
    }
);
def!(
    CLIENT_ENVELOPE_COMPACT,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_COMPACT_OP,
        required "session": ID,
        required "params": PARAMS_COMPACT,
    }
);
def!(
    CLIENT_ENVELOPE_FORK,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_FORK_OP,
        required "session": ID,
        required "params": PARAMS_FORK,
    }
);
def!(
    CLIENT_ENVELOPE_COMMAND_INVOKE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_COMMAND_INVOKE_OP,
        required "session": ID,
        required "params": PARAMS_COMMAND_INVOKE,
    }
);
def!(
    CLIENT_ENVELOPE_INTERACTION_ANSWER,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_INTERACTION_ANSWER_OP,
        optional "session": ID,
        required "params": PARAMS_INTERACTION_ANSWER,
    }
);
def!(
    CLIENT_ENVELOPE_UI_ACTION,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_UI_ACTION_OP,
        required "session": ID,
        required "params": UI_ACTION_REQUEST,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_REMOTE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SESSION_REMOTE_OP,
        required "session": ID,
        required "params": PARAMS_SESSION_REMOTE,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_RENAME,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SESSION_RENAME_OP,
        required "session": ID,
        required "params": PARAMS_SESSION_RENAME,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_TREE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_SESSION_TREE_OP,
        required "session": ID,
        required "params": PAGE_REQUEST,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_BRANCH_SELECT,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SESSION_BRANCH_SELECT_OP,
        required "session": ID,
        required "params": PARAMS_SESSION_BRANCH_SELECT,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_ENTRY_LABEL,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SESSION_ENTRY_LABEL_OP,
        required "session": ID,
        required "params": PARAMS_SESSION_ENTRY_LABEL,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_CLONE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SESSION_CLONE_OP,
        required "session": ID,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_IMPORT,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SESSION_IMPORT_OP,
        required "params": PARAMS_SESSION_IMPORT,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_EXPORT,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SESSION_EXPORT_OP,
        required "session": ID,
        required "params": PARAMS_SESSION_EXPORT,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_DELETE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SESSION_DELETE_OP,
        required "session": ID,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_HISTORY,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_SESSION_HISTORY_OP,
        required "session": ID,
        required "params": PARAMS_SESSION_HISTORY,
    }
);
def!(
    CLIENT_ENVELOPE_QUEUE_UPDATE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_QUEUE_UPDATE_OP,
        required "session": ID,
        required "params": PARAMS_QUEUE_UPDATE,
    }
);
def!(
    CLIENT_ENVELOPE_QUEUE_CLEAR,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_QUEUE_CLEAR_OP,
        required "session": ID,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_SHELL_EXECUTE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SHELL_EXECUTE_OP,
        required "session": ID,
        required "params": PARAMS_SHELL_EXECUTE,
    }
);
def!(
    CLIENT_ENVELOPE_CONFIG_GET,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_CONFIG_GET_OP,
        optional "session": ID,
        required "params": PARAMS_CONFIG_GET,
    }
);
def!(
    CLIENT_ENVELOPE_CONFIG_SET,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_CONFIG_SET_OP,
        optional "session": ID,
        required "params": PARAMS_CONFIG_SET,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_CATALOG,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_HOST_SETUP_CATALOG_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_STATUS,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_HOST_SETUP_STATUS_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_START,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_HOST_SETUP_START_OP,
        required "params": SETUP_START,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_READ,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_HOST_SETUP_READ_OP,
        required "params": PARAMS_HOST_SETUP_READ,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_ANSWER,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_HOST_SETUP_ANSWER_OP,
        required "params": PARAMS_HOST_SETUP_ANSWER,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_CANCEL,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_HOST_SETUP_CANCEL_OP,
        required "params": PARAMS_HOST_SETUP_READ,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_OPEN_LINK,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_HOST_SETUP_OPEN_LINK_OP,
        required "params": PARAMS_HOST_SETUP_OPEN_LINK,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_OPEN_INTERACTION,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_HOST_OPEN_INTERACTION_OP,
        required "params": PARAMS_HOST_OPEN_INTERACTION,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_SUBSCRIPTIONS,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_HOST_SUBSCRIPTIONS_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_SESSION_RELOAD,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_SESSION_RELOAD_OP,
        required "session": ID,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    CLIENT_ENVELOPE_PROCESSES_LIST,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_PROCESSES_LIST_OP,
        required "session": ID,
        required "params": PARAMS_PROCESSES_LIST,
    }
);
def!(
    CLIENT_ENVELOPE_PROCESSES_READ,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_PROCESSES_READ_OP,
        required "session": ID,
        required "params": PARAMS_PROCESSES_READ,
    }
);
def!(
    CLIENT_ENVELOPE_PROCESSES_WRITE,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_PROCESSES_WRITE_OP,
        required "session": ID,
        required "params": PARAMS_PROCESSES_WRITE,
    }
);
def!(
    CLIENT_ENVELOPE_PROCESSES_STOP,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_PROCESSES_STOP_OP,
        required "session": ID,
        required "params": PARAMS_PROCESSES_STOP,
    }
);
def!(
    CLIENT_ENVELOPE_EXECUTIONS_LIST,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_EXECUTIONS_LIST_OP,
        required "session": ID,
        required "params": PARAMS_EXECUTIONS_LIST,
    }
);
def!(
    CLIENT_ENVELOPE_EXECUTIONS_READ,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_EXECUTIONS_READ_OP,
        required "session": ID,
        required "params": PARAMS_EXECUTIONS_READ,
    }
);
def!(
    CLIENT_ENVELOPE_EXECUTIONS_STEER,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_EXECUTIONS_STEER_OP,
        required "session": ID,
        required "params": PARAMS_EXECUTIONS_STEER,
    }
);
def!(
    CLIENT_ENVELOPE_EXECUTIONS_CANCEL,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_EXECUTIONS_CANCEL_OP,
        required "session": ID,
        required "params": PARAMS_EXECUTIONS_CANCEL,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_STOP,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_HOST_STOP_OP,
        required "params": PARAMS_HOST_STOP,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_RESTART,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": CLIENT_ENVELOPE_HOST_RESTART_OP,
        required "params": PARAMS_HOST_STOP,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_LOGS,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_HOST_LOGS_OP,
        required "params": PAGE_REQUEST,
    }
);
def!(
    COMMAND_CATALOG_ENTRY_KIND,
    Schema::default(),
    choices = Some(vec![json!("extension"), json!("skill")])
);
def!(
    COMMAND_CATALOG_ENTRY_SCOPE,
    Schema::default(),
    choices = Some(vec![json!("temporary"), json!("project"), json!("user")]),
);
def!(
    COMPLETION_ONLY_STREAM_REASON,
    Schema::default(),
    choices = Some(vec![json!("limit"), json!("lost")])
);
def!(
    CONFIG_VALUES_EXTENSION_CONFIG,
    kind("object"),
    pattern_properties = [(
        "^.*$".into(),
        Arc::clone(&CONFIG_VALUES_EXTENSION_CONFIG_ENTRY)
    )]
    .into(),
);
def!(
    CONFIG_VALUES_CODEMODE,
    Schema::default(),
    choices = Some(vec![json!("off"), json!("on"), json!("only")])
);
def!(CONFIG_VALUES_IMAGE_AUTO_RESIZE, kind("boolean"));
def!(
    CONFIG_VALUES_STEERING_MODE,
    Schema::default(),
    choices = Some(vec![json!("one-at-a-time"), json!("all")])
);
def!(
    CONFIG_VALUES_TRANSPORT,
    Schema::default(),
    choices = Some(vec![
        json!("sse"),
        json!("websocket"),
        json!("websocket-cached"),
        json!("auto")
    ]),
);
def!(
    CONFIG_VALUES_CACHE_WARMING,
    Schema::default(),
    choices = Some(vec![json!("off"), json!("streaming"), json!("idle")]),
);
def!(
    CONFIG_VALUES_HTTP_IDLE_TIMEOUT_MS,
    kind("integer"),
    minimum = Some(0_f64),
    maximum = Some(2147483647_f64)
);
def!(
    CONFIG_VALUES_MODEL_THINKING_LEVELS,
    kind("object"),
    pattern_properties = [("^.*$".into(), Arc::clone(&THINKING))].into(),
);
def!(
    CONFIG_VALUES_SCOPED_MODELS,
    kind("array"),
    items = Some(Arc::clone(&ID)),
    unique_items = true
);
def!(
    CONFIG_VALUES_BUILTIN_EXTENSIONS,
    kind("object"),
    pattern_properties = [(
        "^[A-Za-z][A-Za-z0-9_-]{0,127}$".into(),
        Arc::clone(&CONFIG_VALUES_IMAGE_AUTO_RESIZE)
    )]
    .into(),
    additional_properties = Some(Extra::Flag(false)),
);
def!(
    CONTENT_TEXT,
    object! {
        required "type": CONTENT_TEXT_TYPE,
        required "text": PROMPT_TEXT,
    }
);
def!(
    CONTENT_THINKING,
    object! {
        required "type": CONTENT_THINKING_TYPE,
        required "text": PROMPT_TEXT,
    }
);
def!(
    CONTENT_TOOL_CALL,
    object! {
        required "type": CONTENT_TOOL_CALL_TYPE,
        required "id": ID,
        required "name": ID,
        required "arguments": JSON_VALUE,
    }
);
def!(
    CONTENT_TOOL_RESULT,
    object! {
        required "type": CONTENT_TOOL_RESULT_TYPE,
        required "id": ID,
        required "text": PROMPT_TEXT,
        required "isError": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "details": JSON_VALUE,
    }
);
def!(
    CONTROL_REQUEST_HOST_STATUS,
    object! {
        required "control": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CLIENT_ENVELOPE_HOST_STATUS_OP,
        required "params": CONTROL_REQUEST_HOST_STATUS_PARAMS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    CONTROL_REQUEST_1,
    object! {
        required "control": CONTROL_RESPONSE_CONTROL,
        required "id": ID,
        required "op": CONTROL_REQUEST_1_OP,
        required "params": CONTROL_REQUEST_1_PARAMS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    CONTROL_RESPONSE_CONTROL,
    kind("number"),
    literal = Some(json!(1))
);
def!(
    CONTROL_RESPONSE_STATE,
    Schema::default(),
    choices = Some(vec![
        json!("starting"),
        json!("ready"),
        json!("draining"),
        json!("stopped"),
        json!("blocked")
    ]),
);
def!(
    CONTROL_RESPONSE_STOP_MODES,
    kind("array"),
    items = Some(Arc::clone(&HOST_MODE)),
    max_items = Some(8),
    unique_items = true,
);
def!(
    CONTROL_RESPONSE_HOLDS_RUNS,
    kind("boolean"),
    literal = Some(json!(true))
);
def!(
    CONTROL_RESPONSE_OUTCOME,
    Schema::default(),
    choices = Some(vec![
        json!("mismatch"),
        json!("accepted"),
        json!("rejected")
    ]),
);
def!(
    DAEMON_IDENTITY_ROOT_SET,
    kind("array"),
    items = Some(Arc::clone(&ABSOLUTE_PATH)),
    min_items = Some(1),
    unique_items = true,
);
def!(
    DAEMON_TARGET_PRODUCTION,
    object! {
        required "kind": DAEMON_TARGET_PRODUCTION_KIND,
    }
);
def!(
    DAEMON_TARGET_ISOLATED,
    object! {
        required "kind": DAEMON_TARGET_ISOLATED_KIND,
        required "runtimeDir": ABSOLUTE_PATH,
        required "fixtureRoot": ABSOLUTE_PATH,
    }
);
def!(
    EXECUTION_LABEL,
    kind("string"),
    min_length = Some(0),
    max_length = Some(256),
    max_bytes = Some(256)
);
def!(
    EXECUTION_DESCRIPTION,
    kind("string"),
    min_length = Some(0),
    max_length = Some(512),
    max_bytes = Some(512)
);
def!(
    EXECUTION_CREATED_AT,
    kind("string"),
    min_length = Some(0),
    max_length = Some(64),
    max_bytes = Some(64)
);
def!(
    EXECUTION_SESSION,
    object! {
        required "id": ID,
        required "root": ID,
        optional "parent": ID,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    EXECUTION_STATE,
    Schema::default(),
    choices = Some(vec![
        json!("queued"),
        json!("running"),
        json!("completed"),
        json!("failed"),
        json!("cancelled")
    ]),
);
def!(
    EXECUTION_RESULT,
    object! {
        required "text": TOOL_STATE_OUTPUT,
        optional "error": EXECUTION_RESULT_ERROR,
        required "truncated": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    EXECUTION_USAGE,
    object! {
        required "input": COUNTER,
        required "output": COUNTER,
        required "cacheRead": COUNTER,
        required "cacheWrite": COUNTER,
        required "cacheWrite1h": COUNTER,
        required "cost": EXECUTION_USAGE_COST,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    EXECUTIONS_PAGE_ITEMS,
    kind("array"),
    items = Some(Arc::clone(&EXECUTION))
);
def!(
    EXTENSION_SETTINGS_ITEMS,
    object! {
        required "id": ID,
        required "title": UI_FALLBACK,
        required "fields": EXTENSION_SETTINGS_ITEMS_FIELDS,
    }
);
def!(
    HELLO_RESULT_INTERACTION_KINDS,
    kind("array"),
    items = Some(Arc::clone(&INTERACTION_KIND)),
    max_items = Some(32),
    unique_items = true,
);
def!(
    HELLO_RESULT_CAPABILITIES,
    kind("array"),
    items = Some(Arc::clone(&UI_CAPABILITY)),
    max_items = Some(32),
    unique_items = true,
);
def!(
    HISTORY_PAGE_ENTRIES,
    kind("array"),
    items = Some(Arc::clone(&MESSAGE))
);
def!(
    HOST_BLOCKED_PID,
    kind("integer"),
    minimum = Some(1_f64),
    maximum = Some(2147483647_f64)
);
def!(
    HOST_CAPABILITIES_OPERATIONS,
    kind("array"),
    items = Some(Arc::clone(&REMOTE_OPERATION)),
    unique_items = true
);
def!(
    HOST_CAPABILITIES_INTERACTION_KINDS,
    kind("array"),
    items = Some(Arc::clone(&INTERACTION_KIND)),
    max_items = Some(7),
    unique_items = true,
);
def!(
    HOST_CAPABILITIES_FEATURES,
    kind("array"),
    items = Some(Arc::clone(&ID)),
    max_items = Some(64),
    unique_items = true,
);
def!(
    HOST_COMPOSITION_PROVIDER_DIGEST,
    kind("string"),
    pattern = Some("^[a-f0-9]{64}$".into())
);
def!(
    HOST_HELD_ACTION,
    Schema::default(),
    choices = Some(vec![json!("stop"), json!("restart")])
);
def!(
    HOST_PAIRING_ERROR_CODE,
    Schema::default(),
    choices = Some(vec![
        json!("authorization_pending"),
        json!("slow_down"),
        json!("access_denied"),
        json!("expired_token"),
        json!("unsupported_schema"),
        json!("rate_limited")
    ]),
);
def!(
    HOST_PAIRING_ERROR_SUPPORTED,
    object! {
        required "protocol": HOST_PAIRING_ERROR_SUPPORTED_PROTOCOL,
        required "rowSchemaVersion": HOST_PAIRING_ERROR_SUPPORTED_PROTOCOL,
    }
);
def!(
    HOST_PAIRING_POLL_REQUEST_DEVICE_CODE,
    kind("string"),
    pattern = Some("^[A-Za-z0-9_-]{32,128}$".into())
);
def!(
    HOST_PAIRING_POLL_RESPONSE_CREDENTIAL,
    kind("string"),
    min_length = Some(1),
    max_length = Some(512)
);
def!(
    HOST_PAIRING_POLL_RESPONSE_HOST,
    object! {
        required "id": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "teamId": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "userId": HOST_PAIRING_START_REQUEST_INSTALL_ID,
    }
);
def!(
    HOST_PAIRING_START_REQUEST_INSTALL_ID,
    kind("string"),
    pattern = Some(
        "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$".into()
    ),
);
def!(
    HOST_PAIRING_START_RESPONSE_USER_CODE,
    kind("string"),
    pattern = Some("^[BCDFGHJKLMNPQRSTVWXZ]{4}-[BCDFGHJKLMNPQRSTVWXZ]{4}$".into()),
);
def!(
    HOST_PAIRING_START_RESPONSE_VERIFICATION_URI,
    kind("string"),
    min_length = Some(1),
    max_length = Some(2048),
    max_bytes = Some(2048),
);
def!(
    HOST_PAIRING_START_RESPONSE_INTERVAL,
    kind("integer"),
    minimum = Some(1_f64),
    maximum = Some(60_f64)
);
def!(
    HOST_REGISTRATION_PROJECTS,
    kind("array"),
    items = Some(Arc::clone(&HOST_PROJECT)),
    max_items = Some(256)
);
def!(
    HOST_STATUS_ACTIVE,
    object! {
        required "sessions": COUNTER,
        required "runs": COUNTER,
        required "work": COUNTER,
        required "attachments": COUNTER,
        optional "workByKind": HOST_STATUS_ACTIVE_WORK_BY_KIND,
    }
);
def!(
    HOST_STATUS_SETUP_NEEDS,
    kind("array"),
    items = Some(Arc::clone(&HOST_STATUS_SETUP_NEEDS_ITEMS))
);
def!(
    HOST_SUBSCRIPTIONS_SUBSCRIPTIONS,
    kind("array"),
    items = Some(Arc::clone(&SUBSCRIPTION_USAGE)),
    max_items = Some(8),
);
def!(
    HOST_TOKEN_CLAIMS_AUD,
    kind("string"),
    literal = Some(json!("authenticated"))
);
def!(
    HOST_TOKEN_CLAIMS_FELAN,
    object! {
        required "kind": HOST_TOKEN_CLAIMS_FELAN_KIND,
        required "host_id": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "team_id": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        optional "user_id": HOST_PAIRING_START_REQUEST_INSTALL_ID,
    }
);
def!(
    HOST_TOKEN_RESPONSE_HOST,
    object! {
        required "id": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "teamId": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        optional "userId": HOST_PAIRING_START_REQUEST_INSTALL_ID,
    }
);
def!(
    HOST_TOKEN_RESPONSE_SUPABASE,
    object! {
        required "url": HOST_PAIRING_START_RESPONSE_VERIFICATION_URI,
        required "publishableKey": AUTOMATION_SOURCE,
    }
);
def!(
    INTERACTION_ANSWER_SELECT,
    object! {
        required "kind": INTERACTION_ANSWER_SELECT_KIND,
        required "choices": INTERACTION_ANSWER_SELECT_CHOICES,
    }
);
def!(
    INTERACTION_ANSWER_CONFIRM,
    object! {
        required "kind": INTERACTION_ANSWER_CONFIRM_KIND,
        required "confirmed": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    }
);
def!(
    INTERACTION_ANSWER_INPUT,
    object! {
        required "kind": INTERACTION_ANSWER_INPUT_KIND,
        required "text": PROMPT_TEXT,
    }
);
def!(
    INTERACTION_ANSWER_EDITOR,
    object! {
        required "kind": INTERACTION_ANSWER_EDITOR_KIND,
        required "text": PROMPT_TEXT,
    }
);
def!(
    INTERACTION_ANSWER_TOOL_APPROVAL,
    object! {
        required "kind": INTERACTION_ANSWER_TOOL_APPROVAL_KIND,
        required "optionId": ID,
    }
);
def!(
    INTERACTION_ANSWER_DEPENDENCY,
    object! {
        required "kind": INTERACTION_ANSWER_DEPENDENCY_KIND,
        required "approved": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    }
);
def!(
    INTERACTION_CANCELLATION_REASON,
    Schema::default(),
    choices = Some(vec![
        json!("user"),
        json!("abort"),
        json!("timeout"),
        json!("unsupported"),
        json!("drain"),
        json!("restart")
    ]),
);
def!(
    INTERACTION_REQUEST_SELECT,
    object! {
        required "kind": INTERACTION_ANSWER_SELECT_KIND,
        required "title": UI_FALLBACK,
        required "choices": INTERACTION_REQUEST_SELECT_CHOICES,
        required "multiple": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    }
);
def!(
    INTERACTION_REQUEST_CONFIRM,
    object! {
        required "kind": INTERACTION_ANSWER_CONFIRM_KIND,
        required "title": UI_FALLBACK,
        required "message": PROMPT_TEXT,
    }
);
def!(
    INTERACTION_REQUEST_INPUT,
    object! {
        required "kind": INTERACTION_ANSWER_INPUT_KIND,
        required "title": UI_FALLBACK,
        optional "placeholder": PROMPT_TEXT,
        optional "initialValue": PROMPT_TEXT,
    }
);
def!(
    INTERACTION_REQUEST_EDITOR,
    object! {
        required "kind": INTERACTION_ANSWER_EDITOR_KIND,
        required "title": UI_FALLBACK,
        required "initialValue": PROMPT_TEXT,
    }
);
def!(
    INTERACTION_REQUEST_TOOL_APPROVAL,
    object! {
        required "kind": INTERACTION_ANSWER_TOOL_APPROVAL_KIND,
        required "toolCallId": ID,
        required "toolName": ID,
        required "summary": PROMPT_TEXT,
        required "options": INTERACTION_REQUEST_SELECT_CHOICES,
    }
);
def!(
    INTERACTION_REQUEST_DEPENDENCY,
    object! {
        required "kind": INTERACTION_ANSWER_DEPENDENCY_KIND,
        required "dependency": ID,
        required "message": PROMPT_TEXT,
    }
);
def!(
    INTERACTION_WAITING,
    object! {
        required "id": ID,
        required "scope": INTERACTION_WAITING_SCOPE,
        required "request": INTERACTION_REQUEST,
        optional "authority": INTERACTION_AUTHORITY,
        optional "deferrable": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "createdAt": COUNTER,
        optional "expiresAt": COUNTER,
        required "state": INTERACTION_WAITING_STATE,
    }
);
def!(
    INTERACTION_DEFERRED,
    object! {
        required "id": ID,
        required "scope": INTERACTION_WAITING_SCOPE,
        required "request": INTERACTION_REQUEST,
        optional "authority": INTERACTION_AUTHORITY,
        optional "deferrable": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "createdAt": COUNTER,
        required "expiresAt": COUNTER,
        required "state": INTERACTION_DEFERRED_STATE,
    }
);
def!(
    INTERACTION_ANSWERED,
    object! {
        required "id": ID,
        required "scope": INTERACTION_WAITING_SCOPE,
        required "request": INTERACTION_REQUEST,
        optional "authority": INTERACTION_AUTHORITY,
        optional "deferrable": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "createdAt": COUNTER,
        optional "expiresAt": COUNTER,
        required "state": INTERACTION_ANSWERED_STATE,
        required "responder": ID,
        required "resolvedAt": COUNTER,
        required "result": INTERACTION_ANSWER,
    }
);
def!(
    INTERACTION_3,
    object! {
        required "id": ID,
        required "scope": INTERACTION_WAITING_SCOPE,
        required "request": INTERACTION_REQUEST,
        optional "authority": INTERACTION_AUTHORITY,
        optional "deferrable": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "createdAt": COUNTER,
        optional "expiresAt": COUNTER,
        required "state": INTERACTION_3_STATE,
        required "resolvedAt": COUNTER,
        required "result": INTERACTION_CANCELLATION,
    }
);
def!(
    KNOWN_SESSION_CHANGE_MESSAGE_COMPLETED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_MESSAGE_COMPLETED_TYPE,
        required "message": MESSAGE,
    }
);
def!(
    KNOWN_SESSION_CHANGE_TOOL_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_TOOL_UPDATED_TYPE,
        required "tool": TOOL_STATE,
    }
);
def!(
    KNOWN_SESSION_CHANGE_RUN_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_RUN_UPDATED_TYPE,
        required "run": RUN,
    }
);
def!(
    KNOWN_SESSION_CHANGE_QUEUE_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_QUEUE_UPDATED_TYPE,
        required "queue": SESSION_SNAPSHOT_QUEUE,
    }
);
def!(
    KNOWN_SESSION_CHANGE_INTERACTION_REQUESTED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_INTERACTION_REQUESTED_TYPE,
        required "interaction": INTERACTION,
    }
);
def!(
    KNOWN_SESSION_CHANGE_INTERACTION_RESOLVED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_INTERACTION_RESOLVED_TYPE,
        required "interaction": INTERACTION,
    }
);
def!(
    KNOWN_SESSION_CHANGE_METADATA_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_METADATA_UPDATED_TYPE,
        required "title": PROMPT_TEXT,
        required "state": SESSION_SNAPSHOT_STATE,
        required "residency": SESSION_SNAPSHOT_RESIDENCY,
    }
);
def!(
    KNOWN_SESSION_CHANGE_MODEL_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_MODEL_UPDATED_TYPE,
        required "model": MODEL,
        required "thinking": THINKING,
    }
);
def!(
    KNOWN_SESSION_CHANGE_BRANCH_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_BRANCH_UPDATED_TYPE,
        required "branch": ID,
        required "history": HISTORY_PAGE,
    }
);
def!(
    KNOWN_SESSION_CHANGE_POLICY_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_POLICY_UPDATED_TYPE,
        required "policy": POLICY,
    }
);
def!(
    KNOWN_SESSION_CHANGE_CHILD_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_CHILD_UPDATED_TYPE,
        required "child": CHILD,
    }
);
def!(
    KNOWN_SESSION_CHANGE_EXECUTIONS_CHANGED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_EXECUTIONS_CHANGED_TYPE,
        required "generation": SESSION_SNAPSHOT_EXECUTIONS_GENERATION,
    }
);
def!(
    KNOWN_SESSION_CHANGE_PROCESS_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_PROCESS_UPDATED_TYPE,
        required "process": PROCESS,
    }
);
def!(
    KNOWN_SESSION_CHANGE_TASKS_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_TASKS_UPDATED_TYPE,
    }
);
def!(
    KNOWN_SESSION_CHANGE_PRESENTATION_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_PRESENTATION_UPDATED_TYPE,
        required "presentation": PRESENTATION,
    }
);
def!(
    KNOWN_SESSION_CHANGE_PRESENTATION_REMOVED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_PRESENTATION_REMOVED_TYPE,
        required "id": ID,
    }
);
def!(
    KNOWN_SESSION_CHANGE_CATALOG_UPDATED,
    object! {
        required "type": KNOWN_SESSION_CHANGE_CATALOG_UPDATED_TYPE,
        required "catalog": CATALOG,
    }
);
def!(
    KNOWN_SESSION_CHANGE_STREAM_COMPLETION_ONLY,
    object! {
        required "type": KNOWN_SESSION_CHANGE_STREAM_COMPLETION_ONLY_TYPE,
        required "stream": COMPLETION_ONLY_STREAM,
    }
);
def!(
    MESSAGE_ROLE,
    Schema::default(),
    choices = Some(vec![
        json!("user"),
        json!("assistant"),
        json!("tool"),
        json!("system"),
        json!("custom")
    ]),
);
def!(
    MESSAGE_CONTENT,
    kind("array"),
    items = Some(Arc::clone(&CONTENT))
);
def!(
    ORIGIN_0,
    object! {
        required "kind": CLIENT_KIND,
        required "attachment": ID,
    }
);
def!(
    ORIGIN_AUTOMATION,
    object! {
        required "kind": ORIGIN_AUTOMATION_KIND,
        required "source": AUTOMATION_SOURCE,
        optional "parentRunId": ID,
    }
);
def!(
    ORIGIN_WEB,
    object! {
        required "kind": ORIGIN_WEB_KIND,
        required "user": ID,
        required "command": ID,
    }
);
def!(
    ORIGIN_CHANNEL,
    object! {
        required "kind": ORIGIN_CHANNEL_KIND,
        required "provider": CHANNEL_PROVIDER,
        optional "user": ID,
        required "command": ID,
    }
);
def!(PAGE_REQUEST_LIMIT, kind("integer"), minimum = Some(1_f64));
def!(
    POLICY_EFFECTIVE,
    Schema::default(),
    choices = Some(vec![json!("host-default"), json!("acp-strict")])
);
def!(
    PRESENTATION_EVENT_PRESENTATION_EVENT,
    object! {
        required "sequence": COUNTER,
        required "data": JSON_VALUE,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    PRESENTATION_NOTIFICATION,
    object! {
        required "id": ID,
        required "kind": PRESENTATION_NOTIFICATION_KIND,
        required "level": UI_STATUS_SEVERITY,
        required "text": PROMPT_TEXT,
    },
    max_encoded_bytes = Some(65536)
);
def!(
    PRESENTATION_TITLE,
    object! {
        required "id": ID,
        required "kind": PRESENTATION_TITLE_KIND,
        required "text": PROMPT_TEXT,
    },
    max_encoded_bytes = Some(65536)
);
def!(
    PRESENTATION_WIDGET,
    object! {
        required "id": ID,
        required "kind": PRESENTATION_WIDGET_KIND,
        required "text": PROMPT_TEXT,
        optional "placement": PRESENTATION_WIDGET_PLACEMENT,
    },
    max_encoded_bytes = Some(65536)
);
def!(
    PRESENTATION_MESSAGE_DISPLAY,
    object! {
        required "id": ID,
        required "kind": PRESENTATION_MESSAGE_DISPLAY_KIND,
        required "data": ACTIVE_MESSAGE_DISPLAY,
    }
);
def!(
    PROCESS_KIND,
    Schema::default(),
    choices = Some(vec![json!("foreground"), json!("detached"), json!("pty")])
);
def!(
    PROCESS_STATE,
    Schema::default(),
    choices = Some(vec![
        json!("running"),
        json!("exited"),
        json!("missing"),
        json!("interrupted")
    ]),
);
def!(PROCESS_EXIT_CODE, kind("integer"));
def!(
    PROMPT_ATTACHMENT_TEXT,
    object! {
        required "type": CONTENT_TEXT_TYPE,
        required "text": PROMPT_TEXT,
        optional "name": EXECUTION_LABEL,
    }
);
def!(
    PROMPT_ATTACHMENT_IMAGE,
    object! {
        required "type": PROMPT_ATTACHMENT_IMAGE_TYPE,
        required "mimeType": PROMPT_ATTACHMENT_IMAGE_MIME_TYPE,
        required "data": PROMPT_TEXT,
        optional "name": EXECUTION_LABEL,
    }
);
def!(
    PROMPT_ATTACHMENT_RESOURCE_LINK,
    object! {
        required "type": PROMPT_ATTACHMENT_RESOURCE_LINK_TYPE,
        required "uri": UI_FALLBACK,
        optional "name": EXECUTION_LABEL,
        optional "mimeType": EXECUTION_LABEL,
        optional "description": PROMPT_TEXT,
    }
);
def!(
    PUBLISHED_PROCESS_COMMAND,
    kind("string"),
    min_length = Some(0),
    max_length = Some(1024),
    max_bytes = Some(1024)
);
def!(
    PUBLISHED_SESSION_RUN_STATE,
    Schema::default(),
    choices = Some(vec![
        json!("idle"),
        json!("running"),
        json!("waiting"),
        json!("cancelling"),
        json!("interrupted")
    ]),
);
def!(
    PUBLISHED_SESSION_SKILLS,
    kind("array"),
    items = Some(Arc::clone(&PUBLISHED_SKILL)),
    max_items = Some(256)
);
def!(
    PUBLISHED_SESSION_PROCESSES,
    kind("array"),
    items = Some(Arc::clone(&PUBLISHED_PROCESS)),
    max_items = Some(256)
);
def!(
    PUBLISHED_SESSION_TASKS,
    kind("array"),
    items = Some(Arc::clone(&PUBLISHED_TASK)),
    max_items = Some(256)
);
def!(
    PUBLISHED_SKILL_PATH,
    kind("string"),
    min_length = Some(1),
    max_length = Some(512),
    max_bytes = Some(512)
);
def!(
    PUBLISHED_SKILL_SCOPE,
    Schema::default(),
    choices = Some(vec![json!("project"), json!("user"), json!("temporary")]),
);
def!(
    PUBLISHED_TASK_DETAIL_DESCRIPTION,
    kind("string"),
    min_length = Some(1),
    max_length = Some(16000),
    max_bytes = Some(16000),
);
def!(
    PUBLISHED_TASK_DETAIL_NOTES,
    kind("string"),
    min_length = Some(1),
    max_length = Some(32000),
    max_bytes = Some(32000),
);
def!(
    PUBLISHED_TASK_DETAIL_BLOCKED_REASON,
    kind("string"),
    min_length = Some(1),
    max_length = Some(8000),
    max_bytes = Some(8000),
);
def!(
    PUBLISHED_TASK_DETAILS_TASKS,
    kind("array"),
    items = Some(Arc::clone(&PUBLISHED_TASK_DETAIL)),
    min_items = Some(1),
    max_items = Some(256),
);
def!(
    PUBLISHED_TASK_TITLE,
    kind("string"),
    min_length = Some(1),
    max_length = Some(200),
    max_bytes = Some(800)
);
def!(
    PUBLISHED_TASK_STATUS,
    Schema::default(),
    choices = Some(vec![
        json!("pending"),
        json!("in_progress"),
        json!("blocked"),
        json!("completed"),
        json!("cancelled")
    ]),
);
def!(
    PUBLISHED_TASK_BLOCKED_BY,
    kind("array"),
    items = Some(Arc::clone(&ID)),
    max_items = Some(32)
);
def!(
    PUBLISHED_TASK_PRIORITY,
    kind("integer"),
    minimum = Some(0_f64),
    maximum = Some(4_f64)
);
def!(
    QUEUE_ITEM_KIND,
    Schema::default(),
    choices = Some(vec![json!("steer"), json!("follow_up")])
);
def!(
    REALTIME_NOTIFICATION_COMMAND,
    object! {
        required "event": REALTIME_NOTIFICATION_COMMAND_EVENT,
        required "payload": REALTIME_NOTIFICATION_COMMAND_PAYLOAD,
    }
);
def!(
    REALTIME_NOTIFICATION_EVENTS,
    object! {
        required "event": REALTIME_NOTIFICATION_EVENTS_EVENT,
        required "payload": REALTIME_NOTIFICATION_EVENTS_PAYLOAD,
    }
);
def!(
    REALTIME_NOTIFICATION_OUTCOME,
    object! {
        required "event": REALTIME_NOTIFICATION_OUTCOME_EVENT,
        required "payload": REALTIME_NOTIFICATION_OUTCOME_PAYLOAD,
    }
);
def!(
    REMOTE_COMMAND_OUTCOME_EXPIRED,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "re": ID,
        required "outcome": REMOTE_COMMAND_OUTCOME_EXPIRED_OUTCOME,
    }
);
def!(
    REMOTE_COMMAND_ROW_ID,
    kind("string"),
    pattern = Some(
        "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-7[0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$"
            .into()
    ),
);
def!(
    REMOTE_COMMAND_ROW_CHANNEL,
    object! {
        required "provider": CHANNEL_PROVIDER,
    }
);
def!(
    REMOTE_COMMAND_ROW_AUTOMATION,
    object! {
        required "source": AUTOMATION_SOURCE,
    }
);
def!(
    REMOTE_COMMAND_SESSIONS_CREATE,
    object! {
        required "op": CLIENT_ENVELOPE_SESSIONS_CREATE_OP,
        required "params": REMOTE_COMMAND_SESSIONS_CREATE_PARAMS,
    }
);
def!(
    REMOTE_COMMAND_PROMPT,
    object! {
        required "op": CLIENT_ENVELOPE_PROMPT_OP,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "params": PROMPT,
    }
);
def!(
    REMOTE_COMMAND_STEER,
    object! {
        required "op": CLIENT_ENVELOPE_STEER_OP,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "params": PROMPT,
    }
);
def!(
    REMOTE_COMMAND_FOLLOW_UP,
    object! {
        required "op": CLIENT_ENVELOPE_FOLLOW_UP_OP,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "params": PROMPT,
    }
);
def!(
    REMOTE_COMMAND_COMMAND_INVOKE,
    object! {
        required "op": CLIENT_ENVELOPE_COMMAND_INVOKE_OP,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "params": PARAMS_COMMAND_INVOKE,
    }
);
def!(
    REMOTE_COMMAND_CANCEL,
    object! {
        required "op": CLIENT_ENVELOPE_CANCEL_OP,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "params": PARAMS_CANCEL,
    }
);
def!(
    REMOTE_COMMAND_INTERACTION_ANSWER,
    object! {
        required "op": CLIENT_ENVELOPE_INTERACTION_ANSWER_OP,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "params": PARAMS_INTERACTION_ANSWER,
    }
);
def!(
    REMOTE_COMMAND_SET_MODEL,
    object! {
        required "op": CLIENT_ENVELOPE_SET_MODEL_OP,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "params": MODEL,
    }
);
def!(
    REMOTE_COMMAND_SET_THINKING,
    object! {
        required "op": CLIENT_ENVELOPE_SET_THINKING_OP,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "params": PARAMS_SET_THINKING,
    }
);
def!(
    REMOTE_COMMAND_COMPACT,
    object! {
        required "op": CLIENT_ENVELOPE_COMPACT_OP,
        required "session": HOST_PAIRING_START_REQUEST_INSTALL_ID,
        required "params": REMOTE_COMMAND_COMPACT_PARAMS,
    }
);
def!(
    REMOTE_CONFIGURE_PARAMS_LOGIN,
    object! {
        required "action": REMOTE_CONFIGURE_PARAMS_LOGIN_ACTION,
        optional "apiUrl": REMOTE_CONFIGURE_PARAMS_LOGIN_API_URL,
    }
);
def!(
    REMOTE_CONFIGURE_PARAMS_LOGOUT,
    object! {
        required "action": REMOTE_CONFIGURE_PARAMS_LOGOUT_ACTION,
    }
);
def!(
    REMOTE_CONFIGURE_PARAMS_CANCEL_PAIRING,
    object! {
        required "action": REMOTE_CONFIGURE_PARAMS_CANCEL_PAIRING_ACTION,
    }
);
def!(
    REMOTE_CONFIGURE_PARAMS_SHARE,
    object! {
        required "action": REMOTE_CONFIGURE_PARAMS_SHARE_ACTION,
        required "share": REMOTE_STATUS_SHARE,
    }
);
def!(
    REMOTE_CONFIGURE_PARAMS_OPEN_PROJECT,
    object! {
        required "action": REMOTE_CONFIGURE_PARAMS_OPEN_PROJECT_ACTION,
        required "path": ABSOLUTE_PATH,
        optional "name": AUTOMATION_SOURCE,
    }
);
def!(
    REMOTE_CONFIGURE_PARAMS_CLOSE_PROJECT,
    object! {
        required "action": REMOTE_CONFIGURE_PARAMS_CLOSE_PROJECT_ACTION,
        required "id": ID,
    }
);
def!(
    REMOTE_STATUS_SHARE,
    Schema::default(),
    choices = Some(vec![json!("all"), json!("on-request")])
);
def!(
    REMOTE_STATUS_STATE,
    Schema::default(),
    choices = Some(vec![
        json!("off"),
        json!("connecting"),
        json!("connected"),
        json!("offline"),
        json!("stopped")
    ]),
);
def!(
    REMOTE_STATUS_REASON,
    Schema::default(),
    choices = Some(vec![
        json!("invalid_pat"),
        json!("not_a_member"),
        json!("host_revoked"),
        json!("unsupported_schema"),
        json!("rate_limited"),
        json!("unavailable"),
        json!("pairing_denied"),
        json!("pairing_expired")
    ]),
);
def!(
    REMOTE_STATUS_PAIRING,
    object! {
        required "userCode": HOST_PAIRING_START_RESPONSE_USER_CODE,
        required "verificationUri": HOST_PAIRING_START_RESPONSE_VERIFICATION_URI,
        required "verificationUriComplete": HOST_PAIRING_START_RESPONSE_VERIFICATION_URI,
        required "expiresAt": COUNTER,
    }
);
def!(
    REMOTE_STATUS_HOST,
    object! {
        required "id": HOST_PAIRING_START_REQUEST_INSTALL_ID,
    }
);
def!(
    REMOTE_STATUS_API_URL,
    kind("string"),
    min_length = Some(1),
    max_length = Some(2048),
    max_bytes = Some(2048),
    pattern = Some("^https?://[^\\s/?#@]+$".into()),
);
def!(
    REMOTE_STATUS_PROJECTS,
    kind("array"),
    items = Some(Arc::clone(&HOST_PROJECT))
);
def!(
    RESPONSE_ACCEPTED,
    object! {
        required "v": CONTROL_RESPONSE_CONTROL,
        required "re": ID,
        required "outcome": ACCEPTED_RESPONSE_HEADER_OUTCOME,
        required "result": RESPONSE_ACCEPTED_RESULT,
    }
);
def!(
    SESSION_COMMAND_ATTACH,
    object! {
        required "op": CLIENT_ENVELOPE_ATTACH_OP,
        required "params": PARAMS_ATTACH,
    }
);
def!(
    SESSION_COMMAND_DETACH,
    object! {
        required "op": CLIENT_ENVELOPE_DETACH_OP,
        required "params": PARAMS_DETACH,
    }
);
def!(
    SESSION_COMMAND_CLOSE,
    object! {
        required "op": CLIENT_ENVELOPE_CLOSE_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    SESSION_COMMAND_PROMPT,
    object! {
        required "op": CLIENT_ENVELOPE_PROMPT_OP,
        required "params": PROMPT,
    }
);
def!(
    SESSION_COMMAND_STEER,
    object! {
        required "op": CLIENT_ENVELOPE_STEER_OP,
        required "params": PROMPT,
    }
);
def!(
    SESSION_COMMAND_FOLLOW_UP,
    object! {
        required "op": CLIENT_ENVELOPE_FOLLOW_UP_OP,
        required "params": PROMPT,
    }
);
def!(
    SESSION_COMMAND_CANCEL,
    object! {
        required "op": CLIENT_ENVELOPE_CANCEL_OP,
        required "params": PARAMS_CANCEL,
    }
);
def!(
    SESSION_COMMAND_SET_MODEL,
    object! {
        required "op": CLIENT_ENVELOPE_SET_MODEL_OP,
        required "params": MODEL,
    }
);
def!(
    SESSION_COMMAND_SET_THINKING,
    object! {
        required "op": CLIENT_ENVELOPE_SET_THINKING_OP,
        required "params": PARAMS_SET_THINKING,
    }
);
def!(
    SESSION_COMMAND_COMPACT,
    object! {
        required "op": CLIENT_ENVELOPE_COMPACT_OP,
        required "params": PARAMS_COMPACT,
    }
);
def!(
    SESSION_COMMAND_FORK,
    object! {
        required "op": CLIENT_ENVELOPE_FORK_OP,
        required "params": PARAMS_FORK,
    }
);
def!(
    SESSION_COMMAND_COMMAND_INVOKE,
    object! {
        required "op": CLIENT_ENVELOPE_COMMAND_INVOKE_OP,
        required "params": PARAMS_COMMAND_INVOKE,
    }
);
def!(
    SESSION_COMMAND_INTERACTION_ANSWER,
    object! {
        required "op": CLIENT_ENVELOPE_INTERACTION_ANSWER_OP,
        required "params": PARAMS_INTERACTION_ANSWER,
    }
);
def!(
    SESSION_COMMAND_UI_ACTION,
    object! {
        required "op": CLIENT_ENVELOPE_UI_ACTION_OP,
        required "params": UI_ACTION_REQUEST,
    }
);
def!(
    SESSION_COMMAND_SESSION_REMOTE,
    object! {
        required "op": CLIENT_ENVELOPE_SESSION_REMOTE_OP,
        required "params": PARAMS_SESSION_REMOTE,
    }
);
def!(
    SESSION_COMMAND_SESSION_RENAME,
    object! {
        required "op": CLIENT_ENVELOPE_SESSION_RENAME_OP,
        required "params": PARAMS_SESSION_RENAME,
    }
);
def!(
    SESSION_COMMAND_SESSION_TREE,
    object! {
        required "op": CLIENT_ENVELOPE_SESSION_TREE_OP,
        required "params": PAGE_REQUEST,
    }
);
def!(
    SESSION_COMMAND_SESSION_BRANCH_SELECT,
    object! {
        required "op": CLIENT_ENVELOPE_SESSION_BRANCH_SELECT_OP,
        required "params": PARAMS_SESSION_BRANCH_SELECT,
    }
);
def!(
    SESSION_COMMAND_SESSION_ENTRY_LABEL,
    object! {
        required "op": CLIENT_ENVELOPE_SESSION_ENTRY_LABEL_OP,
        required "params": PARAMS_SESSION_ENTRY_LABEL,
    }
);
def!(
    SESSION_COMMAND_SESSION_CLONE,
    object! {
        required "op": CLIENT_ENVELOPE_SESSION_CLONE_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    SESSION_COMMAND_SESSION_EXPORT,
    object! {
        required "op": CLIENT_ENVELOPE_SESSION_EXPORT_OP,
        required "params": PARAMS_SESSION_EXPORT,
    }
);
def!(
    SESSION_COMMAND_SESSION_DELETE,
    object! {
        required "op": CLIENT_ENVELOPE_SESSION_DELETE_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    SESSION_COMMAND_SESSION_HISTORY,
    object! {
        required "op": CLIENT_ENVELOPE_SESSION_HISTORY_OP,
        required "params": PARAMS_SESSION_HISTORY,
    }
);
def!(
    SESSION_COMMAND_QUEUE_UPDATE,
    object! {
        required "op": CLIENT_ENVELOPE_QUEUE_UPDATE_OP,
        required "params": PARAMS_QUEUE_UPDATE,
    }
);
def!(
    SESSION_COMMAND_QUEUE_CLEAR,
    object! {
        required "op": CLIENT_ENVELOPE_QUEUE_CLEAR_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    SESSION_COMMAND_SHELL_EXECUTE,
    object! {
        required "op": CLIENT_ENVELOPE_SHELL_EXECUTE_OP,
        required "params": PARAMS_SHELL_EXECUTE,
    }
);
def!(
    SESSION_COMMAND_CONFIG_GET,
    object! {
        required "op": CLIENT_ENVELOPE_CONFIG_GET_OP,
        required "params": PARAMS_CONFIG_GET,
    }
);
def!(
    SESSION_COMMAND_CONFIG_SET,
    object! {
        required "op": CLIENT_ENVELOPE_CONFIG_SET_OP,
        required "params": PARAMS_CONFIG_SET,
    }
);
def!(
    SESSION_COMMAND_SESSION_RELOAD,
    object! {
        required "op": CLIENT_ENVELOPE_SESSION_RELOAD_OP,
        required "params": PARAMS_HOST_STATUS,
    }
);
def!(
    SESSION_COMMAND_PROCESSES_LIST,
    object! {
        required "op": CLIENT_ENVELOPE_PROCESSES_LIST_OP,
        required "params": PARAMS_PROCESSES_LIST,
    }
);
def!(
    SESSION_COMMAND_PROCESSES_READ,
    object! {
        required "op": CLIENT_ENVELOPE_PROCESSES_READ_OP,
        required "params": PARAMS_PROCESSES_READ,
    }
);
def!(
    SESSION_COMMAND_PROCESSES_WRITE,
    object! {
        required "op": CLIENT_ENVELOPE_PROCESSES_WRITE_OP,
        required "params": PARAMS_PROCESSES_WRITE,
    }
);
def!(
    SESSION_COMMAND_PROCESSES_STOP,
    object! {
        required "op": CLIENT_ENVELOPE_PROCESSES_STOP_OP,
        required "params": PARAMS_PROCESSES_STOP,
    }
);
def!(
    SESSION_COMMAND_EXECUTIONS_LIST,
    object! {
        required "op": CLIENT_ENVELOPE_EXECUTIONS_LIST_OP,
        required "params": PARAMS_EXECUTIONS_LIST,
    }
);
def!(
    SESSION_COMMAND_EXECUTIONS_READ,
    object! {
        required "op": CLIENT_ENVELOPE_EXECUTIONS_READ_OP,
        required "params": PARAMS_EXECUTIONS_READ,
    }
);
def!(
    SESSION_COMMAND_EXECUTIONS_STEER,
    object! {
        required "op": CLIENT_ENVELOPE_EXECUTIONS_STEER_OP,
        required "params": PARAMS_EXECUTIONS_STEER,
    }
);
def!(
    SESSION_COMMAND_EXECUTIONS_CANCEL,
    object! {
        required "op": CLIENT_ENVELOPE_EXECUTIONS_CANCEL_OP,
        required "params": PARAMS_EXECUTIONS_CANCEL,
    }
);
def!(
    SESSIONS_PAGE_ENTRIES,
    kind("array"),
    items = Some(Arc::clone(&SESSION_SUMMARY))
);
def!(
    SETUP_CATALOG_PROVIDERS,
    kind("array"),
    items = Some(Arc::clone(&SETUP_CATALOG_PROVIDERS_ITEMS))
);
def!(
    SETUP_CATALOG_CREDENTIALS,
    kind("array"),
    items = Some(Arc::clone(&SETUP_CATALOG_CREDENTIALS_ITEMS))
);
def!(
    SETUP_CATALOG_DEPENDENCIES,
    kind("array"),
    items = Some(Arc::clone(&SETUP_CATALOG_DEPENDENCIES_ITEMS))
);
def!(
    SETUP_JOB_KIND,
    Schema::default(),
    choices = Some(vec![json!("login"), json!("logout"), json!("dependencies")])
);
def!(
    SETUP_JOB_STATE,
    Schema::default(),
    choices = Some(vec![
        json!("running"),
        json!("waiting"),
        json!("cancelling"),
        json!("completed"),
        json!("cancelled"),
        json!("failed")
    ]),
);
def!(
    SETUP_JOB_LINKS,
    kind("array"),
    items = Some(Arc::clone(&SETUP_JOB_LINKS_ITEMS))
);
def!(
    SETUP_PROMPT_INPUT,
    object! {
        required "id": ID,
        required "kind": INTERACTION_ANSWER_INPUT_KIND,
        required "message": UI_FALLBACK,
        required "secret": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "placeholder": PROMPT_TEXT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_PROMPT_SELECT,
    object! {
        required "id": ID,
        required "kind": INTERACTION_ANSWER_SELECT_KIND,
        required "message": UI_FALLBACK,
        required "choices": SETUP_PROMPT_SELECT_CHOICES,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_START_LOGOUT,
    object! {
        required "kind": REMOTE_CONFIGURE_PARAMS_LOGOUT_ACTION,
        required "provider": ID,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_START_LOGIN,
    object! {
        required "kind": REMOTE_CONFIGURE_PARAMS_LOGIN_ACTION,
        required "provider": ID,
        required "method": SETUP_START_LOGIN_METHOD,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_START_DEPENDENCIES,
    object! {
        required "kind": SETUP_START_DEPENDENCIES_KIND,
        required "choices": SETUP_START_DEPENDENCIES_CHOICES,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    STORED_REQUEST_RECORD_STATE,
    union![
        STORED_REQUEST_RECORD_STATE_INTENT,
        STORED_REQUEST_RECORD_STATE_DISPATCHED,
        STORED_REQUEST_RECORD_STATE_TERMINAL,
    ]
);
def!(
    SUBSCRIPTION_USAGE_LABEL,
    kind("string"),
    min_length = Some(1),
    max_length = Some(128),
    max_bytes = Some(128),
    pattern = Some("^[^\u{0000}-\u{001f}\u{007f}-\u{009f}]+$".into()),
);
def!(
    SUBSCRIPTION_USAGE_WINDOWS,
    kind("array"),
    items = Some(Arc::clone(&SUBSCRIPTION_USAGE_WINDOW)),
    max_items = Some(16),
);
def!(
    SUBSCRIPTION_USAGE_ERROR,
    object! {
        required "code": SUBSCRIPTION_USAGE_ERROR_CODE,
        optional "httpStatus": SUBSCRIPTION_USAGE_ERROR_HTTP_STATUS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SUBSCRIPTION_USAGE_WINDOW_USED_PERCENT,
    kind("number"),
    minimum = Some(0_f64),
    maximum = Some(100_f64)
);
def!(
    SUBSCRIPTION_USAGE_WINDOW_RESET_AT,
    kind("string"),
    max_length = Some(32),
    pattern = Some("^(?:\\d{4}|[+-]\\d{6})-\\d{2}-\\d{2}T\\d{2}:\\d{2}:\\d{2}\\.\\d{3}Z$".into()),
);
def!(
    TEXT_STREAM_EVENT_STREAM,
    object! {
        required "message": ID,
        required "id": ID,
        required "kind": ACTIVE_STREAM_KIND,
        required "offset": COUNTER,
    }
);
def!(
    TOOL_CATALOG_ENTRY_PROVENANCE,
    Schema::default(),
    choices = Some(vec![json!("builtin"), json!("external")])
);
def!(
    TOOL_DISPLAY_KIND,
    kind("string"),
    literal = Some(json!("tool"))
);
def!(
    TOOL_STATE_STATE,
    Schema::default(),
    choices = Some(vec![
        json!("running"),
        json!("completed"),
        json!("failed"),
        json!("interrupted")
    ]),
);
def!(
    TOOL_STATE_OUTPUT,
    kind("string"),
    min_length = Some(0),
    max_length = Some(65536),
    max_bytes = Some(65536)
);
def!(
    TREE_PAGE_ENTRIES,
    kind("array"),
    items = Some(Arc::clone(&TREE_PAGE_ENTRIES_ITEMS))
);
def!(
    UI_ACTION_REQUEST_OUTCOME,
    Schema::default(),
    choices = Some(vec![json!("submit"), json!("cancel")])
);
def!(
    UI_ACTION_TARGET,
    Schema::default(),
    choices = Some(vec![json!("element"), json!("item")])
);
def!(
    UI_DOCUMENT_KIND,
    kind("string"),
    literal = Some(json!("document"))
);
def!(
    UI_DOCUMENT_ACTIONS,
    kind("array"),
    items = Some(Arc::clone(&UI_ACTION))
);
def!(
    UI_FIELD_STRING,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "required": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "kind": UI_FIELD_STRING_KIND,
        required "maxLength": UI_FIELD_STRING_MAX_LENGTH,
        optional "placeholder": PROMPT_TEXT,
        optional "multiline": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_FIELD_BOOLEAN,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "required": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "kind": UI_FIELD_BOOLEAN_KIND,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_FIELD_NUMBER,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "required": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "kind": UI_FIELD_NUMBER_KIND,
        optional "minimum": UI_FIELD_NUMBER_MINIMUM,
        optional "maximum": UI_FIELD_NUMBER_MINIMUM,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_FIELD_ENUM,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "required": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "kind": UI_FIELD_ENUM_KIND,
        required "options": UI_FIELD_ENUM_OPTIONS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_FIELD_MULTI_SELECT,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "required": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "kind": UI_FIELD_MULTI_SELECT_KIND,
        required "options": UI_FIELD_ENUM_OPTIONS,
        required "maxSelections": UI_FIELD_MULTI_SELECT_MAX_SELECTIONS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_FORM_ANSWER_KIND,
    kind("string"),
    literal = Some(json!("form"))
);
def!(
    UI_FORM_ACTIONS,
    kind("array"),
    items = Some(Arc::clone(&UI_ACTION)),
    min_items = Some(1)
);
def!(
    UI_INPUT_FIELDS,
    kind("array"),
    items = Some(Arc::clone(&UI_FIELD))
);
def!(
    UI_PROGRESS_KIND,
    kind("string"),
    literal = Some(json!("progress"))
);
def!(
    UI_PROGRESS_STATE,
    Schema::default(),
    choices = Some(vec![
        json!("running"),
        json!("completed"),
        json!("failed"),
        json!("cancelled")
    ]),
);
def!(
    UI_PROGRESS_FRACTION,
    kind("number"),
    minimum = Some(0_f64),
    maximum = Some(1_f64)
);
def!(
    UI_STATUS_KIND,
    kind("string"),
    literal = Some(json!("status"))
);
def!(
    UI_STATUS_SEVERITY,
    Schema::default(),
    choices = Some(vec![json!("info"), json!("warning"), json!("error")])
);
def!(
    UI_STATUS_VALUE_TEXT,
    object! {
        required "kind": CONTENT_TEXT_TYPE,
        required "text": PROMPT_TEXT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_STATUS_VALUE_TOKENS,
    object! {
        required "kind": UI_STATUS_VALUE_TOKENS_KIND,
        required "value": COUNTER,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_STATUS_VALUE_PERCENT,
    object! {
        required "kind": UI_STATUS_VALUE_PERCENT_KIND,
        required "value": SUBSCRIPTION_USAGE_WINDOW_USED_PERCENT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_STATUS_VALUE_MONEY,
    object! {
        required "kind": UI_STATUS_VALUE_MONEY_KIND,
        required "value": EXECUTION_USAGE_COST,
        required "currency": UI_STATUS_VALUE_MONEY_CURRENCY,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_STATUS_VALUE_DURATION,
    object! {
        required "kind": UI_STATUS_VALUE_DURATION_KIND,
        required "milliseconds": COUNTER,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_VALUES_ENTRY,
    union![
        PROMPT_TEXT,
        UI_FIELD_NUMBER_MINIMUM,
        CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        CONFIG_VALUES_SCOPED_MODELS,
    ]
);
def!(UI_VIEW_KIND, kind("string"), literal = Some(json!("view")));
def!(
    UI_VIEW_FIELDS,
    kind("array"),
    items = Some(Arc::clone(&UI_VIEW_FIELDS_ITEMS))
);
def!(
    UI_VIEW_ITEMS,
    kind("array"),
    items = Some(Arc::clone(&UI_VIEW_ITEMS_ITEMS))
);
def!(
    UI_VIEW_QUERY,
    object! {
        required "actionId": ID,
        required "values": UI_VALUES,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_VIEW_PAGING,
    object! {
        optional "previousActionId": ID,
        optional "nextActionId": ID,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UNKNOWN_SESSION_CHANGE_TYPE,
    kind("string"),
    min_length = Some(1),
    max_length = Some(128),
    pattern = Some("^(?!(?:message\\.completed|tool\\.updated|run\\.updated|queue\\.updated|interaction\\.requested|interaction\\.resolved|metadata\\.updated|model\\.updated|branch\\.updated|policy\\.updated|child\\.updated|executions\\.changed|process\\.updated|tasks\\.updated|presentation\\.updated|presentation\\.removed|catalog\\.updated|stream\\.completion_only)$).+$".into()),
);
def!(
    USER_CANCELLATION_REASON,
    kind("string"),
    literal = Some(json!("user"))
);
def!(
    ACCEPTED_RESPONSE_HEADER_OUTCOME,
    kind("string"),
    literal = Some(json!("accepted"))
);
def!(
    REJECTED_RESPONSE_OUTCOME,
    Schema::default(),
    choices = Some(vec![json!("rejected"), json!("indeterminate")])
);
def!(
    UNKNOWN_PRESENTATION_KIND,
    kind("string"),
    min_length = Some(1),
    max_length = Some(128),
    pattern = Some("^(?!(?:notification|status|title|widget|message_display|progress|document|view)$)[a-z][a-z0-9._@-]*$".into()),
);
def!(
    PARAMS_SESSIONS_CREATE_REQUIRE_POLICY,
    kind("string"),
    literal = Some(json!("acp-strict"))
);
def!(
    PARAMS_SESSIONS_CREATE_EXTENSIONS,
    kind("array"),
    items = Some(Arc::clone(&ABSOLUTE_PATH)),
    unique_items = true
);
def!(
    PARAMS_SESSIONS_CREATE_INSTRUCTIONS,
    kind("string"),
    min_length = Some(1),
    max_length = Some(16384),
    max_bytes = Some(16384),
);
def!(
    RESULT_STEER_0,
    object! {
        required "itemId": ID,
        optional "status": RESULT_STEER_0_STATUS,
    }
);
def!(
    RESULT_STEER_HANDLED,
    object! {
        required "status": RESULT_STEER_HANDLED_STATUS,
        optional "itemId": RESULT_STEER_0_STATUS,
    }
);
def!(
    PARAMS_FORK_FROM,
    union![PARAMS_FORK_FROM_ENTRY, PARAMS_FORK_FROM_POSITION,]
);
def!(
    RESULT_COMMAND_INVOKE_STATUS,
    Schema::default(),
    choices = Some(vec![
        json!("completed"),
        json!("started"),
        json!("waiting"),
        json!("queued")
    ]),
);
def!(
    PARAMS_INTERACTION_ANSWER_ANSWER,
    union![INTERACTION_ANSWER, USER_CANCELLATION,]
);
def!(
    PARAMS_SESSION_EXPORT_FORMAT,
    Schema::default(),
    choices = Some(vec![json!("html"), json!("jsonl")])
);
def!(
    PARAMS_QUEUE_UPDATE_EDITS,
    kind("array"),
    items = Some(Arc::clone(&PARAMS_QUEUE_UPDATE_EDITS_ITEMS)),
    min_items = Some(1),
);
def!(
    RESULT_QUEUE_CLEAR_STEERING,
    kind("array"),
    items = Some(Arc::clone(&PROMPT_TEXT)),
    max_items = Some(256)
);
def!(
    RESULT_CONFIG_GET_CREDENTIAL_SETUP,
    object! {
        required "provisioningId": ID,
    }
);
def!(
    PARAMS_HOST_SETUP_OPEN_LINK_INDEX,
    kind("integer"),
    minimum = Some(0_f64),
    maximum = Some(15_f64)
);
def!(
    PARAMS_PROCESSES_READ_LIMIT,
    kind("integer"),
    minimum = Some(1_f64),
    maximum = Some(65536_f64)
);
def!(
    RESULT_PROCESSES_READ_DATA,
    kind("string"),
    pattern = Some("^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$".into()),
    max_length = Some(87384),
);
def!(
    PARAMS_PROCESSES_WRITE_DATA,
    kind("string"),
    pattern = Some("^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$".into()),
    max_length = Some(21848),
);
def!(
    RESULT_PROCESSES_WRITE_WRITTEN_BYTES,
    kind("integer"),
    minimum = Some(0_f64),
    maximum = Some(16384_f64)
);
def!(
    PARAMS_PROCESSES_STOP_SIGNAL,
    Schema::default(),
    choices = Some(vec![json!("SIGTERM"), json!("SIGKILL")])
);
def!(
    RESULT_HOST_LOGS_ENTRIES,
    kind("array"),
    items = Some(Arc::clone(&RESULT_HOST_LOGS_ENTRIES_ITEMS))
);
def!(
    ASSISTANT_DISPLAY_USAGE_COST,
    object! {
        required "input": EXECUTION_USAGE_COST,
        required "output": EXECUTION_USAGE_COST,
        required "cacheRead": EXECUTION_USAGE_COST,
        required "cacheWrite": EXECUTION_USAGE_COST,
        required "total": EXECUTION_USAGE_COST,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    CATALOG_MODELS_ITEMS,
    object! {
        required "provider": ID,
        required "id": ID,
        required "label": PROMPT_TEXT,
        required "thinking": CATALOG_MODELS_ITEMS_THINKING,
    }
);
def!(
    CLIENT_ENVELOPE_HOST_STATUS_OP,
    kind("string"),
    literal = Some(json!("host.status"))
);
def!(
    CLIENT_ENVELOPE_REMOTE_STATUS_OP,
    kind("string"),
    literal = Some(json!("remote.status"))
);
def!(
    CLIENT_ENVELOPE_REMOTE_CONFIGURE_OP,
    kind("string"),
    literal = Some(json!("remote.configure"))
);
def!(
    CLIENT_ENVELOPE_SESSIONS_LIST_OP,
    kind("string"),
    literal = Some(json!("sessions.list"))
);
def!(
    CLIENT_ENVELOPE_SESSIONS_CREATE_OP,
    kind("string"),
    literal = Some(json!("sessions.create"))
);
def!(
    CLIENT_ENVELOPE_ATTACH_OP,
    kind("string"),
    literal = Some(json!("attach"))
);
def!(
    CLIENT_ENVELOPE_DETACH_OP,
    kind("string"),
    literal = Some(json!("detach"))
);
def!(
    CLIENT_ENVELOPE_CLOSE_OP,
    kind("string"),
    literal = Some(json!("close"))
);
def!(
    CLIENT_ENVELOPE_PROMPT_OP,
    kind("string"),
    literal = Some(json!("prompt"))
);
def!(
    CLIENT_ENVELOPE_STEER_OP,
    kind("string"),
    literal = Some(json!("steer"))
);
def!(
    CLIENT_ENVELOPE_FOLLOW_UP_OP,
    kind("string"),
    literal = Some(json!("follow_up"))
);
def!(
    CLIENT_ENVELOPE_CANCEL_OP,
    kind("string"),
    literal = Some(json!("cancel"))
);
def!(
    CLIENT_ENVELOPE_SET_MODEL_OP,
    kind("string"),
    literal = Some(json!("set_model"))
);
def!(
    CLIENT_ENVELOPE_SET_THINKING_OP,
    kind("string"),
    literal = Some(json!("set_thinking"))
);
def!(
    CLIENT_ENVELOPE_COMPACT_OP,
    kind("string"),
    literal = Some(json!("compact"))
);
def!(
    CLIENT_ENVELOPE_FORK_OP,
    kind("string"),
    literal = Some(json!("fork"))
);
def!(
    CLIENT_ENVELOPE_COMMAND_INVOKE_OP,
    kind("string"),
    literal = Some(json!("command.invoke"))
);
def!(
    CLIENT_ENVELOPE_INTERACTION_ANSWER_OP,
    kind("string"),
    literal = Some(json!("interaction.answer"))
);
def!(
    CLIENT_ENVELOPE_UI_ACTION_OP,
    kind("string"),
    literal = Some(json!("ui.action"))
);
def!(
    CLIENT_ENVELOPE_SESSION_REMOTE_OP,
    kind("string"),
    literal = Some(json!("session.remote"))
);
def!(
    CLIENT_ENVELOPE_SESSION_RENAME_OP,
    kind("string"),
    literal = Some(json!("session.rename"))
);
def!(
    CLIENT_ENVELOPE_SESSION_TREE_OP,
    kind("string"),
    literal = Some(json!("session.tree"))
);
def!(
    CLIENT_ENVELOPE_SESSION_BRANCH_SELECT_OP,
    kind("string"),
    literal = Some(json!("session.branch.select"))
);
def!(
    CLIENT_ENVELOPE_SESSION_ENTRY_LABEL_OP,
    kind("string"),
    literal = Some(json!("session.entry.label"))
);
def!(
    CLIENT_ENVELOPE_SESSION_CLONE_OP,
    kind("string"),
    literal = Some(json!("session.clone"))
);
def!(
    CLIENT_ENVELOPE_SESSION_IMPORT_OP,
    kind("string"),
    literal = Some(json!("session.import"))
);
def!(
    CLIENT_ENVELOPE_SESSION_EXPORT_OP,
    kind("string"),
    literal = Some(json!("session.export"))
);
def!(
    CLIENT_ENVELOPE_SESSION_DELETE_OP,
    kind("string"),
    literal = Some(json!("session.delete"))
);
def!(
    CLIENT_ENVELOPE_SESSION_HISTORY_OP,
    kind("string"),
    literal = Some(json!("session.history"))
);
def!(
    CLIENT_ENVELOPE_QUEUE_UPDATE_OP,
    kind("string"),
    literal = Some(json!("queue.update"))
);
def!(
    CLIENT_ENVELOPE_QUEUE_CLEAR_OP,
    kind("string"),
    literal = Some(json!("queue.clear"))
);
def!(
    CLIENT_ENVELOPE_SHELL_EXECUTE_OP,
    kind("string"),
    literal = Some(json!("shell.execute"))
);
def!(
    CLIENT_ENVELOPE_CONFIG_GET_OP,
    kind("string"),
    literal = Some(json!("config.get"))
);
def!(
    CLIENT_ENVELOPE_CONFIG_SET_OP,
    kind("string"),
    literal = Some(json!("config.set"))
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_STATUS_OP,
    kind("string"),
    literal = Some(json!("host.setup.status"))
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_CATALOG_OP,
    kind("string"),
    literal = Some(json!("host.setup.catalog"))
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_START_OP,
    kind("string"),
    literal = Some(json!("host.setup.start"))
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_READ_OP,
    kind("string"),
    literal = Some(json!("host.setup.read"))
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_ANSWER_OP,
    kind("string"),
    literal = Some(json!("host.setup.answer"))
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_CANCEL_OP,
    kind("string"),
    literal = Some(json!("host.setup.cancel"))
);
def!(
    CLIENT_ENVELOPE_HOST_SETUP_OPEN_LINK_OP,
    kind("string"),
    literal = Some(json!("host.setup.open_link"))
);
def!(
    CLIENT_ENVELOPE_HOST_OPEN_INTERACTION_OP,
    kind("string"),
    literal = Some(json!("host.open_interaction"))
);
def!(
    CLIENT_ENVELOPE_HOST_SUBSCRIPTIONS_OP,
    kind("string"),
    literal = Some(json!("host.subscriptions"))
);
def!(
    CLIENT_ENVELOPE_SESSION_RELOAD_OP,
    kind("string"),
    literal = Some(json!("session.reload"))
);
def!(
    CLIENT_ENVELOPE_PROCESSES_LIST_OP,
    kind("string"),
    literal = Some(json!("processes.list"))
);
def!(
    CLIENT_ENVELOPE_PROCESSES_READ_OP,
    kind("string"),
    literal = Some(json!("processes.read"))
);
def!(
    CLIENT_ENVELOPE_PROCESSES_WRITE_OP,
    kind("string"),
    literal = Some(json!("processes.write"))
);
def!(
    CLIENT_ENVELOPE_PROCESSES_STOP_OP,
    kind("string"),
    literal = Some(json!("processes.stop"))
);
def!(
    CLIENT_ENVELOPE_EXECUTIONS_LIST_OP,
    kind("string"),
    literal = Some(json!("executions.list"))
);
def!(
    CLIENT_ENVELOPE_EXECUTIONS_READ_OP,
    kind("string"),
    literal = Some(json!("executions.read"))
);
def!(
    CLIENT_ENVELOPE_EXECUTIONS_STEER_OP,
    kind("string"),
    literal = Some(json!("executions.steer"))
);
def!(
    CLIENT_ENVELOPE_EXECUTIONS_CANCEL_OP,
    kind("string"),
    literal = Some(json!("executions.cancel"))
);
def!(
    CLIENT_ENVELOPE_HOST_STOP_OP,
    kind("string"),
    literal = Some(json!("host.stop"))
);
def!(
    CLIENT_ENVELOPE_HOST_RESTART_OP,
    kind("string"),
    literal = Some(json!("host.restart"))
);
def!(
    CLIENT_ENVELOPE_HOST_LOGS_OP,
    kind("string"),
    literal = Some(json!("host.logs"))
);
def!(
    CONFIG_VALUES_EXTENSION_CONFIG_ENTRY,
    kind("object"),
    pattern_properties = [("^.*$".into(), Arc::clone(&JSON_VALUE))].into(),
);
def!(
    CONTENT_TEXT_TYPE,
    kind("string"),
    literal = Some(json!("text"))
);
def!(
    CONTENT_THINKING_TYPE,
    kind("string"),
    literal = Some(json!("thinking"))
);
def!(
    CONTENT_TOOL_CALL_TYPE,
    kind("string"),
    literal = Some(json!("tool_call"))
);
def!(
    CONTENT_TOOL_RESULT_TYPE,
    kind("string"),
    literal = Some(json!("tool_result"))
);
def!(
    CONTROL_REQUEST_HOST_STATUS_PARAMS,
    object! {
        required "expected": DAEMON_IDENTITY,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    CONTROL_REQUEST_1_OP,
    Schema::default(),
    choices = Some(vec![json!("host.stop"), json!("host.restart")])
);
def!(
    CONTROL_REQUEST_1_PARAMS,
    object! {
        required "expected": DAEMON_IDENTITY,
        required "mode": HOST_MODE,
        optional "stepTimeoutMs": STEP_TIMEOUT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    DAEMON_TARGET_PRODUCTION_KIND,
    kind("string"),
    literal = Some(json!("production"))
);
def!(
    DAEMON_TARGET_ISOLATED_KIND,
    kind("string"),
    literal = Some(json!("isolated"))
);
def!(
    EXECUTION_RESULT_ERROR,
    kind("string"),
    min_length = Some(0),
    max_length = Some(4096),
    max_bytes = Some(4096)
);
def!(
    EXECUTION_USAGE_COST,
    kind("number"),
    minimum = Some(0_f64),
    maximum = Some(9007199254740991_f64)
);
def!(
    EXTENSION_SETTINGS_ITEMS_FIELDS,
    kind("array"),
    items = Some(Arc::clone(&EXTENSION_SETTINGS_ITEMS_FIELDS_ITEMS))
);
def!(
    HOST_PAIRING_ERROR_SUPPORTED_PROTOCOL,
    kind("array"),
    items = Some(Arc::clone(&COUNTER))
);
def!(
    HOST_STATUS_ACTIVE_WORK_BY_KIND,
    object! {
        required "sessions": COUNTER,
        required "processes": COUNTER,
        required "interactions": COUNTER,
        required "providers": COUNTER,
    }
);
def!(
    HOST_STATUS_SETUP_NEEDS_ITEMS,
    object! {
        required "code": ID,
        required "message": DIAGNOSTIC_TEXT,
        optional "provisioningId": ID,
    }
);
def!(
    HOST_TOKEN_CLAIMS_FELAN_KIND,
    kind("string"),
    literal = Some(json!("host"))
);
def!(
    INTERACTION_ANSWER_SELECT_KIND,
    kind("string"),
    literal = Some(json!("select"))
);
def!(
    INTERACTION_ANSWER_SELECT_CHOICES,
    kind("array"),
    items = Some(Arc::clone(&ID)),
    min_items = Some(1),
    unique_items = true,
);
def!(
    INTERACTION_ANSWER_CONFIRM_KIND,
    kind("string"),
    literal = Some(json!("confirm"))
);
def!(
    INTERACTION_ANSWER_INPUT_KIND,
    kind("string"),
    literal = Some(json!("input"))
);
def!(
    INTERACTION_ANSWER_EDITOR_KIND,
    kind("string"),
    literal = Some(json!("editor"))
);
def!(
    INTERACTION_ANSWER_TOOL_APPROVAL_KIND,
    kind("string"),
    literal = Some(json!("tool_approval"))
);
def!(
    INTERACTION_ANSWER_DEPENDENCY_KIND,
    kind("string"),
    literal = Some(json!("dependency"))
);
def!(
    INTERACTION_REQUEST_SELECT_CHOICES,
    kind("array"),
    items = Some(Arc::clone(&INTERACTION_REQUEST_SELECT_CHOICES_ITEMS)),
    min_items = Some(1),
);
def!(
    INTERACTION_WAITING_SCOPE,
    union![
        INTERACTION_WAITING_SCOPE_HOST,
        INTERACTION_WAITING_SCOPE_SESSION,
    ]
);
def!(
    INTERACTION_WAITING_STATE,
    kind("string"),
    literal = Some(json!("waiting"))
);
def!(
    INTERACTION_DEFERRED_STATE,
    kind("string"),
    literal = Some(json!("deferred"))
);
def!(
    INTERACTION_ANSWERED_STATE,
    kind("string"),
    literal = Some(json!("answered"))
);
def!(
    INTERACTION_3_STATE,
    Schema::default(),
    choices = Some(vec![json!("cancelled"), json!("expired")])
);
def!(
    KNOWN_SESSION_CHANGE_MESSAGE_COMPLETED_TYPE,
    kind("string"),
    literal = Some(json!("message.completed"))
);
def!(
    KNOWN_SESSION_CHANGE_TOOL_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("tool.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_RUN_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("run.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_QUEUE_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("queue.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_INTERACTION_REQUESTED_TYPE,
    kind("string"),
    literal = Some(json!("interaction.requested"))
);
def!(
    KNOWN_SESSION_CHANGE_INTERACTION_RESOLVED_TYPE,
    kind("string"),
    literal = Some(json!("interaction.resolved"))
);
def!(
    KNOWN_SESSION_CHANGE_METADATA_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("metadata.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_MODEL_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("model.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_BRANCH_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("branch.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_POLICY_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("policy.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_CHILD_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("child.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_EXECUTIONS_CHANGED_TYPE,
    kind("string"),
    literal = Some(json!("executions.changed"))
);
def!(
    KNOWN_SESSION_CHANGE_PROCESS_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("process.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_TASKS_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("tasks.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_PRESENTATION_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("presentation.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_PRESENTATION_REMOVED_TYPE,
    kind("string"),
    literal = Some(json!("presentation.removed"))
);
def!(
    KNOWN_SESSION_CHANGE_CATALOG_UPDATED_TYPE,
    kind("string"),
    literal = Some(json!("catalog.updated"))
);
def!(
    KNOWN_SESSION_CHANGE_STREAM_COMPLETION_ONLY_TYPE,
    kind("string"),
    literal = Some(json!("stream.completion_only"))
);
def!(
    ORIGIN_AUTOMATION_KIND,
    kind("string"),
    literal = Some(json!("automation"))
);
def!(
    ORIGIN_WEB_KIND,
    kind("string"),
    literal = Some(json!("web"))
);
def!(
    ORIGIN_CHANNEL_KIND,
    kind("string"),
    literal = Some(json!("channel"))
);
def!(
    PRESENTATION_NOTIFICATION_KIND,
    kind("string"),
    literal = Some(json!("notification"))
);
def!(
    PRESENTATION_TITLE_KIND,
    kind("string"),
    literal = Some(json!("title"))
);
def!(
    PRESENTATION_WIDGET_KIND,
    kind("string"),
    literal = Some(json!("widget"))
);
def!(
    PRESENTATION_WIDGET_PLACEMENT,
    Schema::default(),
    choices = Some(vec![json!("aboveEditor"), json!("belowEditor")]),
);
def!(
    PRESENTATION_MESSAGE_DISPLAY_KIND,
    kind("string"),
    literal = Some(json!("message_display"))
);
def!(
    PROMPT_ATTACHMENT_IMAGE_TYPE,
    kind("string"),
    literal = Some(json!("image"))
);
def!(
    PROMPT_ATTACHMENT_IMAGE_MIME_TYPE,
    Schema::default(),
    choices = Some(vec![
        json!("image/png"),
        json!("image/jpeg"),
        json!("image/gif"),
        json!("image/webp")
    ]),
);
def!(
    PROMPT_ATTACHMENT_RESOURCE_LINK_TYPE,
    kind("string"),
    literal = Some(json!("resource_link"))
);
def!(
    REALTIME_NOTIFICATION_COMMAND_EVENT,
    kind("string"),
    literal = Some(json!("command"))
);
def!(
    REALTIME_NOTIFICATION_COMMAND_PAYLOAD,
    object! {
        required "id": REMOTE_COMMAND_ROW_ID,
        required "op": REMOTE_OPERATION,
    }
);
def!(
    REALTIME_NOTIFICATION_EVENTS_EVENT,
    kind("string"),
    literal = Some(json!("events"))
);
def!(
    REALTIME_NOTIFICATION_EVENTS_PAYLOAD,
    object! {
        required "seq": BOOTSTRAP_HELLO_V,
    }
);
def!(
    REALTIME_NOTIFICATION_OUTCOME_EVENT,
    kind("string"),
    literal = Some(json!("outcome"))
);
def!(
    REALTIME_NOTIFICATION_OUTCOME_PAYLOAD,
    object! {
        required "id": REMOTE_COMMAND_ROW_ID,
        required "state": REALTIME_NOTIFICATION_OUTCOME_PAYLOAD_STATE,
    }
);
def!(
    REMOTE_COMMAND_OUTCOME_EXPIRED_OUTCOME,
    kind("string"),
    literal = Some(json!("expired"))
);
def!(
    REMOTE_COMMAND_SESSIONS_CREATE_PARAMS,
    object! {
        required "project": ID,
        optional "prompt": PROMPT,
        optional "model": MODEL,
        optional "thinking": THINKING,
        optional "instructions": PARAMS_SESSIONS_CREATE_INSTRUCTIONS,
        optional "sessionId": REMOTE_COMMAND_SESSIONS_CREATE_PARAMS_SESSION_ID,
    }
);
def!(
    REMOTE_COMMAND_COMPACT_PARAMS,
    object! {
        optional "instructions": PARAMS_SESSIONS_CREATE_INSTRUCTIONS,
        optional "method": REMOTE_COMMAND_COMPACT_PARAMS_METHOD,
    }
);
def!(
    REMOTE_CONFIGURE_PARAMS_LOGIN_ACTION,
    kind("string"),
    literal = Some(json!("login"))
);
def!(
    REMOTE_CONFIGURE_PARAMS_LOGIN_API_URL,
    kind("string"),
    min_length = Some(1),
    max_length = Some(2048),
    max_bytes = Some(2048),
    pattern = Some("^https?://[^\\s/?#@]+(?:[/?#][^\\s]*)?$".into()),
);
def!(
    REMOTE_CONFIGURE_PARAMS_LOGOUT_ACTION,
    kind("string"),
    literal = Some(json!("logout"))
);
def!(
    REMOTE_CONFIGURE_PARAMS_CANCEL_PAIRING_ACTION,
    kind("string"),
    literal = Some(json!("cancel_pairing"))
);
def!(
    REMOTE_CONFIGURE_PARAMS_SHARE_ACTION,
    kind("string"),
    literal = Some(json!("share"))
);
def!(
    REMOTE_CONFIGURE_PARAMS_OPEN_PROJECT_ACTION,
    kind("string"),
    literal = Some(json!("open_project"))
);
def!(
    REMOTE_CONFIGURE_PARAMS_CLOSE_PROJECT_ACTION,
    kind("string"),
    literal = Some(json!("close_project"))
);
def!(
    RESPONSE_ACCEPTED_RESULT,
    union![
        HELLO_RESULT,
        HOST_STATUS,
        SESSIONS_PAGE,
        REMOTE_STATUS,
        REMOTE_STATUS,
        RESULT_SESSIONS_CREATE,
        RESULT_ATTACH,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        RESULT_PROMPT,
        RESULT_STEER,
        RESULT_STEER,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        RESULT_PROMPT,
        RESULT_SESSIONS_CREATE,
        RESULT_COMMAND_INVOKE,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        TREE_PAGE,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        RESULT_SESSIONS_CREATE,
        RESULT_SESSIONS_CREATE,
        RESULT_SESSION_EXPORT,
        PARAMS_HOST_STATUS,
        HISTORY_PAGE,
        PARAMS_HOST_STATUS,
        RESULT_SHELL_EXECUTE,
        RESULT_QUEUE_CLEAR,
        RESULT_CONFIG_GET,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        PROCESS_PAGE,
        SETUP_CATALOG,
        SETUP_STATUS,
        SETUP_JOB,
        SETUP_JOB,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        PARAMS_HOST_STATUS,
        HOST_SUBSCRIPTIONS,
        HOST_VOICE_MODELS,
        HOST_VOICE_CONNECT_RESULT,
        HOST_VOICE_ROUTE_RESULT,
        RESULT_PROCESSES_READ,
        RESULT_PROCESSES_WRITE,
        PARAMS_HOST_STATUS,
        EXECUTIONS_PAGE,
        EXECUTION,
        EXECUTION,
        EXECUTION,
        RESULT_HOST_STOP,
        RESULT_HOST_STOP,
        RESULT_HOST_LOGS,
    ]
);
def!(
    SETUP_CATALOG_PROVIDERS_ITEMS,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "configured": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "subscription": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "apiKeyLogin": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "apiKeyName": UI_FALLBACK,
        optional "status": SETUP_CATALOG_PROVIDERS_ITEMS_STATUS,
        optional "oauthLabel": UI_FALLBACK,
        required "methods": SETUP_CATALOG_PROVIDERS_ITEMS_METHODS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_CATALOG_CREDENTIALS_ITEMS,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "type": SETUP_START_LOGIN_METHOD,
        required "subscription": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_CATALOG_DEPENDENCIES_ITEMS,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "description": PROMPT_TEXT,
        required "enabled": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "available": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "installable": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "needsSetup": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "version": SETUP_CATALOG_DEPENDENCIES_ITEMS_VERSION,
        optional "reason": PROMPT_TEXT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_STATUS_DEPENDENCIES,
    kind("array"),
    items = Some(Arc::clone(&SETUP_STATUS_DEPENDENCIES_ITEMS))
);
def!(
    DEPENDENCY_TIMING,
    Schema::default(),
    choices = Some(vec![json!("start"), json!("first-use")])
);
def!(
    DEPENDENCY_SOURCE,
    Schema::default(),
    choices = Some(vec![json!("managed"), json!("path")])
);
def!(
    SETUP_STATUS_DEPENDENCIES_ITEMS,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "description": PROMPT_TEXT,
        required "enabled": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "available": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "installable": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        required "needsSetup": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "version": SETUP_CATALOG_DEPENDENCIES_ITEMS_VERSION,
        optional "reason": PROMPT_TEXT,
        optional "purpose": UI_FALLBACK,
        optional "timing": DEPENDENCY_TIMING,
        optional "source": DEPENDENCY_SOURCE,
        optional "installing": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "failure": PROMPT_TEXT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_JOB_LINKS_ITEMS,
    object! {
        required "label": UI_FALLBACK,
        required "url": UI_FALLBACK,
        optional "autoOpen": CONTROL_RESPONSE_HOLDS_RUNS,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_PROMPT_SELECT_CHOICES,
    kind("array"),
    items = Some(Arc::clone(&SETUP_PROMPT_SELECT_CHOICES_ITEMS)),
    min_items = Some(1),
);
def!(
    SETUP_START_LOGIN_METHOD,
    Schema::default(),
    choices = Some(vec![json!("oauth"), json!("api_key")])
);
def!(
    SETUP_START_DEPENDENCIES_KIND,
    kind("string"),
    literal = Some(json!("dependencies"))
);
def!(
    SETUP_START_DEPENDENCIES_CHOICES,
    kind("array"),
    items = Some(Arc::clone(&SETUP_START_DEPENDENCIES_CHOICES_ITEMS)),
    min_items = Some(1),
);
def!(
    STORED_REQUEST_RECORD_STATE_INTENT,
    object! {
        required "phase": STORED_REQUEST_RECORD_STATE_INTENT_PHASE,
    }
);
def!(
    STORED_REQUEST_RECORD_STATE_DISPATCHED,
    object! {
        required "phase": STORED_REQUEST_RECORD_STATE_DISPATCHED_PHASE,
    }
);
def!(
    STORED_REQUEST_RECORD_STATE_TERMINAL,
    object! {
        required "phase": STORED_REQUEST_RECORD_STATE_TERMINAL_PHASE,
        required "response": RESPONSE,
    }
);
def!(
    SUBSCRIPTION_USAGE_ERROR_CODE,
    Schema::default(),
    choices = Some(vec![
        json!("NO_CREDENTIALS"),
        json!("COMPANION_UNAVAILABLE"),
        json!("FETCH_FAILED"),
        json!("HTTP_ERROR")
    ]),
);
def!(
    SUBSCRIPTION_USAGE_ERROR_HTTP_STATUS,
    kind("integer"),
    minimum = Some(100_f64),
    maximum = Some(599_f64)
);
def!(
    TREE_PAGE_ENTRIES_ITEMS,
    object! {
        required "id": ID,
        optional "parent": ID,
        required "kind": ID,
        optional "role": ID,
        optional "label": PROMPT_TEXT,
        optional "labelTimestamp": COUNTER,
        optional "title": PROMPT_TEXT,
        required "summary": PROMPT_TEXT,
        required "timestamp": COUNTER,
        optional "stopReason": STOP_REASON,
        optional "errorMessage": PROMPT_TEXT,
    }
);
def!(
    UI_FIELD_STRING_KIND,
    kind("string"),
    literal = Some(json!("string"))
);
def!(
    UI_FIELD_STRING_MAX_LENGTH,
    kind("integer"),
    minimum = Some(0_f64)
);
def!(
    UI_FIELD_BOOLEAN_KIND,
    kind("string"),
    literal = Some(json!("boolean"))
);
def!(
    UI_FIELD_NUMBER_KIND,
    kind("string"),
    literal = Some(json!("number"))
);
def!(
    UI_FIELD_NUMBER_MINIMUM,
    kind("number"),
    minimum = Some(-9007199254740991_f64),
    maximum = Some(9007199254740991_f64),
);
def!(
    UI_FIELD_ENUM_KIND,
    kind("string"),
    literal = Some(json!("enum"))
);
def!(
    UI_FIELD_ENUM_OPTIONS,
    kind("array"),
    items = Some(Arc::clone(&UI_FIELD_ENUM_OPTIONS_ITEMS)),
    min_items = Some(1)
);
def!(
    UI_FIELD_MULTI_SELECT_KIND,
    kind("string"),
    literal = Some(json!("multi_select"))
);
def!(
    UI_FIELD_MULTI_SELECT_MAX_SELECTIONS,
    kind("integer"),
    minimum = Some(1_f64),
    maximum = Some(64_f64)
);
def!(
    UI_STATUS_VALUE_TOKENS_KIND,
    kind("string"),
    literal = Some(json!("tokens"))
);
def!(
    UI_STATUS_VALUE_PERCENT_KIND,
    kind("string"),
    literal = Some(json!("percent"))
);
def!(
    UI_STATUS_VALUE_MONEY_KIND,
    kind("string"),
    literal = Some(json!("money"))
);
def!(
    UI_STATUS_VALUE_MONEY_CURRENCY,
    kind("string"),
    pattern = Some("^[A-Z]{3}$".into())
);
def!(
    UI_STATUS_VALUE_DURATION_KIND,
    kind("string"),
    literal = Some(json!("duration"))
);
def!(
    UI_VIEW_FIELDS_ITEMS,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "valueKind": UI_VIEW_FIELDS_ITEMS_VALUE_KIND,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_VIEW_ITEMS_ITEMS,
    object! {
        required "id": ID,
        required "values": UI_VIEW_ITEMS_ITEMS_VALUES,
        required "fallback": UI_FALLBACK,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    RESULT_STEER_0_STATUS,
    Schema::default(),
    not = Some(Arc::clone(&RESULT_STEER_0_STATUS_NOT))
);
def!(
    RESULT_STEER_HANDLED_STATUS,
    kind("string"),
    literal = Some(json!("handled"))
);
def!(
    PARAMS_FORK_FROM_ENTRY,
    object! {
        required "kind": PARAMS_FORK_FROM_ENTRY_KIND,
        required "entryId": ID,
    }
);
def!(
    PARAMS_FORK_FROM_POSITION,
    object! {
        required "kind": PARAMS_FORK_FROM_POSITION_KIND,
        required "position": COUNTER,
    }
);
def!(
    PARAMS_QUEUE_UPDATE_EDITS_ITEMS,
    union![
        PARAMS_QUEUE_UPDATE_EDITS_ITEMS_REMOVE,
        PARAMS_QUEUE_UPDATE_EDITS_ITEMS_REPLACE,
    ]
);
def!(
    RESULT_HOST_LOGS_ENTRIES_ITEMS,
    object! {
        required "timestamp": COUNTER,
        required "level": UI_STATUS_SEVERITY,
        required "message": DIAGNOSTIC_TEXT,
    }
);
def!(
    CATALOG_MODELS_ITEMS_THINKING,
    kind("array"),
    items = Some(Arc::clone(&THINKING)),
    max_items = Some(7),
    unique_items = true,
);
def!(
    EXTENSION_SETTINGS_ITEMS_FIELDS_ITEMS,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        required "description": PROMPT_TEXT,
        required "type": EXTENSION_SETTINGS_ITEMS_FIELDS_ITEMS_TYPE,
        optional "sensitive": CONFIG_VALUES_IMAGE_AUTO_RESIZE,
        optional "values": EXTENSION_SETTINGS_ITEMS_FIELDS_ITEMS_VALUES,
    }
);
def!(
    INTERACTION_REQUEST_SELECT_CHOICES_ITEMS,
    object! {
        required "id": ID,
        required "title": UI_FALLBACK,
        optional "description": PROMPT_TEXT,
    }
);
def!(
    INTERACTION_WAITING_SCOPE_HOST,
    object! {
        required "kind": HOST_TOKEN_CLAIMS_FELAN_KIND,
        optional "recipient": ID,
    }
);
def!(
    INTERACTION_WAITING_SCOPE_SESSION,
    object! {
        required "kind": INTERACTION_WAITING_SCOPE_SESSION_KIND,
        required "session": ID,
        required "root": ID,
    }
);
def!(
    REALTIME_NOTIFICATION_OUTCOME_PAYLOAD_STATE,
    Schema::default(),
    choices = Some(vec![json!("completed"), json!("expired")]),
);
def!(
    REMOTE_COMMAND_SESSIONS_CREATE_PARAMS_SESSION_ID,
    kind("string"),
    pattern = Some("^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$".into()),
);
def!(
    REMOTE_COMMAND_COMPACT_PARAMS_METHOD,
    kind("string"),
    literal = Some(json!("summary"))
);
def!(
    SETUP_CATALOG_PROVIDERS_ITEMS_STATUS,
    object! {
        required "type": SETUP_START_LOGIN_METHOD,
        optional "source": UI_FALLBACK,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_CATALOG_PROVIDERS_ITEMS_METHODS,
    kind("array"),
    items = Some(Arc::clone(&SETUP_START_LOGIN_METHOD)),
    min_items = Some(1),
    max_items = Some(2),
    unique_items = true,
);
def!(
    SETUP_CATALOG_DEPENDENCIES_ITEMS_VERSION,
    kind("string"),
    min_length = Some(0),
    max_length = Some(128),
    max_bytes = Some(128),
);
def!(
    SETUP_PROMPT_SELECT_CHOICES_ITEMS,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
        optional "description": PROMPT_TEXT,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    SETUP_START_DEPENDENCIES_CHOICES_ITEMS,
    object! {
        required "id": ID,
        required "action": SETUP_START_DEPENDENCIES_CHOICES_ITEMS_ACTION,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    STORED_REQUEST_RECORD_STATE_INTENT_PHASE,
    kind("string"),
    literal = Some(json!("intent"))
);
def!(
    STORED_REQUEST_RECORD_STATE_DISPATCHED_PHASE,
    kind("string"),
    literal = Some(json!("dispatched"))
);
def!(
    STORED_REQUEST_RECORD_STATE_TERMINAL_PHASE,
    kind("string"),
    literal = Some(json!("terminal"))
);
def!(
    UI_FIELD_ENUM_OPTIONS_ITEMS,
    object! {
        required "id": ID,
        required "label": UI_FALLBACK,
    },
    additional_properties = Some(Extra::Flag(false))
);
def!(
    UI_VIEW_FIELDS_ITEMS_VALUE_KIND,
    Schema::default(),
    choices = Some(vec![
        json!("text"),
        json!("number"),
        json!("boolean"),
        json!("date")
    ]),
);
def!(
    UI_VIEW_ITEMS_ITEMS_VALUES,
    kind("object"),
    pattern_properties = [("^.*$".into(), Arc::clone(&UI_VIEW_ITEMS_ITEMS_VALUES_ENTRY))].into(),
);
def!(RESULT_STEER_0_STATUS_NOT, Schema::default());
def!(
    PARAMS_FORK_FROM_ENTRY_KIND,
    kind("string"),
    literal = Some(json!("entry"))
);
def!(
    PARAMS_FORK_FROM_POSITION_KIND,
    kind("string"),
    literal = Some(json!("position"))
);
def!(
    PARAMS_QUEUE_UPDATE_EDITS_ITEMS_REMOVE,
    object! {
        required "op": PARAMS_QUEUE_UPDATE_EDITS_ITEMS_REMOVE_OP,
        required "id": ID,
    }
);
def!(
    PARAMS_QUEUE_UPDATE_EDITS_ITEMS_REPLACE,
    object! {
        required "op": PARAMS_QUEUE_UPDATE_EDITS_ITEMS_REPLACE_OP,
        required "id": ID,
        required "prompt": PROMPT,
    }
);
def!(
    EXTENSION_SETTINGS_ITEMS_FIELDS_ITEMS_TYPE,
    Schema::default(),
    choices = Some(vec![
        json!("boolean"),
        json!("string"),
        json!("number"),
        json!("json")
    ]),
);
def!(
    EXTENSION_SETTINGS_ITEMS_FIELDS_ITEMS_VALUES,
    kind("array"),
    items = Some(Arc::clone(&JSON_VALUE))
);
def!(
    INTERACTION_WAITING_SCOPE_SESSION_KIND,
    kind("string"),
    literal = Some(json!("session"))
);
def!(
    SETUP_START_DEPENDENCIES_CHOICES_ITEMS_ACTION,
    Schema::default(),
    choices = Some(vec![
        json!("install"),
        json!("enable"),
        json!("disable"),
        json!("skip")
    ]),
);
def!(
    UI_VIEW_ITEMS_ITEMS_VALUES_ENTRY,
    union![
        PROMPT_TEXT,
        UI_FIELD_NUMBER_MINIMUM,
        CONFIG_VALUES_IMAGE_AUTO_RESIZE,
    ]
);
def!(
    PARAMS_QUEUE_UPDATE_EDITS_ITEMS_REMOVE_OP,
    kind("string"),
    literal = Some(json!("remove"))
);
def!(
    PARAMS_QUEUE_UPDATE_EDITS_ITEMS_REPLACE_OP,
    kind("string"),
    literal = Some(json!("replace"))
);
pub fn schema_by_name(name: &str) -> Option<&'static Schema> {
    Some(match name {
        "AbsolutePathSchema" => &ABSOLUTE_PATH,
        "ActiveMessageDisplaySchema" => &ACTIVE_MESSAGE_DISPLAY,
        "ActiveStreamSchema" => &ACTIVE_STREAM,
        "AssistantDisplaySchema" => &ASSISTANT_DISPLAY,
        "AutomationSourceSchema" => &AUTOMATION_SOURCE,
        "Base64Schema" => &BASE64,
        "BootstrapHelloSchema" => &BOOTSTRAP_HELLO,
        "CatalogSchema" => &CATALOG,
        "ChannelProviderSchema" => &CHANNEL_PROVIDER,
        "ChildSchema" => &CHILD,
        "ClientEnvelopeSchema" => &CLIENT_ENVELOPE,
        "ClientKindSchema" => &CLIENT_KIND,
        "CommandCatalogEntrySchema" => &COMMAND_CATALOG_ENTRY,
        "CompletionOnlyStreamSchema" => &COMPLETION_ONLY_STREAM,
        "ConfigScopeSchema" => &CONFIG_SCOPE,
        "ConfigValuesSchema" => &CONFIG_VALUES,
        "ContentSchema" => &CONTENT,
        "ControlRequestSchema" => &CONTROL_REQUEST,
        "ControlResponseSchema" => &CONTROL_RESPONSE,
        "CounterSchema" => &COUNTER,
        "CursorSchema" => &CURSOR,
        "DaemonIdentitySchema" => &DAEMON_IDENTITY,
        "DaemonTargetSchema" => &DAEMON_TARGET,
        "DiagnosticTextSchema" => &DIAGNOSTIC_TEXT,
        "ErrorCodeSchema" => &ID,
        "ExecutionSchema" => &EXECUTION,
        "ExecutionsPageSchema" => &EXECUTIONS_PAGE,
        "ExtensionSettingsSchema" => &EXTENSION_SETTINGS,
        "HelloResultSchema" => &HELLO_RESULT,
        "HistoryPageSchema" => &HISTORY_PAGE,
        "HostBlockedSchema" => &HOST_BLOCKED,
        "HostCapabilitiesSchema" => &HOST_CAPABILITIES,
        "HostCompositionSchema" => &HOST_COMPOSITION,
        "HostHeldSchema" => &HOST_HELD,
        "HostModeSchema" => &HOST_MODE,
        "HostPairingErrorSchema" => &HOST_PAIRING_ERROR,
        "HostPairingPollRequestSchema" => &HOST_PAIRING_POLL_REQUEST,
        "HostPairingPollResponseSchema" => &HOST_PAIRING_POLL_RESPONSE,
        "HostPairingStartRequestSchema" => &HOST_PAIRING_START_REQUEST,
        "HostPairingStartResponseSchema" => &HOST_PAIRING_START_RESPONSE,
        "HostProjectSchema" => &HOST_PROJECT,
        "HostRegistrationSchema" => &HOST_REGISTRATION,
        "HostStatusSchema" => &HOST_STATUS,
        "HostSubscriptionsSchema" => &HOST_SUBSCRIPTIONS,
        "HostTokenClaimsSchema" => &HOST_TOKEN_CLAIMS,
        "HostTokenErrorSchema" => &HOST_TOKEN_ERROR,
        "HostTokenRequestSchema" => &HOST_PAIRING_START_REQUEST,
        "HostTokenResponseSchema" => &HOST_TOKEN_RESPONSE,
        "IdSchema" => &ID,
        "InteractionAnswerSchema" => &INTERACTION_ANSWER,
        "InteractionAuthoritySchema" => &INTERACTION_AUTHORITY,
        "InteractionCancellationSchema" => &INTERACTION_CANCELLATION,
        "InteractionKindSchema" => &INTERACTION_KIND,
        "InteractionNotificationSchema" => &INTERACTION_NOTIFICATION,
        "InteractionRequestSchema" => &INTERACTION_REQUEST,
        "InteractionSchema" => &INTERACTION,
        "JsonValueSchema" => &JSON_VALUE,
        "KnownSessionChangeSchema" => &KNOWN_SESSION_CHANGE,
        "MessageDisplaySchema" => &MESSAGE_DISPLAY,
        "MessageSchema" => &MESSAGE,
        "ModelSchema" => &MODEL,
        "NameSchema" => &ID,
        "OriginSchema" => &ORIGIN,
        "PageRequestSchema" => &PAGE_REQUEST,
        "PathSchema" => &PATH,
        "PolicySchema" => &POLICY,
        "PresentationEventSchema" => &PRESENTATION_EVENT,
        "PresentationSchema" => &PRESENTATION,
        "ProcessPageSchema" => &PROCESS_PAGE,
        "ProcessSchema" => &PROCESS,
        "PromptAttachmentSchema" => &PROMPT_ATTACHMENT,
        "PromptSchema" => &PROMPT,
        "ProtocolErrorSchema" => &PROTOCOL_ERROR,
        "PublishedEventSchema" => &PUBLISHED_EVENT,
        "PublishedProcessSchema" => &PUBLISHED_PROCESS,
        "PublishedSessionSchema" => &PUBLISHED_SESSION,
        "PublishedSkillSchema" => &PUBLISHED_SKILL,
        "PublishedTaskDetailSchema" => &PUBLISHED_TASK_DETAIL,
        "PublishedTaskDetailsSchema" => &PUBLISHED_TASK_DETAILS,
        "PublishedTaskSchema" => &PUBLISHED_TASK,
        "QueueItemSchema" => &QUEUE_ITEM,
        "RealtimeNotificationSchema" => &REALTIME_NOTIFICATION,
        "RemoteCommandOutcomeSchema" => &REMOTE_COMMAND_OUTCOME,
        "RemoteCommandRowSchema" => &REMOTE_COMMAND_ROW,
        "RemoteCommandSchema" => &REMOTE_COMMAND,
        "RemoteConfigureParamsSchema" => &REMOTE_CONFIGURE_PARAMS,
        "RemoteOperationSchema" => &REMOTE_OPERATION,
        "RemoteStatusSchema" => &REMOTE_STATUS,
        "ResponseSchema" => &RESPONSE,
        "RevisionSchema" => &COUNTER,
        "RunSchema" => &RUN,
        "ServerEnvelopeSchema" => &SERVER_ENVELOPE,
        "SessionChangeSchema" => &SESSION_CHANGE,
        "SessionCommandSchema" => &SESSION_COMMAND,
        "SessionEventSchema" => &SESSION_EVENT,
        "SessionSnapshotSchema" => &SESSION_SNAPSHOT,
        "SessionSummarySchema" => &SESSION_SUMMARY,
        "SessionsPageSchema" => &SESSIONS_PAGE,
        "SetupCatalogSchema" => &SETUP_CATALOG,
        "SetupStatusSchema" => &SETUP_STATUS,
        "SetupJobSchema" => &SETUP_JOB,
        "SetupPromptSchema" => &SETUP_PROMPT,
        "SetupStartSchema" => &SETUP_START,
        "StepTimeoutSchema" => &STEP_TIMEOUT,
        "StopReasonSchema" => &STOP_REASON,
        "StoredEventRowSchema" => &STORED_EVENT_ROW,
        "StoredRequestRecordSchema" => &STORED_REQUEST_RECORD,
        "SubscriptionProviderSchema" => &SUBSCRIPTION_PROVIDER,
        "SubscriptionUsageSchema" => &SUBSCRIPTION_USAGE,
        "SubscriptionUsageWindowSchema" => &SUBSCRIPTION_USAGE_WINDOW,
        "TextStreamEventSchema" => &TEXT_STREAM_EVENT,
        "ThinkingSchema" => &THINKING,
        "ToolCatalogEntrySchema" => &TOOL_CATALOG_ENTRY,
        "ToolDisplaySchema" => &TOOL_DISPLAY,
        "ToolStateSchema" => &TOOL_STATE,
        "TreePageSchema" => &TREE_PAGE,
        "UiActionRequestSchema" => &UI_ACTION_REQUEST,
        "UiActionSchema" => &UI_ACTION,
        "UiCapabilitySchema" => &UI_CAPABILITY,
        "UiDocumentSchema" => &UI_DOCUMENT,
        "UiFallbackSchema" => &UI_FALLBACK,
        "UiFieldSchema" => &UI_FIELD,
        "UiFormAnswerSchema" => &UI_FORM_ANSWER,
        "UiFormRequestSchema" => &UI_FORM_REQUEST,
        "UiFormSchema" => &UI_FORM,
        "UiHintSchema" => &UI_HINT,
        "UiInputSchema" => &UI_INPUT,
        "UiPresentationSchema" => &UI_PRESENTATION,
        "UiProgressSchema" => &UI_PROGRESS,
        "UiStatusSchema" => &UI_STATUS,
        "UiStatusValueSchema" => &UI_STATUS_VALUE,
        "UiValuesSchema" => &UI_VALUES,
        "UiViewSchema" => &UI_VIEW,
        "UnknownSessionChangeSchema" => &UNKNOWN_SESSION_CHANGE,
        "UserCancellationSchema" => &USER_CANCELLATION,
        "AcceptedResponseHeaderSchema" => &ACCEPTED_RESPONSE_HEADER,
        "RejectedResponseSchema" => &REJECTED_RESPONSE,
        "UnknownPresentationSchema" => &UNKNOWN_PRESENTATION,
        "OperationSchemas.hello" => &PARAMS_HELLO,
        "ResultSchemas.hello" => &HELLO_RESULT,
        "OperationSchemas.host.status" => &PARAMS_HOST_STATUS,
        "ResultSchemas.host.status" => &HOST_STATUS,
        "OperationSchemas.remote.status" => &PARAMS_HOST_STATUS,
        "ResultSchemas.remote.status" => &REMOTE_STATUS,
        "OperationSchemas.remote.configure" => &REMOTE_CONFIGURE_PARAMS,
        "ResultSchemas.remote.configure" => &REMOTE_STATUS,
        "OperationSchemas.sessions.list" => &PARAMS_SESSIONS_LIST,
        "ResultSchemas.sessions.list" => &SESSIONS_PAGE,
        "OperationSchemas.sessions.create" => &PARAMS_SESSIONS_CREATE,
        "ResultSchemas.sessions.create" => &RESULT_SESSIONS_CREATE,
        "OperationSchemas.attach" => &PARAMS_ATTACH,
        "ResultSchemas.attach" => &RESULT_ATTACH,
        "OperationSchemas.detach" => &PARAMS_DETACH,
        "ResultSchemas.detach" => &PARAMS_HOST_STATUS,
        "OperationSchemas.close" => &PARAMS_HOST_STATUS,
        "ResultSchemas.close" => &PARAMS_HOST_STATUS,
        "OperationSchemas.prompt" => &PROMPT,
        "ResultSchemas.prompt" => &RESULT_PROMPT,
        "OperationSchemas.steer" => &PROMPT,
        "ResultSchemas.steer" => &RESULT_STEER,
        "OperationSchemas.follow_up" => &PROMPT,
        "ResultSchemas.follow_up" => &RESULT_STEER,
        "OperationSchemas.cancel" => &PARAMS_CANCEL,
        "ResultSchemas.cancel" => &PARAMS_HOST_STATUS,
        "OperationSchemas.set_model" => &MODEL,
        "ResultSchemas.set_model" => &PARAMS_HOST_STATUS,
        "OperationSchemas.set_thinking" => &PARAMS_SET_THINKING,
        "ResultSchemas.set_thinking" => &PARAMS_HOST_STATUS,
        "OperationSchemas.compact" => &PARAMS_COMPACT,
        "ResultSchemas.compact" => &RESULT_PROMPT,
        "OperationSchemas.fork" => &PARAMS_FORK,
        "ResultSchemas.fork" => &RESULT_SESSIONS_CREATE,
        "OperationSchemas.command.invoke" => &PARAMS_COMMAND_INVOKE,
        "ResultSchemas.command.invoke" => &RESULT_COMMAND_INVOKE,
        "OperationSchemas.interaction.answer" => &PARAMS_INTERACTION_ANSWER,
        "ResultSchemas.interaction.answer" => &PARAMS_HOST_STATUS,
        "OperationSchemas.session.rename" => &PARAMS_SESSION_RENAME,
        "ResultSchemas.session.rename" => &PARAMS_HOST_STATUS,
        "OperationSchemas.ui.action" => &UI_ACTION_REQUEST,
        "ResultSchemas.ui.action" => &PARAMS_HOST_STATUS,
        "OperationSchemas.session.remote" => &PARAMS_SESSION_REMOTE,
        "ResultSchemas.session.remote" => &PARAMS_HOST_STATUS,
        "OperationSchemas.session.tree" => &PAGE_REQUEST,
        "ResultSchemas.session.tree" => &TREE_PAGE,
        "OperationSchemas.session.branch.select" => &PARAMS_SESSION_BRANCH_SELECT,
        "ResultSchemas.session.branch.select" => &PARAMS_HOST_STATUS,
        "OperationSchemas.session.entry.label" => &PARAMS_SESSION_ENTRY_LABEL,
        "ResultSchemas.session.entry.label" => &PARAMS_HOST_STATUS,
        "OperationSchemas.session.clone" => &PARAMS_HOST_STATUS,
        "ResultSchemas.session.clone" => &RESULT_SESSIONS_CREATE,
        "OperationSchemas.session.import" => &PARAMS_SESSION_IMPORT,
        "ResultSchemas.session.import" => &RESULT_SESSIONS_CREATE,
        "OperationSchemas.session.export" => &PARAMS_SESSION_EXPORT,
        "ResultSchemas.session.export" => &RESULT_SESSION_EXPORT,
        "OperationSchemas.session.delete" => &PARAMS_HOST_STATUS,
        "ResultSchemas.session.delete" => &PARAMS_HOST_STATUS,
        "OperationSchemas.session.history" => &PARAMS_SESSION_HISTORY,
        "ResultSchemas.session.history" => &HISTORY_PAGE,
        "OperationSchemas.queue.update" => &PARAMS_QUEUE_UPDATE,
        "ResultSchemas.queue.update" => &PARAMS_HOST_STATUS,
        "OperationSchemas.queue.clear" => &PARAMS_HOST_STATUS,
        "ResultSchemas.queue.clear" => &RESULT_QUEUE_CLEAR,
        "OperationSchemas.shell.execute" => &PARAMS_SHELL_EXECUTE,
        "ResultSchemas.shell.execute" => &RESULT_SHELL_EXECUTE,
        "OperationSchemas.config.get" => &PARAMS_CONFIG_GET,
        "ResultSchemas.config.get" => &RESULT_CONFIG_GET,
        "OperationSchemas.config.set" => &PARAMS_CONFIG_SET,
        "ResultSchemas.config.set" => &PARAMS_HOST_STATUS,
        "OperationSchemas.session.reload" => &PARAMS_HOST_STATUS,
        "ResultSchemas.session.reload" => &PARAMS_HOST_STATUS,
        "OperationSchemas.host.setup.catalog" => &PARAMS_HOST_STATUS,
        "ResultSchemas.host.setup.catalog" => &SETUP_CATALOG,
        "OperationSchemas.host.setup.status" => &PARAMS_HOST_STATUS,
        "ResultSchemas.host.setup.status" => &SETUP_STATUS,
        "OperationSchemas.host.setup.start" => &SETUP_START,
        "ResultSchemas.host.setup.start" => &SETUP_JOB,
        "OperationSchemas.host.setup.read" => &PARAMS_HOST_SETUP_READ,
        "ResultSchemas.host.setup.read" => &SETUP_JOB,
        "OperationSchemas.host.setup.answer" => &PARAMS_HOST_SETUP_ANSWER,
        "ResultSchemas.host.setup.answer" => &PARAMS_HOST_STATUS,
        "OperationSchemas.host.setup.cancel" => &PARAMS_HOST_SETUP_READ,
        "ResultSchemas.host.setup.cancel" => &PARAMS_HOST_STATUS,
        "OperationSchemas.host.open_interaction" => &PARAMS_HOST_OPEN_INTERACTION,
        "ResultSchemas.host.open_interaction" => &PARAMS_HOST_STATUS,
        "OperationSchemas.host.setup.open_link" => &PARAMS_HOST_SETUP_OPEN_LINK,
        "ResultSchemas.host.setup.open_link" => &PARAMS_HOST_STATUS,
        "OperationSchemas.host.subscriptions" => &PARAMS_HOST_STATUS,
        "ResultSchemas.host.subscriptions" => &HOST_SUBSCRIPTIONS,
        "VoiceModelSchema" => &VOICE_MODEL,
        "HostVoiceModelsSchema" => &HOST_VOICE_MODELS,
        "VoiceToolSchema" => &VOICE_TOOL,
        "VoiceInitialItemSchema" => &VOICE_INITIAL_ITEM,
        "HostVoiceConnectParamsSchema" => &HOST_VOICE_CONNECT_PARAMS,
        "HostVoiceConnectResultSchema" => &HOST_VOICE_CONNECT_RESULT,
        "VoiceRouterItemSchema" => &VOICE_ROUTER_ITEM,
        "HostVoiceRouteParamsSchema" => &HOST_VOICE_ROUTE_PARAMS,
        "HostVoiceRouteResultSchema" => &HOST_VOICE_ROUTE_RESULT,
        "VoiceConfigSchema" => &VOICE_CONFIG,
        "OperationSchemas.host.voice.models" => &PARAMS_HOST_STATUS,
        "ResultSchemas.host.voice.models" => &HOST_VOICE_MODELS,
        "OperationSchemas.host.voice.connect" => &HOST_VOICE_CONNECT_PARAMS,
        "ResultSchemas.host.voice.connect" => &HOST_VOICE_CONNECT_RESULT,
        "OperationSchemas.host.voice.route" => &HOST_VOICE_ROUTE_PARAMS,
        "ResultSchemas.host.voice.route" => &HOST_VOICE_ROUTE_RESULT,
        "OperationSchemas.processes.list" => &PARAMS_PROCESSES_LIST,
        "ResultSchemas.processes.list" => &PROCESS_PAGE,
        "OperationSchemas.processes.read" => &PARAMS_PROCESSES_READ,
        "ResultSchemas.processes.read" => &RESULT_PROCESSES_READ,
        "OperationSchemas.processes.write" => &PARAMS_PROCESSES_WRITE,
        "ResultSchemas.processes.write" => &RESULT_PROCESSES_WRITE,
        "OperationSchemas.processes.stop" => &PARAMS_PROCESSES_STOP,
        "ResultSchemas.processes.stop" => &PARAMS_HOST_STATUS,
        "OperationSchemas.host.stop" => &PARAMS_HOST_STOP,
        "ResultSchemas.host.stop" => &RESULT_HOST_STOP,
        "OperationSchemas.executions.list" => &PARAMS_EXECUTIONS_LIST,
        "ResultSchemas.executions.list" => &EXECUTIONS_PAGE,
        "OperationSchemas.executions.read" => &PARAMS_EXECUTIONS_READ,
        "ResultSchemas.executions.read" => &EXECUTION,
        "OperationSchemas.executions.steer" => &PARAMS_EXECUTIONS_STEER,
        "ResultSchemas.executions.steer" => &EXECUTION,
        "OperationSchemas.executions.cancel" => &PARAMS_EXECUTIONS_CANCEL,
        "ResultSchemas.executions.cancel" => &EXECUTION,
        "OperationSchemas.host.restart" => &PARAMS_HOST_STOP,
        "ResultSchemas.host.restart" => &RESULT_HOST_STOP,
        "OperationSchemas.host.logs" => &PAGE_REQUEST,
        "ResultSchemas.host.logs" => &RESULT_HOST_LOGS,
        _ => return None,
    })
}
