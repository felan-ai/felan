use serde_json::{Map, Value, json};

#[derive(Debug)]
pub(crate) struct RpcError {
    code: i32,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    pub(crate) fn message_ref(&self) -> &str {
        &self.message
    }
    fn new(code: i32, prefix: &str, message: &str, data: Option<Value>) -> Self {
        let message = if message.is_empty() {
            prefix.into()
        } else {
            format!("{prefix}: {message}")
        };
        Self {
            code,
            message,
            data,
        }
    }

    pub(crate) fn parse() -> Self {
        Self::new(-32700, "Parse error", "", None)
    }
    pub(crate) fn invalid_request(message: &str, data: Option<Value>) -> Self {
        Self::new(-32600, "Invalid request", message, data)
    }
    pub(crate) fn invalid_params(message: &str, data: Option<Value>) -> Self {
        Self::new(-32602, "Invalid params", message, data)
    }
    pub(crate) fn internal(message: &str, data: Option<Value>) -> Self {
        Self::new(-32603, "Internal error", message, data)
    }
    pub(crate) fn auth(message: &str, data: Value) -> Self {
        Self::new(-32000, "Authentication required", message, Some(data))
    }
    pub(crate) fn resource(uri: &str) -> Self {
        Self::new(
            -32002,
            "Resource not found",
            uri,
            (!uri.is_empty()).then(|| json!({"uri": uri})),
        )
    }
    pub(crate) fn missing(method: &str) -> Self {
        Self::new(
            -32601,
            "\"Method not found\"",
            method,
            Some(json!({"method": method})),
        )
    }
}

pub(crate) enum Frame {
    Response {
        id: Value,
        result: Result<Value, RpcError>,
    },
    Update {
        method: &'static str,
        params: Value,
    },
    Request {
        id: u64,
        method: &'static str,
        params: Value,
    },
}

impl Frame {
    pub(crate) fn response(id: Value, result: Result<Value, RpcError>) -> Self {
        Self::Response { id, result }
    }

    pub(crate) fn update(method: &'static str, params: Value) -> Self {
        Self::Update { method, params }
    }

    pub(crate) fn request(id: u64, method: &'static str, params: Value) -> Self {
        Self::Request { id, method, params }
    }

    pub(crate) fn into_json(self) -> Value {
        let mut frame = Map::new();
        frame.insert("jsonrpc".into(), "2.0".into());
        match self {
            Self::Response { id, result } => {
                frame.insert("id".into(), id);
                match result {
                    Ok(result) => {
                        frame.insert("result".into(), result);
                    }
                    Err(error) => {
                        let RpcError {
                            code,
                            message,
                            data,
                        } = error;
                        let mut error = Map::new();
                        error.insert("code".into(), code.into());
                        error.insert("message".into(), message.into());
                        if let Some(data) = data {
                            error.insert("data".into(), data);
                        }
                        frame.insert("error".into(), Value::Object(error));
                    }
                }
            }
            Self::Request { id, method, params } => {
                frame.insert("id".into(), id.into());
                frame.insert("method".into(), method.into());
                frame.insert("params".into(), params);
            }
            Self::Update { method, params } => {
                frame.insert("method".into(), method.into());
                frame.insert("params".into(), params);
            }
        }
        Value::Object(frame)
    }
}

pub(crate) fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
pub(crate) fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(crate) fn js_trim(value: &str) -> &str {
    value.trim_matches(|c| matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'))
}

pub(crate) fn validate(params: &Value, fields: &[(&str, &str)]) -> Result<(), RpcError> {
    if !params.is_object() {
        return Err(RpcError::invalid_params(
            "",
            Some(
                json!({"_errors": [format!("Invalid input: expected object, received {}", js_type(params))]}),
            ),
        ));
    }
    let mut errors = Map::new();
    for (field, kind) in fields {
        let error = match params.get(*field) {
            None => "Required value is missing".into(),
            Some(value) if js_type(value) == *kind => continue,
            Some(value) => format!(
                "Invalid input: expected {kind}, received {}",
                js_type(value)
            ),
        };
        errors.insert((*field).into(), json!({"_errors": [error]}));
    }
    if errors.is_empty() {
        return Ok(());
    }
    let mut data = json!({"_errors": []});
    if let Some(map) = data.as_object_mut() {
        map.extend(errors);
    }
    Err(RpcError::invalid_params("", Some(data)))
}

fn js_type(value: &Value) -> &'static str {
    match value {
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Null => "null",
    }
}
