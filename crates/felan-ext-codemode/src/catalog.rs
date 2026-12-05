use felan_extension::{LoadoutChanges, RegisteredTool, ToolExposure, ToolLoadout};
use felan_models::Tool;
use icu_collator::Collator;
use icu_segmenter::{WordSegmenter, options::WordType};
use rquickjs::{Context, Ctx, Function, Object, Runtime};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::LocalCodemodeMode;

pub(crate) struct Catalog {
    pub callable: Vec<Tool>,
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
            callable,
            registered,
        }
    }

    pub(crate) fn structured(&self, name: &str) -> bool {
        find(&self.registered, name).is_some_and(|t| t.tool.output_schema().is_some())
    }

    pub(crate) fn runtime_json(&self) -> String {
        let metadata = metadata(&self.callable, &self.registered);
        let callable = self
            .callable
            .iter()
            .map(|tool| with_output(tool, &self.registered))
            .collect::<Vec<_>>();
        felan_json::to_string(&json!({"callable":callable,"metadata":metadata}))
    }
}

fn with_output(tool: &Tool, registered: &[RegisteredTool]) -> Value {
    let mut value =
        json!({"name":tool.name,"description":tool.description,"parameters":tool.parameters});
    if let Some(schema) = find(registered, &tool.name).and_then(|t| t.tool.output_schema()) {
        value["outputSchema"] = schema.clone();
    }
    value
}

fn metadata<'a>(tools: impl IntoIterator<Item = &'a Tool>, registered: &[RegisteredTool]) -> Value {
    Value::Object(tools.into_iter().filter_map(|tool| {
        let t = &find(registered, &tool.name)?.metadata;
        let exposure = match t.exposure {
            ToolExposure::Direct => "direct",
            ToolExposure::ModelOnly => "model-only",
            ToolExposure::Codemode => "codemode",
            ToolExposure::Deferred => "deferred",
            ToolExposure::Hidden => "hidden",
        };
        let mut meta = json!({"exposure":exposure,"guidelines":t.prompt_guidelines});
        if let Some(ns) = &t.namespace {
            meta["namespace"] = json!({"name":ns.name,"aliases":ns.aliases,"description":ns.description,"instructions":ns.instructions});
        }
        Some((tool.name.clone(), meta))
    }).collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Changes {
    descriptions: indexmap::IndexMap<String, String>,
    hidden_declarations: Vec<String>,
}

pub(crate) fn loadout(
    loadout: &ToolLoadout<'_>,
    mode: LocalCodemodeMode,
    budget: Option<f64>,
) -> Result<LoadoutChanges, String> {
    let callable = loadout.callable.iter().map(|t| t.tool.declaration());
    let meta = metadata(callable.clone(), loadout.registered);
    let result = run_loadout(felan_json::to_string(&json!({
        "declared": loadout.declared.iter().map(|t| with_output(t.tool.declaration(), loadout.registered)).collect::<Vec<_>>(),
        "callable": callable.map(|t| with_output(t, loadout.registered)).collect::<Vec<_>>(),
        "metadata": meta,
        "mode": mode.as_str(),
        "budget": budget,
    })))?;
    let value = felan_json::parse(&result).map_err(|e| e.to_string())?;
    let changes: Changes = serde_json::from_value(value).map_err(|e| e.to_string())?;
    Ok(LoadoutChanges {
        descriptions: Some(changes.descriptions),
        hidden_declarations: Some(changes.hidden_declarations),
    })
}

pub(crate) fn init<'js>(ctx: &Ctx<'js>, json: String) -> rquickjs::Result<Object<'js>> {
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

fn run_loadout(json: String) -> Result<String, String> {
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    runtime.set_memory_limit(crate::vm::MEMORY_LIMIT);
    runtime.set_max_stack_size(crate::vm::STACK_LIMIT);
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    context.with(|ctx| {
        let run = || {
            init(&ctx, json)?
                .get::<_, Function>("loadout")?
                .call::<_, String>(())
        };
        use rquickjs::CatchResultExt;
        run().catch(&ctx).map_err(|e| e.to_string())
    })
}
