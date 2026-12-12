use crate::{
    detect::DetectedClaudeCodeCli,
    logging::Logs,
    mcp::{Bridge, Mailbox},
    query::{Environment, Observer, Query},
    rebuild,
};
use felan_extension::{
    Result,
    config::Config,
    ui::{ContextUi, PresentationChange, UiStatusSeverity},
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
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
    logs: Arc<Logs>,
    record_stream: bool,
}

impl Pipe {
    pub(crate) async fn start(
        cli: &DetectedClaudeCodeCli,
        mut request: Value,
        ui: Option<Arc<dyn ContextUi>>,
    ) -> Result<Self> {
        let mut options = request["options"].clone();
        let cwd = options["cwd"]
            .as_str()
            .ok_or("Missing Claude Code working directory")?
            .to_owned();
        let agent_dir = Path::new(
            request["agentDir"]
                .as_str()
                .ok_or("Missing Felan agent directory")?,
        );
        let logs = Arc::new(Logs::new(agent_dir));
        let summary = request["op"] == "summary";
        let mut frames = VecDeque::new();
        if !request["diagnostic"].is_null() {
            logs.diagnostic("empty_prompt", request["diagnostic"].clone());
        }
        if let Value::Array(history) = request["history"].take() {
            let cwd = Path::new(&cwd);
            let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
            let rebuilt = rebuild::rebuild(
                history,
                cwd,
                options["extraArgs"]["model"].as_str(),
                request["previous"].as_str(),
                request["rotate"] == true,
                claude_dir.as_deref(),
            )?;
            if let Some(resume) = rebuilt.resume {
                options["resume"] = json!(resume);
            }
            for warning in rebuilt.integrity_warnings {
                if let Some(notice) =
                    logs.integrity(&warning.message, cwd, &warning.path, ui.is_some())
                {
                    frames.push_back(json!({"sessionWarning":notice}));
                }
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
        let observer_logs = logs.clone();
        let observer: Observer = Box::new(move |message| {
            let names = calls.answered(message);
            if names.is_empty() {
                return false;
            }
            if !summary {
                observer_logs.record(message);
            }
            if let Some(ui) = &ui {
                let names = names.join(", ");
                let _ = ui.present(PresentationChange::Notify(UiStatusSeverity::Warning, &format!("Claude Code stopped waiting for {names}. The tool keeps running, and its result continues the turn on a new Claude Code process.")));
            }
            true
        });
        let live = request["live"] == true;
        let cli_log = logs.configure_cli(
            if summary {
                "compact-summary"
            } else {
                "provider"
            },
            &mut options,
        );
        let mut query = Query::spawn(
            cli,
            Path::new(&cwd),
            &env,
            &options,
            bridge,
            Some(observer),
            cli_log,
        );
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
            logs,
            record_stream: !summary,
        })
    }

    pub(crate) fn park(&self) {
        self.mailbox.parked(true);
    }

    pub(crate) fn was_discarded(&self) -> bool {
        self.mailbox.was_discarded()
    }

    pub(crate) async fn send(&mut self, control: &Value) -> Result<Option<String>> {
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
                return Ok(None);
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
        let mut missed_steer = None;
        if let Some(prompt) = prompt
            && let Err(error) = query.prompt(prompt.clone(), self.steered).await
        {
            if !self.steered {
                return Err(error);
            }
            self.logs.debug(format_args!(
                "provider: steer push rejected, delivering tool result anyway: {error}"
            ));
            missed_steer = Some(error);
        }
        for result in results {
            self.mailbox.deliver(result);
        }
        Ok(missed_steer)
    }

    pub(crate) async fn finish_rejected_steer(mut self) {
        if let Some(query) = self.query.take() {
            // The CLI can still read the tool reply while its stdin is closing.
            query.close().await;
        }
        self.mailbox.release("Query ended");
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
        if self.record_stream {
            self.logs.record(&message);
        }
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
        if message["type"] == "rate_limit_event"
            && message["rate_limit_info"]["status"] == "rejected"
            && let Some(seconds) = message["rate_limit_info"]["resetsAt"].as_f64()
            && let Some(reset) = crate::rate_limit::reset_time(seconds).await
        {
            frame["resetTime"] = json!(reset);
        }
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

pub(crate) async fn probe(
    cli: &DetectedClaudeCodeCli,
    config: &Config,
    agent_dir: &Path,
) -> Result<Vec<Value>> {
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
    let result = cell
        .get_or_init(|| probe_once(cli, config, agent_dir))
        .await
        .clone();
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

async fn probe_once(
    cli: &DetectedClaudeCodeCli,
    config: &Config,
    agent_dir: &Path,
) -> Result<Vec<Value>> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let mut options = json!({"tools":[],"strictMcpConfig":true,"persistSession":false});
    let env = child_env(&json!(config), true);
    let cli_log = Logs::new(agent_dir).configure_cli("supported-models", &mut options);
    let query = Query::spawn(cli, &cwd, &env, &options, None, None, cli_log)?;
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
