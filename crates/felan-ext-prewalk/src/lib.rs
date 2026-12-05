//! Same-session planning, plan review and implementation model selection.
mod classification;
mod context;
mod evidence;
mod lifecycle;
mod models;
mod selection;
mod state;
mod tools;

use async_trait::async_trait;
use felan_agent::{CancellationToken, ToolExecutionMode};
use felan_extension::{
    automation::Release,
    config::*,
    hooks::*,
    named_events::*,
    services::{Requirements, SESSIONS_SERVICE},
    ui::{PresentationChange, UiStatusSeverity},
    *,
};
use felan_models::{InputContent, Model, ModelReference};
use models::{Profile, key, target_key};
use serde_json::{Value, json};
use state::Run;
use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::{Arc, LazyLock, Mutex, MutexGuard},
};
use tokio::sync::{Mutex as AsyncMutex, RwLock};

const PACKAGE: &str = "@felan-ai/ext-prewalk";
static DEFINITIONS: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("definitions.json")).expect("static Prewalk definitions")
});
static PROMPTS: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("prompts.json")).expect("static Prewalk prompts")
});
fn prompt(k: &str) -> &'static str {
    PROMPTS[k].as_str().expect("static prompt key")
}
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}
#[derive(Default, Copy, Clone, PartialEq, Eq, Debug)]
enum Phase {
    #[default]
    Idle,
    Armed,
    Planning,
    Reviewing,
    Handoff,
    Implementing,
    Restoring,
}
impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Idle => "idle",
            Self::Armed => "armed",
            Self::Planning => "planning",
            Self::Reviewing => "reviewing",
            Self::Handoff => "handoff",
            Self::Implementing => "implementing",
            Self::Restoring => "restoring",
        })
    }
}
#[derive(Default)]
struct State {
    phase: Phase,
    run: Run,
    generation: u64,
    snapshot: Option<(Model, String)>,
    active_planner: Option<Model>,
    exit: bool,
    anchor: Option<context::Anchor>,
    classified: bool,
    entry_active: bool,
    entry_profile: Option<Profile>,
    profiles: Vec<Profile>,
    release: Option<Release>,
    last_prompt: String,
    request: String,
    plan: Option<String>,
    tasks: Vec<String>,
    depth: Option<String>,
    completion_pending: bool,
    checks: u8,
    accepted: bool,
    review_requested: bool,
    reviewer_ids: HashSet<String>,
    reviewers: HashMap<String, String>,
    reassess: bool,
    savings: Option<(ModelReference, ModelReference)>,
}
struct Flow {
    is_idle: fn(&ExtensionContext) -> Result<bool>,
    api: ExtensionApi,
    child: bool,
    state: Mutex<State>,
    target: String,
    lifetime: CancellationToken,
    pending: RwLock<()>,
    switch: AsyncMutex<()>,
    transition: Mutex<Option<selection::Transition>>,
    internal_thinking: std::sync::atomic::AtomicBool,
    manual_listener: Mutex<Option<Release>>,
}
impl Flow {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
    fn cfg(&self, k: &str) -> &str {
        self.api.config[k]
            .as_str()
            .expect("validated string config")
    }
    fn review(&self) -> bool {
        match self.cfg("planReview") {
            "ask" => true,
            "inherit" => self.cfg("entryApproval") == "ask",
            _ => false,
        }
    }
    fn restore_enabled(&self) -> bool {
        self.api.config["restorePlanner"] == true
    }
    fn status(&self, ctx: &ExtensionContext) -> Result<()> {
        let text = {
            let s = self.state();
            (s.phase != Phase::Idle).then(|| {
                let mut t = format!("Prewalk {}", s.phase);
                if s.phase == Phase::Planning && s.run.continuation_count > 0 {
                    t += &format!(" · {}/3", s.run.continuation_count);
                }
                if s.exit {
                    t += " · exit pending"
                }
                t
            })
        };
        ctx.set_status("prewalk", text.as_deref())
    }
    fn notify(&self, ctx: &ExtensionContext, msg: &str, level: UiStatusSeverity) -> Result<()> {
        if ctx.has_ui {
            if let Some(ui) = &ctx.ui {
                ui.present(PresentationChange::Notify(level, msg))?
            }
        } else {
            eprintln!("{msg}")
        }
        Ok(())
    }
    fn clear(&self, ctx: &ExtensionContext) -> Result<()> {
        let release = {
            let mut s = self.state();
            let release = s.release.take();
            *s = State {
                generation: s.generation + 1,
                last_prompt: std::mem::take(&mut s.last_prompt),
                ..Default::default()
            };
            release
        };
        if let Some(f) = release {
            f()
        }
        self.status(ctx)
    }
    fn fail(&self, ctx: &ExtensionContext, msg: &str) -> Result<()> {
        self.clear(ctx)?;
        self.notify(ctx, msg, UiStatusSeverity::Error)
    }
    fn active(&self, phase: Phase, g: u64) -> bool {
        let s = self.state();
        s.phase == phase && s.generation == g
    }
    fn message(kind: &str, text: &str, display: bool) -> CustomMessage {
        CustomMessage {
            custom_type: kind.into(),
            content: InputContent::Text(text.into()),
            display,
            details: None,
        }
    }
    fn register(self: &Arc<Self>, init: &mut Init<'_>) -> Result<()> {
        let d = &*DEFINITIONS;
        init.register_capability("prewalk", d["capability"]["instructions"].as_str().unwrap())?;
        let r = &init.api.registration;
        for def in d["tools"].as_array().unwrap() {
            let f = self.clone();
            let enter = def["name"] == "enter_prewalk";
            let tool = ExtensionTool {
                declaration: serde_json::from_value(def.clone()).expect("static Prewalk tool"),
                label: def["label"].as_str().unwrap().into(),
                mode: Some(ToolExecutionMode::Sequential),
                replay: None,
                output_schema: None,
                host: init.api.actions.clone(),
                prepare: None,
                execute: Arc::new(move |_, args, signal, _, ctx| {
                    let f = f.clone();
                    Box::pin(async move {
                        if enter {
                            f.enter(&ctx, signal).await
                        } else {
                            f.exit_plan(&ctx, &args, signal).await
                        }
                    })
                }),
            };
            r.register_tool(
                Arc::new(tool),
                ToolMetadata {
                    prompt_snippet: def["promptSnippet"].as_str().map(str::to_owned),
                    ..Default::default()
                },
            )?;
        }
        let f = self.clone();
        r.register_command(
            "prewalk",
            Command {
                description: d["command"]["description"].as_str().map(str::to_owned),
                handler: Arc::new(move |args, ctx| {
                    let f = f.clone();
                    Box::pin(async move { f.command(args, ctx).await })
                }),
            },
        )?;
        macro_rules! on{($event:ty,|$f:ident,$e:ident,$c:ident|$body:block)=>{{let f=self.clone();r.on::<$event>(move|$e,$c|{let $f=f.clone();Box::pin(async move $body)})?;}}}
        on!(SessionShutdown, |f, _e, _ctx| {
            f.lifetime.cancel();
            drop(f.pending.write().await);
            Ok(None)
        });
        on!(SessionStart, |f, _e, ctx| {
            if f.child {
                let mut t = f.api.actions.get_active_tools()?;
                t.retain(|n| !matches!(n.as_str(), "enter_prewalk" | "exit_plan_mode"));
                f.api.actions.set_active_tools(t)?;
            }
            f.status(ctx)?;
            Ok(None)
        });
        on!(Input, |f, e, _ctx| {
            let mut s = f.state();
            if matches!(e.source, InputSource::Interactive | InputSource::Rpc)
                && s.phase == Phase::Implementing
                && s.review_requested
                && !s.accepted
            {
                s.reassess = true
            }
            Ok(None)
        });
        on!(BeforeAgentStart, |f, e, ctx| {
            let Trigger::User { prompt, images } = &e.trigger else {
                return Ok(None);
            };
            f.before_start(ctx, prompt, images.as_ref().map_or(0, Vec::len))
                .await
        });
        on!(Context, |f, e, _ctx| {
            Ok(Some(context::build(&e.messages, &mut f.state())))
        });
        on!(TurnStart, |f, _e, _ctx| {
            let mut s = f.state();
            if s.phase == Phase::Planning {
                s.run.begin(true)
            }
            Ok(None)
        });
        on!(ToolCall, |f, e, _ctx| {
            f.tool_call(e);
            Ok(None)
        });
        on!(TurnEnd, |f, e, ctx| {
            f.turn_end(ctx, e).await?;
            Ok(None)
        });
        on!(AgentBeforeSettle, |f, e, ctx| {
            f.before_settle(ctx, e).await
        });
        on!(MessageEnd, |f, e, _ctx| {
            f.notice(&e.message);
            Ok(None)
        });
        on!(ModelSelect, |f, e, ctx| {
            f.selected_model(ctx, &e.model)?;
            Ok(None)
        });
        on!(ThinkingLevelSelect, |f, e, ctx| {
            f.selected_thinking(ctx, json!(e.level).as_str().unwrap(), false)?;
            Ok(None)
        });
        on!(AgentSettled, |f, _e, ctx| {
            f.settled(ctx).await?;
            Ok(None)
        });
        let f = self.clone();
        r.on_event::<RunHold>(RUN_HOLD_EVENT, move |h| {
            if f.state().phase != Phase::Idle {
                h.refuse("Prewalk is active and keeps its phase in memory.")
            }
            Ok(())
        })?;
        on!(SessionShutdown, |f, _e, ctx| {
            if let Some(release) = f.manual_listener.lock().unwrap().take() {
                release();
            }
            if f.state().snapshot.is_some() && f.restore_enabled() {
                f.restore(ctx).await?;
            } else if f.state().phase != Phase::Idle {
                f.clear(ctx)?;
            }
            Ok(None)
        });
        if let Some(a) = &self.api.automation.selection {
            let weak = Arc::downgrade(self);
            *self.manual_listener.lock().unwrap() =
                Some(a.on_manual_thinking_selection(Arc::new(move || {
                    if let Some(f) = weak.upgrade() {
                        let ctx = f.api.actions.context();
                        let _ = f.selected_thinking(
                            &ctx,
                            ctx.thinking_level.as_deref().unwrap_or("off"),
                            true,
                        );
                    }
                })));
        }
        if let Some(c) = &self.api.automation.turn_classification {
            c.register(Arc::new(classification::Entry(Arc::downgrade(self))))?;
        }
        Ok(())
    }
}
#[derive(Default)]
pub struct PrewalkExtension;
#[async_trait]
impl Extension for PrewalkExtension {
    fn name(&self) -> &str {
        PACKAGE
    }
    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![SESSIONS_SERVICE.key()],
            ..Default::default()
        }
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        let d = &DEFINITIONS["config"];
        Some(ConfigDefinition {
            id: "prewalk".into(),
            title: "Prewalk".into(),
            fields: d["fields"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, f)| {
                    let mut field = ConfigField::new(
                        if f["type"] == "boolean" {
                            FieldType::Boolean
                        } else {
                            FieldType::String
                        },
                        f["default"].clone(),
                        f["description"].as_str().unwrap(),
                    );
                    field.values = f["values"]
                        .as_array()
                        .map(|a| a.iter().map(|v| v.as_str().unwrap().into()).collect());
                    if k == "targetModel" {
                        field.validate = Some(Arc::new(|v| {
                            target_key(v.as_str()?)
                                .is_none()
                                .then(|| "must be a model tier or provider/model-id".into())
                        }));
                    }
                    (k.clone(), field)
                })
                .collect(),
        })
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let child = init.api.services.get(&SESSIONS_SERVICE)?.is_some_and(|s| {
            let c = s.current();
            c.id != c.root
        });
        Flow::new(&init.api, child, |ctx| ctx.session()?.is_idle()).register(init)
    }
}
impl Flow {
    fn new(
        api: &ExtensionApi,
        child: bool,
        is_idle: fn(&ExtensionContext) -> Result<bool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            is_idle,
            api: api.clone(),
            child,
            state: Default::default(),
            target: target_key(api.config["targetModel"].as_str().unwrap()).unwrap(),
            lifetime: Default::default(),
            pending: Default::default(),
            switch: Default::default(),
            transition: Default::default(),
            internal_thinking: Default::default(),
            manual_listener: Default::default(),
        })
    }
}

#[cfg(test)]
mod tests;
