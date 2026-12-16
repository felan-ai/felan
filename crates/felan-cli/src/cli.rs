use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use crate::{config, daemon, savings, suggestions::suggest_top_level_command, update};

pub const THINKING_LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Text,
    Json,
}

#[derive(Debug)]
pub struct TuiOptions {
    pub daemon_runtime: Option<PathBuf>,
    pub continue_recent: bool,
    pub resume: bool,
    pub session_id: Option<String>,
    pub session_dir: Option<PathBuf>,
    pub verbose: bool,
    pub initial_message: Option<String>,
    pub config: Option<Value>,
    pub presentation: Value,
    pub extension_paths: Vec<PathBuf>,
    pub restart_args: Vec<String>,
}

#[derive(Debug)]
pub struct AcpOptions {
    pub daemon_runtime: Option<PathBuf>,
    pub login: bool,
}

#[derive(Debug)]
pub struct HeadlessOptions {
    pub daemon_runtime: Option<PathBuf>,
    pub continue_recent: bool,
    pub session_id: Option<String>,
    pub session_dir: Option<PathBuf>,
    pub initial_message: String,
    pub config: Option<Value>,
    pub mode: Mode,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
}

pub(crate) enum Invocation {
    Print(String),
    Headless(HeadlessOptions),
    Tui(TuiOptions),
    Acp(AcpOptions),
    Daemon(daemon::Options),
    Savings(savings::Options),
    Update(update::Options),
    Voice(crate::voice::Options),
}

pub(crate) fn parse(args: &[String]) -> Result<Invocation, String> {
    if let Some(suggested) = suggest_top_level_command(args) {
        let mut command = vec![suggested.to_owned()];
        command.extend_from_slice(&args[1..]);
        return Err(format!(
            "Unknown command: {}. Did you mean: felan {}?\nUse felan -- <message> to send this as a prompt.",
            args[0],
            command.join(" ")
        ));
    }
    match args.first().map(String::as_str) {
        Some("daemon") => return daemon::parse(&args[1..]),
        Some("savings") => return savings::parse(&args[1..]),
        Some("update") => return update::parse(&args[1..]),
        Some("voice") => return crate::voice::parse(&args[1..]),
        Some("acp") => return parse_acp(&args[1..]),
        Some("login")
            if std::env::var_os(felan_client::application::TRIAL_HOME_ENV).is_some()
                && !args.iter().any(|arg| arg == "--daemon-runtime") =>
        {
            return parse_acp(args);
        }
        _ => {}
    }
    let mut tui = TuiOptions {
        daemon_runtime: None,
        continue_recent: false,
        resume: false,
        session_id: None,
        session_dir: None,
        verbose: false,
        initial_message: None,
        config: None,
        presentation: json!({}),
        extension_paths: Vec::new(),
        restart_args: Vec::new(),
    };
    let (mut mode, mut provider, mut model, mut thinking) = (None, None, None, None);
    let mut parts = Vec::new();
    let mut values = json!({});
    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        let value = |iter: &mut std::slice::Iter<'_, String>, description: &str| {
            iter.next()
                .filter(|v| !v.starts_with('-'))
                .cloned()
                .ok_or_else(|| format!("{argument} requires {description}"))
        };
        match argument.as_str() {
            "--" => {
                parts.extend(iter.map(String::as_str));
                break;
            }
            "-c" | "--continue" => tui.continue_recent = true,
            "-r" | "--resume" => tui.resume = true,
            "--mode" => {
                mode = Some(match iter.next().map(String::as_str) {
                    Some("text") => Mode::Text,
                    Some("json") => Mode::Json,
                    _ => return Err("--mode requires text or json".into()),
                })
            }
            "--provider" => provider = Some(value(&mut iter, "a value")?),
            "--model" => model = Some(value(&mut iter, "a value")?),
            "--thinking" => {
                let requested = value(&mut iter, "a value")?;
                if !THINKING_LEVELS.contains(&requested.as_str()) {
                    return Err(format!(
                        "Invalid thinking level \"{requested}\". Valid values: {}",
                        THINKING_LEVELS.join("|")
                    ));
                }
                thinking = Some(requested);
            }
            "-e" | "--extension" => {
                let raw = value(&mut iter, "a local extension path")?;
                let path = extension_path(&raw)?;
                tui.restart_args
                    .extend([argument.clone(), path.to_string_lossy().into_owned()]);
                tui.extension_paths.push(path);
            }
            "--session" => tui.session_id = Some(value(&mut iter, "an id")?),
            "--session-dir" => tui.session_dir = Some(value(&mut iter, "a directory")?.into()),
            "--daemon-runtime" => {
                let raw = iter
                    .next()
                    .filter(|value| Path::new(value).is_absolute())
                    .ok_or("--daemon-runtime requires an absolute isolated directory")?;
                tui.restart_args.extend([argument.clone(), raw.clone()]);
                tui.daemon_runtime = Some(raw.into());
            }
            "--verbose" => {
                tui.verbose = true;
                tui.restart_args.push(argument.clone());
            }
            "-h" | "--help" => return Ok(Invocation::Print(config::help())),
            "-v" | "--version" => return Ok(Invocation::Print(config::version().to_owned())),
            "--diagnostics" => return Ok(Invocation::Print(config::diagnostics().join("\n"))),
            arg if arg.starts_with("--") => {
                let (name, raw, negate) = if let Some(name) = arg.strip_prefix("--no-") {
                    (name, Some("false"), true)
                } else if let Some((name, raw)) = arg[2..].split_once('=') {
                    (name, Some(raw), false)
                } else {
                    (&arg[2..], None, false)
                };
                let option = config::find(name)
                    .filter(|o| !negate || o.kind == "boolean")
                    .ok_or_else(|| format!("Unknown option: {arg}"))?;
                let target = if option.presentation {
                    &mut tui.presentation
                } else {
                    &mut values
                };
                tui.restart_args.push(argument.clone());
                let result = if let Some(raw) = raw {
                    config::parse_value(option, raw)?
                } else if option.kind == "boolean" {
                    Value::Bool(true)
                } else {
                    let raw = value(&mut iter, "a value")?;
                    let result = config::parse_value(option, &raw)?;
                    tui.restart_args.push(raw);
                    result
                };
                target[&option.extension_id][&option.field] = result;
            }
            arg if arg.starts_with('-') => return Err(format!("Unknown option: {arg}")),
            arg => parts.push(arg),
        }
    }
    if tui.continue_recent && (tui.resume || tui.session_id.is_some()) {
        return Err("Cannot combine --continue with --resume or --session".into());
    }
    if tui.resume && tui.session_id.is_some() {
        return Err("Cannot combine --resume with --session".into());
    }
    if tui.session_dir.is_some() && tui.session_id.is_none() {
        return Err("--session-dir requires --session".into());
    }
    let config = (values != json!({})).then(|| json!({"extensionConfig": values}));
    if let Some(mode) = mode {
        if tui.presentation != json!({}) {
            return Err("Display options are interactive-only".into());
        }
        if !tui.extension_paths.is_empty() {
            return Err("--extension is interactive-only".into());
        }
        if provider.is_some() && model.is_none() {
            return Err("--provider requires --model in headless mode".into());
        }
        if tui.resume {
            return Err(
                "--resume is interactive-only; use --continue or --session in headless mode".into(),
            );
        }
        if parts.is_empty() {
            return Err(format!(
                "--mode {} requires an initial prompt",
                if mode == Mode::Json { "json" } else { "text" }
            ));
        }
        return Ok(Invocation::Headless(HeadlessOptions {
            daemon_runtime: tui.daemon_runtime,
            continue_recent: tui.continue_recent,
            session_id: tui.session_id,
            session_dir: tui.session_dir,
            initial_message: parts.join(" "),
            config,
            mode,
            provider,
            model,
            thinking,
        }));
    }
    if provider.is_some() || model.is_some() || thinking.is_some() {
        return Err(
            "--provider, --model, and --thinking require --mode text or --mode json".into(),
        );
    }
    tui.initial_message = (!parts.is_empty()).then(|| parts.join(" "));
    tui.session_id = tui.session_id.filter(|s| !s.is_empty());
    tui.session_dir = tui.session_dir.filter(|p| !p.as_os_str().is_empty());
    tui.config = config;
    Ok(Invocation::Tui(tui))
}

fn parse_acp(args: &[String]) -> Result<Invocation, String> {
    let login = args.first().is_some_and(|arg| arg == "login");
    let args = &args[usize::from(login)..];
    let usage = if login {
        "Usage: felan acp login"
    } else {
        "Usage: felan acp [login]"
    };
    let daemon_runtime = match args {
        [] => None,
        [flag] if flag == "-h" || flag == "--help" => return Ok(Invocation::Print(usage.into())),
        [flag, path] if flag == "--daemon-runtime" && Path::new(path).is_absolute() => {
            Some(path.into())
        }
        _ => return Err(usage.into()),
    };
    Ok(Invocation::Acp(AcpOptions {
        daemon_runtime,
        login,
    }))
}

pub(crate) fn absolute(path: &Path) -> Result<PathBuf, String> {
    let joined = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(path)
    };
    let mut result = PathBuf::new();
    for component in joined.components() {
        if component == Component::ParentDir {
            result.pop();
        } else {
            result.push(component);
        }
    }
    Ok(result)
}

fn extension_path(input: &str) -> Result<PathBuf, String> {
    if let Some((scheme, tail)) = input.split_once(':') {
        let drive = scheme.len() == 1 && tail.starts_with(['/', '\\']);
        if !drive
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
        {
            return Err(format!(
                "Extension source must be a local file or directory: {input}"
            ));
        }
    }
    if input == "~" || input.starts_with("~/") || input.starts_with("~\\") {
        let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
        return absolute(&PathBuf::from(home).join(input.get(2..).unwrap_or_default()));
    }
    absolute(Path::new(input))
}
