use crate::{
    detect::DetectedClaudeCodeCli,
    mcp::{Bridge, Mailbox},
    query::{Environment, Observer, Query},
};
use felan_extension::{
    Result,
    config::Config,
    ui::{ContextUi, PresentationChange, UiStatusSeverity},
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use tokio::sync::OnceCell;

pub(crate) struct Pipe {
    query: Option<Query>,
    mailbox: Arc<Mailbox>,
    frames: VecDeque<Value>,
    live: bool,
    idle: bool,
    steered: bool,
    turn: u64,
}

impl Pipe {
    pub(crate) async fn start(
        cli: &DetectedClaudeCodeCli,
        request: Value,
        ui: Option<Arc<dyn ContextUi>>,
    ) -> Result<Self> {
        let mut options = request["options"].clone();
        let cwd = options["cwd"]
            .as_str()
            .ok_or("Missing Claude Code working directory")?
            .to_owned();
        let agent_dir = &request["agentDir"];
        let mut frames = VecDeque::new();
        if !request["diagnostic"].is_null() {
            diagnostic(agent_dir, "empty_prompt", request["diagnostic"].clone()).await;
        }
        if request["history"].is_array() {
            let rebuilt = host_helper(&json!({"agentDir":agent_dir,"cwd":cwd,"model":options["extraArgs"]["model"],"history":request["history"],"previous":request["previous"],"rotate":request["rotate"]})).await?;
            if let Some(resume) = rebuilt.get("resume") {
                options["resume"] = resume.clone();
            }
            for warning in rebuilt["warnings"].as_array().into_iter().flatten() {
                frames.push_back(json!({"sessionWarning":warning}));
            }
        }
        let env = child_env(&request["settings"], false);
        let inherited = ANTHROPIC_KEYS
            .iter()
            .any(|key| env.contains_key(std::ffi::OsStr::new(key)));
        frames.push_back(json!({"inherited":inherited}));
        let mailbox = Arc::new(Mailbox::default());
        let bridge = request["tools"]
            .as_array()
            .filter(|a| !a.is_empty())
            .map(|tools| Bridge::start(tools, mailbox.clone()))
            .transpose()?;
        let calls = mailbox.clone();
        let observer: Observer = Box::new(move |message| {
            let names = calls.answered(message);
            if names.is_empty() {
                return false;
            }
            if let Some(ui) = &ui {
                let names = names.join(", ");
                let _ = ui.present(PresentationChange::Notify(UiStatusSeverity::Warning, &format!("Claude Code stopped waiting for {names}. The tool keeps running, and its result continues the turn on a new Claude Code process.")));
            }
            true
        });
        let live = request["live"] == true;
        let mut query = Query::spawn(cli, Path::new(&cwd), &env, &options, bridge, Some(observer));
        if let Ok(q) = &query {
            if let Err(e) = q.models(&options).await {
                query = Err(e);
            } else if let Err(e) = q.prompt(request["prompt"].clone(), false).await {
                query = Err(e);
            } else if request["op"] == "summary" {
                q.end_input().await;
            }
        }
        let query = match query {
            Ok(query) => Some(query),
            Err(error) => {
                frames.push_back(json!({"queryError":error}));
                None
            }
        };
        Ok(Self {
            query,
            mailbox,
            frames,
            live,
            idle: false,
            steered: false,
            turn: 0,
        })
    }

    pub(crate) fn park(&self) {
        self.mailbox.parked(true);
    }

    pub(crate) fn was_discarded(&self) -> bool {
        self.mailbox.was_discarded()
    }

    pub(crate) async fn send(&mut self, control: &Value) -> Result<()> {
        let query = self.query.as_mut().ok_or("Claude Code session closed")?;
        if self.mailbox.parked(false) {
            return Err("Claude Code session closed".into());
        }
        if self.idle && query.has_unread_turn() {
            self.frames.push_back(json!({"stale":true,"rotate":true}));
            return Err("Claude Code session closed".into());
        }
        if let Some(effort) = control["effort"].as_str() {
            let change = query.control(
                json!({"subtype":"apply_flag_settings","settings":{"effortLevel":effort}}),
            );
            if !matches!(
                tokio::time::timeout(Duration::from_secs(10), change).await,
                Ok(Ok(_))
            ) {
                self.frames.push_back(json!({"retry":true}));
                return Ok(());
            }
        }
        self.idle = false;
        self.turn += 1;
        let mut results = control["results"]
            .as_array()
            .into_iter()
            .flatten()
            .peekable();
        let prompt = control.get("prompt").filter(|p| !p.is_null());
        let has_results = results.peek().is_some();
        self.steered = prompt.is_some() && has_results;
        if has_results {
            self.frames.push_back(json!({"continued":self.turn}));
        }
        if let Some(prompt) = prompt
            && let Err(error) = query.prompt(prompt.clone(), self.steered).await
        {
            return Err(error);
        }
        for result in results {
            self.mailbox.deliver(result);
        }
        Ok(())
    }

    pub(crate) async fn next(&mut self) -> Result<Value> {
        if let Some(frame) = self.frames.pop_front() {
            return Ok(frame);
        }
        let Some(query) = &mut self.query else {
            return Ok(json!({"end":true}));
        };
        let Some(message) = query.next().await? else {
            return Ok(json!({"end":true}));
        };
        if self.idle && message["type"] != "system" {
            query.end_input().await;
            return Ok(json!({"stale":true,"rotate":true}));
        }
        if message["type"] == "result"
            && message["subtype"] == "success"
            && message["is_error"] != true
        {
            if self.steered || !self.live {
                query.end_input().await;
            } else {
                self.idle = true;
            }
        }
        let mut frame = json!({"turn":self.turn});
        frame["message"] = message;
        Ok(frame)
    }

    pub(crate) async fn retire(mut self) -> (bool, bool) {
        let mut stale = false;
        let mut rotate = false;
        let drain = async {
            if let Some(query) = &self.query {
                query.end_input().await;
            }
            loop {
                match self.next().await {
                    Ok(frame) if frame["end"] != true => {
                        stale |= frame["stale"] == true;
                        rotate |= frame["rotate"] == true;
                    }
                    Ok(_) => break,
                    Err(_) => {
                        if self.idle {
                            stale = true;
                            rotate = true;
                        }
                        break;
                    }
                }
            }
        };
        if tokio::time::timeout(Duration::from_secs(10), drain)
            .await
            .is_err()
        {
            stale = true;
            rotate = true;
        }
        self.close().await;
        (stale, rotate)
    }

    pub(crate) async fn discard(self) {
        self.mailbox
            .release("Context was compacted; this query was discarded.");
        self.close().await;
    }

    pub(crate) async fn close(mut self) {
        self.mailbox.release("Query ended");
        if let Some(query) = self.query.take() {
            query.close().await;
        }
    }
}

const ANTHROPIC_KEYS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
];
fn child_env(config: &Value, probe: bool) -> Environment {
    let mut env: Environment = std::env::vars_os().collect();
    env.insert("ENABLE_CLAUDEAI_MCP_SERVERS".into(), "0".into());
    env.insert("DISABLE_AUTO_COMPACT".into(), "1".into());
    if probe {
        for key in [
            "DISABLE_ERROR_REPORTING",
            "DISABLE_AUTOUPDATER",
            "DISABLE_BUG_COMMAND",
        ] {
            env.entry(key.into()).or_insert_with(|| "1".into());
        }
    } else {
        env.insert(
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
            "1".into(),
        );
    }
    if config["inheritAnthropicEnvironment"] != true {
        for key in ANTHROPIC_KEYS {
            env.remove(std::ffi::OsStr::new(key));
        }
    }
    env
}

struct ProbeKey {
    cli: DetectedClaudeCodeCli,
    inherit: bool,
}
type Models = Arc<OnceCell<Result<Vec<Value>>>>;
static SUPPORTED_MODELS: LazyLock<Mutex<Option<(ProbeKey, Models)>>> =
    LazyLock::new(|| Mutex::new(None));

pub(crate) async fn probe(cli: &DetectedClaudeCodeCli, config: &Config) -> Result<Vec<Value>> {
    let inherit = config.get("inheritAnthropicEnvironment") == Some(&Value::Bool(true));
    let cell = {
        let mut current = SUPPORTED_MODELS.lock().unwrap();
        if let Some((key, result)) = &*current
            && key.cli == *cli
            && key.inherit == inherit
        {
            result.clone()
        } else {
            let result = Arc::new(OnceCell::new());
            *current = Some((
                ProbeKey {
                    cli: cli.clone(),
                    inherit,
                },
                result.clone(),
            ));
            result
        }
    };
    let result = cell.get_or_init(|| probe_once(cli, config)).await.clone();
    if result.is_err() {
        let mut current = SUPPORTED_MODELS.lock().unwrap();
        if current
            .as_ref()
            .is_some_and(|(_, cached)| Arc::ptr_eq(cached, &cell))
        {
            *current = None;
        }
    }
    result
}

async fn probe_once(cli: &DetectedClaudeCodeCli, config: &Config) -> Result<Vec<Value>> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let options = json!({"tools":[],"strictMcpConfig":true,"persistSession":false});
    let env = child_env(&json!(config), true);
    let query = Query::spawn(cli, &cwd, &env, &options, None, None)?;
    let model_list = tokio::time::timeout(Duration::from_secs(20), query.models(&options))
        .await
        .map_err(|_| "Claude Code did not list its models within 20s".to_owned())
        .and_then(|r| r);
    query.close().await;
    let models = model_list?;
    if models.is_empty() {
        return Err("Claude Code did not list any models".into());
    }
    Ok(models
        .into_iter()
        .map(|r| {
            let mut row = json!({"value":r["value"]});
            if let Some(resolved) = r["resolvedModel"].as_str() {
                row["resolvedModel"] = resolved.into();
            }
            row
        })
        .collect())
}

const HOST_HELPER: &str = concat!(
    include_str!("../helper/history.mjs"),
    "\n",
    include_str!("../helper/logging.mjs"),
    "\n",
    include_str!("../helper/host.mjs")
);

async fn host_helper(request: &Value) -> Result<Value> {
    use std::process::Stdio;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        process::Command,
    };
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        let mut child = Command::new("node")
            .args(["--input-type=module", "--eval", HOST_HELPER])
            .env_remove("NODE_OPTIONS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut input = child.stdin.take().expect("piped stdin");
        let mut output = child
            .stdout
            .take()
            .expect("piped stdout")
            .take(1024 * 1024 + 1);
        let mut data = Vec::new();
        let send = async {
            input
                .write_all(felan_json::to_string(request).as_bytes())
                .await?;
            drop(input);
            Ok::<_, std::io::Error>(())
        };
        tokio::try_join!(send, output.read_to_end(&mut data))?;
        if data.len() > 1024 * 1024 || !child.wait().await?.success() {
            return Err(std::io::Error::other("Claude Code history helper failed"));
        }
        Ok(data)
    })
    .await
    .map_err(|_| "Claude Code history helper timed out".to_owned())?
    .map_err(|e| e.to_string())?;
    if result.is_empty() {
        return Ok(Value::Null);
    }
    felan_json::parse(&String::from_utf8_lossy(&result)).map_err(|e| e.to_string())
}

pub(crate) async fn diagnostic(agent_dir: &Value, label: &str, data: Value) {
    let _ = host_helper(&json!({"agentDir":agent_dir,"label":label,"data":data})).await;
}
