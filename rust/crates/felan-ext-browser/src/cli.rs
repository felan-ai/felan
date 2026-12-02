use crate::{boundary, installer::Invocation, policy};
use felan_runtime::{AgentRuntime, CancellationToken, ExecOptions, ExecResult, StorageScope};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::Path;
use url::Url;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scope {
    pub namespace: String,
    pub session: String,
}
fn hash(s: &str, n: usize) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))[..n].to_string()
}
pub(crate) fn scope(rt: &dyn AgentRuntime, id: &str) -> Scope {
    let s = rt.storage(StorageScope::Session).root().to_string_lossy();
    let a = rt.storage(StorageScope::Agent).root().to_string_lossy();
    Scope {
        namespace: format!("f-{}", hash(&format!("{a}\0{s}"), 16)),
        session: format!("f-{}", hash(&format!("{s}\0{id}"), 16)),
    }
}
pub(crate) fn attachment_scope(rt: &dyn AgentRuntime, id: &str) -> Scope {
    Scope {
        session: format!("f-{}", &Uuid::new_v4().simple().to_string()[..16]),
        ..scope(rt, id)
    }
}
#[derive(Default)]
pub(crate) struct Options<'a> {
    pub attached: bool,
    pub internal_attachment: bool,
    pub endpoint: Option<&'a str>,
    pub timeout_ms: Option<u64>,
    pub signal: Option<&'a CancellationToken>,
    pub skip_screenshot: bool,
}
pub(crate) struct CliResult {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
    pub killed: bool,
    pub output_truncated: bool,
    pub generated_screenshot_path: Option<String>,
}
pub(crate) fn join(root: &Path, rel: &str) -> String {
    let s = root.to_string_lossy();
    let bytes = s.as_bytes();
    let windows = (bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\'))
        || s.starts_with("\\\\")
        || (s.contains('\\') && !s.contains('/'));
    let sep = if windows { "\\" } else { "/" };
    let root = s.replace(['\\', '/'], sep);
    format!(
        "{}{sep}{}",
        root.trim_end_matches(['\\', '/']),
        rel.replace(['\\', '/'], sep)
    )
}
async fn config(
    rt: &dyn AgentRuntime,
    mode: &str,
    scope: Option<&Scope>,
) -> Result<String, String> {
    let storage = rt.storage(StorageScope::Session);
    let dir = match scope {
        Some(s) => format!(
            "browser/controls/{mode}/{}",
            hash(&felan_json::to_string(&json!([s.namespace, s.session])), 32)
        ),
        None => format!("browser/controls/{mode}"),
    };
    let rel = format!("{dir}/agent-browser.json");
    let attached = mode == "attached";
    let config = json!({
        "plugins":[],
        "extensions":[],
        "initScripts":[],
        "enable":[],
        "autoConnect":false,
        "profile":null,
        "state":null,
        "restore":null,
        "sessionName":null,
        "restoreSave":"never",
        "restoreCheckUrl":null,
        "restoreCheckText":null,
        "restoreCheckFn":null,
        "cdp":null,
        "executablePath":null,
        "provider":null,
        "engine":null,
        "args":null,
        "proxy":null,
        "proxyBypass":null,
        "userAgent":null,
        "device":null,
        "headers":null,
        "caCert":null,
        "clearCaCert":false,
        "ignoreHttpsErrors":false,
        "allowFileAccess":false,
        "headed":false,
        "webgpu":false,
        "debug":false,
        "colorScheme":null,
        "downloadPath":null,
        "actionPolicy":null,
        "confirmActions":null,
        "confirmInteractive":false,
        "allowedDomains":null,
        "pinTab":attached,
        "noAutoDialog":attached,
        "noWebmcp":!attached,
        "screenshotDir":join(storage.root(),
        "browser/screenshots"),
        "screenshotFormat":"png"
    });
    storage
        .mkdir(Path::new(&dir), true)
        .await
        .map_err(|e| e.to_string())?;
    let mut bytes = felan_json::to_string(&config);
    bytes.push('\n');
    storage
        .write_file(Path::new(&rel), bytes.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    Ok(join(storage.root(), &rel))
}
fn check(s: Option<&CancellationToken>) -> Result<(), String> {
    if s.is_some_and(CancellationToken::is_cancelled) {
        Err("This operation was aborted".into())
    } else {
        Ok(())
    }
}
fn response(
    value: Result<ExecResult, String>,
    limit: usize,
    signal: Option<&CancellationToken>,
    path: Option<String>,
) -> CliResult {
    let res = value.unwrap_or_else(|e| ExecResult {
        code: 1,
        stdout: String::new(),
        stderr: e,
        killed: false,
        truncated: None,
    });
    let mut truncated = res.truncated == Some(true);
    let mut bound = |s: String| {
        if s.encode_utf16().count() > limit {
            truncated = true;
            format!("{}\n[truncated by Felan]", boundary::prefix(&s, limit - 40))
        } else {
            s
        }
    };
    CliResult {
        stdout: bound(res.stdout),
        stderr: bound(res.stderr),
        code: res.code,
        killed: res.killed || signal.is_some_and(CancellationToken::is_cancelled),
        output_truncated: truncated,
        generated_screenshot_path: path,
    }
}
async fn exec(
    rt: &dyn AgentRuntime,
    inv: &Invocation,
    args: Vec<String>,
    limit: usize,
    ms: Option<u64>,
    sig: Option<&CancellationToken>,
) -> Result<ExecResult, String> {
    check(sig)?;
    rt.exec(
        &inv.command,
        &args,
        &ExecOptions {
            cwd: Some(rt.cwd().to_owned()),
            timeout: Some(ms.unwrap_or(60000).clamp(1000, 300000)),
            max_output_bytes: Some(limit * 4),
            signal: sig.cloned(),
            ..Default::default()
        },
    )
    .await
    .map_err(|e| e.to_string())
}
pub(crate) async fn skill(
    rt: &dyn AgentRuntime,
    inv: &Invocation,
    name: &str,
    full: bool,
    sig: Option<&CancellationToken>,
    timeout: Option<u64>,
) -> Result<CliResult, String> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .enumerate()
            .all(|(i, c)| c.is_ascii_lowercase() || c.is_ascii_digit() || (i > 0 && c == b'-'))
    {
        return Err("Invalid browser skill name.".into());
    }
    check(sig)?;
    let mut args = vec!["skills".into(), "get".into(), name.into()];
    if full {
        args.push("--full".into())
    }
    let res = async {
        args.extend([
            "--max-output".into(),
            "100000".into(),
            "--config".into(),
            config(rt, "skills", None).await?,
        ]);
        exec(rt, inv, args, 100000, timeout, sig).await
    }
    .await;
    Ok(response(res, 100000, sig, None))
}
pub(crate) async fn run(
    rt: &dyn AgentRuntime,
    inv: &Invocation,
    args: &[String],
    scope: &Scope,
    opts: Options<'_>,
) -> Result<CliResult, String> {
    execute(rt, inv, args, scope, opts, false).await
}
pub(crate) async fn read_stream_status(
    rt: &dyn AgentRuntime,
    inv: &Invocation,
    scope: &Scope,
    signal: Option<&CancellationToken>,
) -> Result<CliResult, String> {
    execute(
        rt,
        inv,
        &["stream".into(), "status".into()],
        scope,
        Options {
            signal,
            timeout_ms: Some(15000),
            ..Default::default()
        },
        true,
    )
    .await
}
async fn execute(
    rt: &dyn AgentRuntime,
    inv: &Invocation,
    input: &[String],
    scope: &Scope,
    opts: Options<'_>,
    internal_stream: bool,
) -> Result<CliResult, String> {
    let mut args = if opts.attached && !opts.internal_attachment {
        policy::normalize_attached(input)?
    } else {
        input.to_vec()
    };
    let mut path = None;
    let storage = rt.storage(StorageScope::Session);
    if !opts.internal_attachment && !internal_stream && policy::validate(&args)? == "screenshot" {
        let (user_path, format) = policy::screenshot(&args)?;
        if !user_path && !opts.skip_screenshot {
            let p = join(
                storage.root(),
                &format!("browser/screenshots/screenshot-{}.{format}", Uuid::new_v4()),
            );
            args.push(p.clone());
            path = Some(p);
        }
    }
    let attached = opts.internal_attachment || opts.attached;
    let local = args
        .first()
        .is_some_and(|s| matches!(s.as_str(), "close" | "quit" | "exit"))
        || (args.first().is_some_and(|s| s == "session")
            && args.get(1).is_some_and(|s| s == "info"));
    let cdp = args.iter().any(|s| s == "--cdp");
    if attached && !local && !cdp && opts.endpoint.is_none() {
        return Err("Attached commands require their leased endpoint.".into());
    }
    if let Some(e) = opts.endpoint {
        let u = Url::parse(e).map_err(|_| "Invalid leased endpoint.")?;
        let path = u.path();
        let valid = path == "/devtools/browser"
            || ["/devtools/browser/", "/felan-browser/"].iter().any(|p| {
                path.strip_prefix(p).is_some_and(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
                })
            });
        if !attached
            || cdp
            || u.scheme() != "ws"
            || u.host_str() != Some("127.0.0.1")
            || u.port().is_none_or(|p| p == 0)
            || !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
            || u.as_str() != e
            || !valid
        {
            return Err("Invalid leased endpoint or command.".into());
        }
    }
    check(opts.signal)?;
    if path.is_some() {
        storage
            .mkdir(Path::new("browser/screenshots"), true)
            .await
            .map_err(|e| e.to_string())?;
    }
    let config = config(
        rt,
        if attached { "attached" } else { "isolated" },
        Some(scope),
    )
    .await?;
    args.extend(
        [
            "--session",
            &scope.session,
            "--namespace",
            &scope.namespace,
            "--idle-timeout",
            "1h",
            "--json",
            "--content-boundaries",
            "--max-output",
            "44000",
            "--config",
            &config,
        ]
        .map(str::to_owned),
    );
    if let Some(e) = opts.endpoint
        && !local
    {
        args.extend(["--cdp".into(), e.into()]);
    }
    if !attached || (opts.endpoint.is_some() && !local) {
        args.push("--no-webmcp".into())
    }
    Ok(response(
        exec(rt, inv, args, 44000, opts.timeout_ms, opts.signal).await,
        44000,
        opts.signal,
        path,
    ))
}
