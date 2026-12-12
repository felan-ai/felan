use felan_extension::{
    LoadoutChanges, PendingNamespace, RegisteredTool, ToolExposure, ToolLoadout, ToolNamespace,
};
use felan_models::Tool;
use icu_collator::Collator;
use icu_segmenter::{WordSegmenter, options::WordType};
use rquickjs::{Context, Ctx, Function, Object, Runtime};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::LocalCodemodeMode;

pub(crate) struct Catalog {
    pub(crate) callable: Vec<Tool>,
    registered: Vec<RegisteredTool>,
}

fn find<'a>(registered: &'a [RegisteredTool], name: &str) -> Option<&'a RegisteredTool> {
    registered
        .iter()
        .find(|t| t.tool.declaration().name == name)
}

impl Catalog {
    pub(crate) fn new(callable: Vec<Tool>, registered: Vec<RegisteredTool>) -> Self {
        Self {
            callable: callable
                .into_iter()
                .filter(|tool| tool.name != super::NAME)
                .collect(),
            registered,
        }
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.callable.iter().any(|tool| tool.name == name)
    }

    pub(crate) fn structured(&self, name: &str) -> bool {
        find(&self.registered, name).is_some_and(|t| t.tool.output_schema().is_some())
    }

    pub(crate) fn discovery_json<'a>(
        &self,
        pending: impl IntoIterator<Item = &'a ToolNamespace>,
    ) -> String {
        let callable = self
            .callable
            .iter()
            .map(|tool| tool_data(tool, find(&self.registered, &tool.name)))
            .collect::<Vec<_>>();
        let pending = pending.into_iter().map(namespace_data).collect::<Vec<_>>();
        felan_json::to_string(&json!({"callable":callable,"pending":pending}))
    }
}

fn namespace_data(namespace: &ToolNamespace) -> Value {
    let mut value = json!({"name":namespace.name});
    if let Some(aliases) = &namespace.aliases {
        value["aliases"] = json!(aliases);
    }
    if let Some(description) = &namespace.description {
        value["description"] = json!(description);
    }
    if let Some(instructions) = &namespace.instructions {
        value["instructions"] = json!(instructions);
    }
    value
}

fn tool_data(tool: &Tool, registered: Option<&RegisteredTool>) -> Value {
    let mut value =
        json!({"name":tool.name,"description":tool.description,"parameters":tool.parameters});
    if let Some(t) = registered {
        if let Some(schema) = t.tool.output_schema() {
            value["outputSchema"] = schema.clone();
        }
        let exposure = match t.metadata.exposure {
            ToolExposure::Direct => "direct",
            ToolExposure::ModelOnly => "model-only",
            ToolExposure::Codemode => "codemode",
            ToolExposure::Deferred => "deferred",
            ToolExposure::Hidden => "hidden",
        };
        value["exposure"] = json!(exposure);
        value["promptGuidelines"] = json!(t.metadata.prompt_guidelines);
        if let Some(namespace) = &t.metadata.namespace {
            value["namespace"] = namespace_data(namespace);
        }
    }
    value
}

fn registered_data(tools: &[RegisteredTool]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| tool_data(t.tool.declaration(), Some(t)))
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Changes {
    descriptions: Option<indexmap::IndexMap<String, String>>,
    hidden_declarations: Option<Vec<String>>,
}

pub(crate) fn loadout(
    loadout: &ToolLoadout<'_>,
    mode: LocalCodemodeMode,
    listed: Option<&[String]>,
) -> Result<LoadoutChanges, String> {
    let value = run(
        "loadout",
        &json!({
            "declared": registered_data(loadout.declared),
            "callable": loadout.callable.iter().map(|tool| json!({"name":tool.tool.declaration().name})).collect::<Vec<_>>(),
            "mode": mode.as_str(),
            "listed": listed,
        }),
    )?;
    let changes: Changes = serde_json::from_value(value).map_err(|e| e.to_string())?;
    Ok(LoadoutChanges {
        descriptions: changes.descriptions,
        hidden_declarations: changes.hidden_declarations,
    })
}

pub(crate) fn section(
    registered: &[RegisteredTool],
    active: &[String],
    pending: &[PendingNamespace],
    mode: LocalCodemodeMode,
    budget: Option<f64>,
) -> Result<Option<String>, String> {
    let value = run(
        "section",
        &json!({
            "registered": registered_data(registered),
            "active": active,
            "pending": pending.iter().map(|entry| namespace_data(&entry.namespace)).collect::<Vec<_>>(),
            "mode": mode.as_str(),
            "budget": budget,
        }),
    )?;
    serde_json::from_value(value).map_err(|e| e.to_string())
}

pub(crate) fn init<'js>(ctx: &Ctx<'js>, json: &str) -> rquickjs::Result<Object<'js>> {
    let segmenter = WordSegmenter::new_dictionary(Default::default());
    let segment = Function::new(ctx.clone(), move |s: String| {
        let mut start = 0;
        segmenter
            .segment_str(&s)
            .iter_with_word_type()
            .filter_map(|(end, class)| {
                let segment = &s[start..end];
                start = end;
                (class != WordType::None).then(|| segment.to_owned())
            })
            .collect::<Vec<_>>()
    })?;
    let collator = Collator::try_new(Default::default(), Default::default()).ok();
    let compare = Function::new(ctx.clone(), move |a: String, b: String| {
        collator
            .as_ref()
            .map_or_else(|| a.cmp(&b), |c| c.compare(&a, &b)) as i32
    })?;
    let init: Function = ctx.eval(include_str!("catalog.js"))?;
    init.call((segment, compare, json))
}

fn run(method: &str, data: &Value) -> Result<Value, String> {
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    runtime.set_memory_limit(crate::vm::MEMORY_LIMIT);
    runtime.set_max_stack_size(crate::vm::STACK_LIMIT);
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    let text = context.with(|ctx| {
        let run = || {
            init(&ctx, &felan_json::to_string(data))?
                .get::<_, Function>(method)?
                .call::<_, String>(())
        };
        use rquickjs::CatchResultExt;
        run().catch(&ctx).map_err(|e| e.to_string())
    })?;
    felan_json::parse(&text).map_err(|e| e.to_string())
}
