use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
    sync::{Arc, Mutex},
    time::Instant,
};

use felan_agent::CancellationToken;
use rquickjs::{
    CatchResultExt, Context, Ctx, Error, Function, Object, Runtime, Value as JsValue,
    context::EvalOptions, function::Opt,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

pub(crate) const MEMORY_LIMIT: usize = 256 * 1024 * 1024;
pub(crate) const STACK_LIMIT: usize = 512 * 1024;

pub(crate) enum Output {
    Text(String),
    Console(String),
    Image { data: String, mime: String },
}

pub(crate) struct OutputBuffer(Mutex<Option<Vec<Output>>>);

impl OutputBuffer {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(Some(Vec::new())))
    }

    pub(crate) fn push(&self, item: Output) {
        if let Some(items) = self.0.lock().unwrap().as_mut() {
            items.push(item);
        }
    }

    pub(crate) fn take(&self) -> Vec<Output> {
        self.0.lock().unwrap().take().unwrap_or_default()
    }
}

pub(crate) struct Call {
    pub id: u32,
    pub name: String,
    pub args: Option<String>,
}

pub(crate) enum Request {
    Tool(Call),
    Discovery { id: u32, wait_for: Vec<String> },
}

pub(crate) enum Reply {
    Tool {
        id: u32,
        value: Result<Option<String>, String>,
    },
    Discovery {
        id: u32,
        catalog: Result<Arc<str>, String>,
    },
}

#[derive(Default)]
pub(crate) struct Success {
    pub value: Option<Value>,
    pub set: Map<String, Value>,
    pub delete: Vec<String>,
}

#[derive(Deserialize)]
struct ScriptError {
    name: Option<String>,
    message: String,
    stack: Option<String>,
}

pub(crate) struct Outcome {
    pub output: Vec<Output>,
    pub result: Result<Success, String>,
}

enum Done {
    Ok(Option<String>, String),
    Error(String),
}

fn bridge_error(detail: &str) -> String {
    format!(
        "Script sandbox failed: Sandbox bridge broken: {detail}. The script may have modified built-ins such as a prototype's toJSON."
    )
}

fn parse(text: &str, what: &str) -> Result<Value, String> {
    felan_json::parse(text).map_err(|_| bridge_error(&format!("{what} is not valid JSON")))
}

fn convert(done: Done) -> Result<Success, String> {
    match done {
        Done::Error(error) => {
            let value = parse(&error, "script error")?;
            if !value.is_object() {
                return Err(bridge_error("script error is not an object"));
            }
            let error: ScriptError = serde_json::from_value(value)
                .map_err(|_| bridge_error("script error is malformed"))?;
            Err(error.stack.unwrap_or_else(|| {
                format!(
                    "{}: {}",
                    error.name.as_deref().unwrap_or("Error"),
                    error.message
                )
            }))
        }
        Done::Ok(value, writes) => {
            let value = value.map(|s| parse(&s, "return value")).transpose()?;
            let writes = parse(&writes, "store writes")?;
            let mut result = Success {
                value,
                ..Default::default()
            };
            for write in writes
                .as_array()
                .ok_or_else(|| bridge_error("store writes are not an array"))?
            {
                let malformed = || bridge_error("store writes contain a malformed entry");
                let items = write.as_array().ok_or_else(malformed)?;
                match items.as_slice() {
                    [Value::String(key)] => result.delete.push(key.clone()),
                    [Value::String(key), Value::String(value)] => {
                        if key != "__proto__" {
                            result.set.insert(
                                key.clone(),
                                parse(
                                    value,
                                    &format!(
                                        "store value for {}",
                                        felan_json::to_string(&json!(key))
                                    ),
                                )?,
                            );
                        }
                    }
                    _ => return Err(malformed()),
                }
            }
            Ok(result)
        }
    }
}

struct State {
    finished: Cell<bool>,
    done: RefCell<Option<Done>>,
    globals: RefCell<VecDeque<Call>>,
}

fn string(value: &JsValue<'_>) -> rquickjs::Result<String> {
    value
        .as_string()
        .ok_or_else(|| Error::new_from_js(value.type_name(), "string"))?
        .to_string_lossy()
}

fn optional_string(value: Option<JsValue<'_>>) -> rquickjs::Result<Option<String>> {
    value
        .filter(|v| !v.is_undefined())
        .as_ref()
        .map(string)
        .transpose()
}

fn describe_exception(ctx: &Ctx<'_>) -> String {
    let error = ctx.catch();
    let Some(error) = error.as_object() else {
        return "Error".into();
    };
    let name = error
        .get::<_, String>("name")
        .unwrap_or_else(|_| "Error".into());
    let msg = error.get::<_, String>("message").unwrap_or_default();
    let stack = error.get::<_, String>("stack").unwrap_or_default();
    let mut head = if msg.is_empty() {
        name
    } else {
        format!("{name}: {msg}")
    };
    if !stack.trim_end().is_empty() {
        head.push('\n');
        head.push_str(stack.trim_end());
    }
    head
}

fn eval<'js, T: rquickjs::FromJs<'js>>(
    ctx: &Ctx<'js>,
    code: &str,
    filename: &str,
) -> rquickjs::Result<T> {
    let mut options = EvalOptions::default();
    options.strict = false;
    options.filename = Some(filename.into());
    ctx.eval_with_options(code, options)
}

fn settle_discovery<'js>(
    ctx: &Ctx<'js>,
    settle: &Function<'js>,
    discover: &Function<'js>,
    call: Call,
) -> rquickjs::Result<()> {
    match discover.call::<_, JsValue>((call.name, call.args.as_deref().unwrap_or("[]"))) {
        Ok(payload) => settle.call((call.id, true, payload)),
        Err(Error::Exception) => {
            let exception = ctx.catch();
            let message = exception
                .as_object()
                .and_then(|e| e.get::<_, String>("message").ok())
                .unwrap_or_default();
            settle.call((call.id, false, message))
        }
        Err(error) => Err(error),
    }
}

fn run<'js>(
    ctx: Ctx<'js>,
    args: VmArguments,
    state: &Rc<State>,
    mut replies: mpsc::UnboundedReceiver<Reply>,
) -> Result<Success, String> {
    let VmArguments {
        code,
        catalog,
        pending,
        store,
        calls,
        cancelled,
        deadline,
        output,
    } = args;
    let setup = || -> rquickjs::Result<(Object<'js>, Function<'js>)> {
        let catalog = super::catalog::init(&ctx, &catalog)?;
        let catalog: Object = catalog.get::<_, Function>("runtime")?.call(())?;
        let tools: String = catalog.get("tools")?;
        let discover = catalog.get("discover")?;
        let globals: String = catalog.get("globals")?;
        let state = state.clone();
        let requests = calls.clone();
        let bridge = Function::new(
            ctx.clone(),
            move |kind: String,
                  a: JsValue,
                  b: JsValue,
                  Opt(c): Opt<JsValue>|
                  -> rquickjs::Result<()> {
                if state.finished.get() {
                    return Ok(());
                }
                match kind.as_str() {
                    "call" | "global" => {
                        let call = Call {
                            id: a.as_int().unwrap_or_default() as u32,
                            name: string(&b)?,
                            args: optional_string(c)?,
                        };
                        if kind == "call" {
                            let _ = requests.blocking_send(Request::Tool(call));
                        } else {
                            state.globals.borrow_mut().push_back(call);
                        }
                    }
                    "output" => {
                        let text = string(&b)?;
                        output.push(
                            match a.as_string().map(|s| s.to_string()).transpose()?.as_deref() {
                                Some("console") => Output::Console(text),
                                Some("image") => Output::Image {
                                    data: text,
                                    mime: optional_string(c)?.unwrap_or_default(),
                                },
                                _ => Output::Text(text),
                            },
                        );
                    }
                    "done" => {
                        let done = if a.as_bool() == Some(true) {
                            Done::Ok(
                                optional_string(Some(b))?,
                                optional_string(c)?.unwrap_or_default(),
                            )
                        } else {
                            Done::Error(string(&b)?)
                        };
                        state.done.replace(Some(done));
                        state.finished.set(true);
                    }
                    _ => {}
                }
                Ok(())
            },
        )?;
        let prelude: Function = eval(&ctx, include_str!("prelude.js"), "codemode-prelude.js")?;
        let api = prelude.call((
            bridge,
            tools,
            globals,
            store,
            felan_json::to_string(&json!(pending)),
        ))?;
        Ok((api, discover))
    };
    let (api, discover) = setup()
        .catch(&ctx)
        .map_err(|e| format!("Script sandbox failed: {e}"))?;
    let mut drive = || -> rquickjs::Result<()> {
        let run: Function = api.get("run")?;
        let settle: Function = api.get("settle")?;
        let stalled: Function = api.get("stalled")?;
        let script: Function = eval(&ctx, &format!("(async () => {{{code}\n}})"), "codemode.js")?;
        run.call::<_, ()>((script,))?;
        let mut discovery_calls = HashMap::new();
        let mut latest_catalog: Option<(Arc<str>, Object<'js>)> = None;
        loop {
            if state.finished.get()
                || cancelled.is_cancelled()
                || deadline.is_some_and(|d| Instant::now() >= d)
            {
                break;
            }
            ctx.drain_jobs().map_err(|_| Error::Unknown)?;
            if state.finished.get() || stalled.call::<_, bool>(())? {
                break;
            }
            let global = state.globals.borrow_mut().pop_front();
            if let Some(call) = global {
                if pending.is_empty() {
                    settle_discovery(&ctx, &settle, &discover, call)?;
                } else {
                    let id = call.id;
                    discovery_calls.insert(id, (call, false));
                    let _ = calls.blocking_send(Request::Discovery {
                        id,
                        wait_for: Vec::new(),
                    });
                }
                continue;
            }
            let Some(reply) = replies.blocking_recv() else {
                break;
            };
            match reply {
                Reply::Tool { id, value } => match value {
                    Ok(Some(text)) => settle.call::<_, ()>((id, true, text))?,
                    Ok(None) => settle.call::<_, ()>((id, true))?,
                    Err(text) => settle.call::<_, ()>((id, false, text))?,
                },
                Reply::Discovery { id, catalog } => {
                    let Some((call, waited)) = discovery_calls.remove(&id) else {
                        continue;
                    };
                    let snapshot = match catalog {
                        Ok(snapshot) => snapshot,
                        Err(text) => {
                            settle.call::<_, ()>((id, false, text))?;
                            continue;
                        }
                    };
                    if latest_catalog
                        .as_ref()
                        .is_none_or(|(last, _)| !Arc::ptr_eq(last, &snapshot))
                    {
                        let object = super::catalog::init(&ctx, &snapshot)?;
                        latest_catalog = Some((snapshot, object));
                    }
                    let Some((_, catalog)) = &latest_catalog else {
                        continue;
                    };
                    if !waited {
                        let named: Function = catalog.get("named")?;
                        let wait_for: Vec<String> =
                            named.call((&call.name, call.args.as_deref().unwrap_or("[]")))?;
                        if !wait_for.is_empty() {
                            discovery_calls.insert(id, (call, true));
                            let _ = calls.blocking_send(Request::Discovery { id, wait_for });
                            continue;
                        }
                    }
                    settle_discovery(&ctx, &settle, &catalog.get("discover")?, call)?;
                }
            }
        }
        Ok(())
    };
    let result = drive();
    if let Some(done) = state.done.take() {
        return convert(done);
    }
    match result {
        Err(Error::Exception) => Err(describe_exception(&ctx)),
        Err(Error::Unknown) => Err("Script sandbox failed: Error: Promise job failed".into()),
        Err(error) => Err(format!("Script sandbox failed: {error}")),
        Ok(()) => Err("Script aborted: Execution aborted".into()),
    }
}

pub(crate) struct VmArguments {
    pub code: String,
    pub catalog: String,
    pub store: String,
    pub calls: mpsc::Sender<Request>,
    pub pending: Vec<String>,
    pub cancelled: CancellationToken,
    pub deadline: Option<Instant>,
    pub output: Arc<OutputBuffer>,
}

pub(crate) fn execute(
    args: VmArguments,
    replies: mpsc::UnboundedReceiver<Reply>,
) -> Result<Success, String> {
    let state = Rc::new(State {
        finished: Cell::new(false),
        done: RefCell::new(None),
        globals: RefCell::new(VecDeque::new()),
    });
    let runtime = Runtime::new().map_err(|e| format!("Script sandbox failed: {e}"))?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(STACK_LIMIT);
    let flag = state.clone();
    let cancelled = args.cancelled.clone();
    let deadline = args.deadline;
    runtime.set_interrupt_handler(Some(Box::new(move || {
        flag.finished.get()
            || cancelled.is_cancelled()
            || deadline.is_some_and(|d| Instant::now() >= d)
    })));
    let context = Context::full(&runtime).map_err(|e| format!("Script sandbox failed: {e}"))?;
    context.with(|ctx| run(ctx, args, &state, replies))
}
