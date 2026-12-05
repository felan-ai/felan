//! The Felan API gateway tool and the bounded platform service for hosts.
mod boundary;
pub mod service;
mod urls;

use async_trait::async_trait;
use felan_agent::{AgentTool, AgentToolResult, CancellationToken, ToolExecutionMode, ToolUpdate};
use felan_extension::{Extension, Init, Result, ToolMetadata, services::*};
use felan_models::Tool;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Definition {
    capability: Capability,
    declaration: Tool,
    label: String,
    prompt_snippet: String,
    prompt_guidelines: Vec<String>,
}
#[derive(Deserialize)]
struct Capability {
    id: String,
    instructions: String,
}
static DEFINITION: LazyLock<Definition> = LazyLock::new(|| {
    serde_json::from_value(
        felan_json::parse(include_str!("definition.json")).expect("static tool definition JSON"),
    )
    .expect("static Felan API definition")
});

type Environment = dyn Fn(&str) -> Option<String> + Send + Sync;

#[derive(Default)]
enum Source {
    #[default]
    Binding,
    Standalone {
        options: service::Options,
        env: Box<Environment>,
        fetch: Arc<dyn service::Fetch>,
    },
}

#[derive(Default)]
pub struct FelanApiExtension {
    source: Source,
}

impl FelanApiExtension {
    /// Constructs the standalone factory with a host-supplied environment and HTTP transport.
    pub fn standalone(
        options: service::Options,
        env: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
        fetch: Arc<dyn service::Fetch>,
    ) -> Self {
        Self {
            source: Source::Standalone {
                options,
                env: Box::new(env),
                fetch,
            },
        }
    }
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, '\t'..='\r'|' '|'\u{a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}'))
}

#[async_trait]
impl Extension for FelanApiExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-felan-api"
    }
    fn service_requirements(&self) -> Requirements {
        match self.source {
            Source::Binding => Requirements {
                optional: vec![FELAN_PLATFORM_SERVICE.key()],
                ..Default::default()
            },
            Source::Standalone { .. } => Requirements::default(),
        }
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let service = match &self.source {
            Source::Binding => init.api.services.get(&FELAN_PLATFORM_SERVICE)?,
            Source::Standalone {
                options,
                env,
                fetch,
            } => service::PlatformService::from_options(options.clone(), env, Arc::clone(fetch))?
                .map(|p| Arc::new(p) as Arc<dyn FelanPlatform>),
        };
        let Some(service) = service else {
            return Ok(());
        };
        let def = &*DEFINITION;
        let mut instructions = def.capability.instructions.clone();
        let mut guidelines = def.prompt_guidelines.clone();
        if let Some(slug) = service.team_slug().map(trim).filter(|s| !s.is_empty()) {
            if slug.len() > 128
                || !slug
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            {
                return Err("Felan API team slug is invalid".into());
            }
            let guidance =
                format!("The configured team slug is \"{slug}\"; use it in team-scoped API paths.");
            const GENERIC: &str = "Most operations require the team slug shown in Felan dashboard URLs or Team Settings.";
            instructions = instructions.replace(GENERIC, &guidance);
            for g in &mut guidelines {
                if g == GENERIC {
                    g.clone_from(&guidance);
                }
            }
        }
        init.register_capability(&def.capability.id, &instructions)?;
        init.api.registration.register_tool(
            Arc::new(Gateway(service)),
            ToolMetadata {
                prompt_snippet: Some(def.prompt_snippet.clone()),
                prompt_guidelines: guidelines,
                ..Default::default()
            },
        )
    }
}

struct Gateway(Arc<dyn FelanPlatform>);
#[async_trait]
impl AgentTool for Gateway {
    fn declaration(&self) -> &Tool {
        &DEFINITION.declaration
    }
    fn label(&self) -> &str {
        &DEFINITION.label
    }
    fn execution_mode(&self) -> Option<ToolExecutionMode> {
        Some(ToolExecutionMode::Sequential)
    }
    async fn execute(
        &self,
        _: &str,
        mut args: Value,
        signal: &CancellationToken,
        _: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult> {
        let method = match &args["method"] {
            Value::Null => None,
            Value::String(s) => Some(match s.as_str() {
                "GET" => ApiMethod::Get,
                "POST" => ApiMethod::Post,
                "PUT" => ApiMethod::Put,
                "PATCH" => ApiMethod::Patch,
                "DELETE" => ApiMethod::Delete,
                _ => return Err("Felan API method is invalid.".into()),
            }),
            _ => return Err("Felan API method is invalid.".into()),
        };
        let path = args["path"].as_str().map(str::to_owned);
        let invalid = |method: Option<ApiMethod>, message| {
            Ok(tool_result(service::failure(
                method.unwrap_or(ApiMethod::Get),
                urls::safe_path(path.as_deref()),
                PlatformError::InvalidRequest,
                message,
                None,
            )))
        };
        let target = match &args["target"] {
            Value::Null => None,
            Value::String(s) if s == "api" => Some(ApiTarget::Api),
            Value::String(s) if s == "docs" => Some(ApiTarget::Docs),
            _ => return invalid(method, "Felan API target is invalid."),
        };
        if matches!(target, Some(ApiTarget::Docs)) && !args["path"].is_null() && path.is_none() {
            let message = if matches!(method, None | Some(ApiMethod::Get)) {
                "Felan documentation request is invalid."
            } else {
                "Documentation requests only support GET."
            };
            return invalid(method, message);
        }
        let query = match read_query(args.get_mut("query").map(Value::take)) {
            Ok(query) => query,
            Err(_) if matches!(target, Some(ApiTarget::Docs)) => Default::default(),
            Err(e) => return invalid(method, e),
        };
        let request = PlatformRequest {
            method,
            target,
            path,
            query,
            body: args.get_mut("body").map(Value::take),
        };
        Ok(tool_result(self.0.execute(request, Some(signal)).await?))
    }
}

fn read_query(
    input: Option<Value>,
) -> std::result::Result<indexmap::IndexMap<String, ApiQueryValue>, &'static str> {
    let mut query = indexmap::IndexMap::new();
    if let Some(value) = input {
        let Value::Object(entries) = value else {
            return Err("Felan API query must be an object of primitive values.");
        };
        for (k, v) in entries {
            let v = match v {
                Value::String(s) => ApiQueryValue::String(s),
                Value::Number(n) => ApiQueryValue::Number(n),
                Value::Bool(b) => ApiQueryValue::Bool(b),
                _ => {
                    return Err(
                        "Felan API query values must be bounded strings, finite numbers, or booleans.",
                    );
                }
            };
            query.insert(k, v);
        }
    }
    Ok(query)
}

fn method_name(m: &ApiMethod) -> &'static str {
    match m {
        ApiMethod::Get => "GET",
        ApiMethod::Post => "POST",
        ApiMethod::Put => "PUT",
        ApiMethod::Patch => "PATCH",
        ApiMethod::Delete => "DELETE",
    }
}
fn tool_result(r: PlatformResponse) -> AgentToolResult {
    let mut details = json!({"method":method_name(&r.method)});
    if let Some(t) = r.target {
        details["target"] = json!(match t {
            ApiTarget::Api => "api",
            ApiTarget::Docs => "docs",
        });
    }
    details["path"] = json!(r.path);
    if let Some(status) = r.status {
        details["status"] = json!(status);
    }
    details["ok"] = json!(r.ok);
    details["truncated"] = json!(r.truncated);
    if let Some(e) = r.error {
        details["error"] = json!(match e {
            PlatformError::InvalidRequest => "invalid_request",
            PlatformError::RequestTooLarge => "request_too_large",
            PlatformError::Timeout => "timeout",
            PlatformError::NetworkError => "network_error",
            PlatformError::ResponseError => "response_error",
            PlatformError::HttpError => "http_error",
        });
    }
    let mut result = AgentToolResult::new();
    result.insert(
        "content".into(),
        Value::Array(
            r.text
                .into_iter()
                .map(|text| json!({"type":"text","text":text}))
                .collect(),
        ),
    );
    result.insert("details".into(), details);
    if r.is_error {
        result.insert("isError".into(), Value::Bool(true));
    }
    result
}
