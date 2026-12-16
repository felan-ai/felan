#[derive(Clone, Copy, Debug)]
pub struct Asset {
    pub name: &'static str,
    pub sha256: &'static str,
    pub archive_url: &'static str,
    pub archive_sha512: &'static str,
    pub executable_name: &'static str,
}
const ASSETS: &[Asset] = &[
    Asset {
        name: "agent-browser-darwin-arm64",
        sha256: "2d066f18d715ef7e89eb5bd4026cd2a266e9532c9e1dcd07fe018bdf87183fc7",
        archive_url: "https://registry.npmjs.org/@agent-browser/cli-darwin-arm64/-/cli-darwin-arm64-0.45.1.tgz",
        archive_sha512: "aXZ6WQx0vTf+vnxytm1B7ycprkcJ82NA8PzCXj9XisvhTeD0OqlJGMeKxgXXtEdZWY1/CI0oEUbMotcX4p2mfg==",
        executable_name: "agent-browser",
    },
    Asset {
        name: "agent-browser-darwin-x64",
        sha256: "8bedfd15ffc822f171ea835272d2afb0524489ecbf1204ea4d52d8c8dcf17e7b",
        archive_url: "https://registry.npmjs.org/@agent-browser/cli-darwin-x64/-/cli-darwin-x64-0.45.1.tgz",
        archive_sha512: "p8oXKsVm0upt1GrE0tWNouL4PtrBpW3GI0vfhzACjF8hDodB8kvEdDLj22OrolLUy+Gl0SskbbtAaKQ/hAWYJg==",
        executable_name: "agent-browser",
    },
    Asset {
        name: "agent-browser-linux-arm64",
        sha256: "dfb777dc8730ed24ddbb9f832265307d3027c302660a04bd6c83f60fc7dc78c3",
        archive_url: "https://registry.npmjs.org/@agent-browser/cli-linux-arm64-gnu/-/cli-linux-arm64-gnu-0.45.1.tgz",
        archive_sha512: "9vX0bkQ/HbkJ5fkt/i2Yie2wM8uKZLE2jMn8PhhQwh/J8hTdSJu6yCmmmha2KJFHbefGtAfTu/AYk+8eN4T56A==",
        executable_name: "agent-browser",
    },
    Asset {
        name: "agent-browser-linux-musl-arm64",
        sha256: "e3557e14509dcdb6cbdc18d8c740a1dd95470e185d54ee555aea28c2164d8c5d",
        archive_url: "https://registry.npmjs.org/@agent-browser/cli-linux-arm64-musl/-/cli-linux-arm64-musl-0.45.1.tgz",
        archive_sha512: "5nwemF2F+afFQLzGoK4q+M0KeyU/tbgA9eTWkOizjWPVDj8V8WWLygJHGeBY8t6ewsn9xqnVIy3UoDdZnzaiaQ==",
        executable_name: "agent-browser",
    },
    Asset {
        name: "agent-browser-linux-musl-x64",
        sha256: "34c35e3092926ac095dc36a1772980463a1d10012d2a93699bc253869b013a55",
        archive_url: "https://registry.npmjs.org/@agent-browser/cli-linux-x64-musl/-/cli-linux-x64-musl-0.45.1.tgz",
        archive_sha512: "pNTzP0ISDf6u1jhoyqTM9ISfeFp/nE29fx3paYp52kugjG4TiB6dbPAkwX/Dk33rotxGBuUw4+4cp7p+hBDB3A==",
        executable_name: "agent-browser",
    },
    Asset {
        name: "agent-browser-linux-x64",
        sha256: "02a8212b11c45807eea77cee4dd3cd394f5b7574106d3b7f9d289fc23b934603",
        archive_url: "https://registry.npmjs.org/@agent-browser/cli-linux-x64-gnu/-/cli-linux-x64-gnu-0.45.1.tgz",
        archive_sha512: "Qx8QtvN/t893L5IlOCPhM5N36k0687ER++Ha+z/80i7k9WiFbEwYM/uPbBuJIRntuoc6mHI5TSxeBNFm4RaQvA==",
        executable_name: "agent-browser",
    },
    Asset {
        name: "agent-browser-win32-x64.exe",
        sha256: "a90d64f8b010b0fcba570b4835ccbf8e5b6ca3b0ac9bc325ecb03fa96b19fa29",
        archive_url: "https://registry.npmjs.org/@agent-browser/cli-win32-x64-msvc/-/cli-win32-x64-msvc-0.45.1.tgz",
        archive_sha512: "9sarQzsBXqY5RqMi1ub+8IdPe6vHQMH9WaLEr3LQt2hnddsIV81EKLtXkhriAH9NbA36OWk4kb7VgTu9zs2Ydw==",
        executable_name: "agent-browser.exe",
    },
];
use super::{boundary::prefix, cli::join};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, CancellationToken, ExecOptions, ExecResult, FileReadOptions,
    ListFilesOptions, RuntimeKind, StorageScope,
};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256, Sha512};
use std::{
    path::Path,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::{Duration, Instant},
};
use uuid::Uuid;

const VERSION: &str = "0.45.1";
const DIR: &str = "browser/agent-browser-0.45.1/installs";
const ARCHIVE: &str =
    "Uqhols+f/lDzeUCIfbqlAFuDg2i0BoPRLruFN+hoXJVsGENUVfB77Cgs0MI5WgtqIw3Jp+dWFqsgsI+MyaM/6Q==";
#[derive(Clone, Debug)]
pub struct Invocation {
    pub command: String,
    pub source: String,
    pub version: String,
}
impl Invocation {
    fn new(command: String, source: &str) -> Self {
        Self {
            command,
            source: source.into(),
            version: VERSION.into(),
        }
    }
}
#[derive(Default)]
pub struct Environment<'a> {
    pub platform: Option<&'a str>,
    pub arch: Option<&'a str>,
    pub musl: Option<bool>,
}
fn platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        s => s,
    }
}
fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        s => s,
    }
}
pub fn reviewed_asset(platform: &str, arch: &str, musl: bool) -> Option<Asset> {
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        v => v,
    };
    let name = if platform == "win32" && matches!(arch, "arm64" | "x64") {
        "agent-browser-win32-x64.exe".into()
    } else {
        format!(
            "agent-browser-{platform}-{}{arch}",
            if musl && platform == "linux" {
                "musl-"
            } else {
                ""
            }
        )
    };
    ASSETS.iter().copied().find(|asset| asset.name == name)
}
async fn exec(
    rt: &dyn AgentRuntime,
    cmd: &str,
    args: &[&str],
    timeout: u64,
    sig: Option<&CancellationToken>,
) -> Result<ExecResult, String> {
    rt.exec(
        cmd,
        &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        &ExecOptions {
            cwd: Some(rt.cwd().to_owned()),
            signal: sig.cloned(),
            timeout: Some(timeout),
            ..Default::default()
        },
    )
    .await
    .map_err(|e| e.to_string())
}
async fn asset(
    rt: &dyn AgentRuntime,
    env: &Environment<'_>,
    signal: Option<&CancellationToken>,
) -> Option<Asset> {
    if rt.kind() != RuntimeKind::Host && (env.platform.is_none() || env.arch.is_none()) {
        return None;
    }
    let p = env.platform.unwrap_or_else(|| platform());
    let musl = match env.musl {
        Some(v) => v,
        None if p == "linux" => exec(rt, "ldd", &["--version"], 10000, signal)
            .await
            .is_ok_and(|r| {
                format!("{}\n{}", r.stdout, r.stderr)
                    .to_lowercase()
                    .contains("musl")
            }),
        _ => false,
    };
    reviewed_asset(p, env.arch.unwrap_or_else(|| arch()), musl)
}
fn diagnostic(s: &str) -> String {
    static ANSI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());
    let mut out = String::new();
    for word in ANSI
        .replace_all(s, "")
        .split(|c: char| c.is_ascii_control() || crate::js_whitespace(c))
        .filter(|s| !s.is_empty())
    {
        if !out.is_empty() {
            out.push(' ')
        }
        out.push_str(word)
    }
    if out.is_empty() {
        return "no diagnostic output".into();
    }
    prefix(&out, 700).into()
}
fn checked(result: Result<ExecResult, String>) -> Result<String, String> {
    let r = result.map_err(|e| diagnostic(&e))?;
    if r.killed {
        return Err("command timed out or was terminated".into());
    }
    if r.code != 0 {
        return Err(diagnostic(if !r.stderr.is_empty() {
            &r.stderr
        } else if !r.stdout.is_empty() {
            &r.stdout
        } else {
            return Err(format!("command exited with code {}", r.code));
        }));
    }
    Ok(format!("{}\n{}", r.stdout, r.stderr))
}
fn version(s: &str) -> Option<&str> {
    static VERSION_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|\s)agent-browser\s+v?([0-9]+\.[0-9]+\.[0-9]+)(?:\s|$)").unwrap()
    });
    VERSION_RE.captures(s)?.get(1).map(|v| v.as_str())
}
fn marker(a: Asset) -> Value {
    json!({"schemaVersion":1,"package":"agent-browser","version":VERSION,"archiveSha512":ARCHIVE,"platformArchiveSha512":a.archive_sha512,"asset":a.name,"assetSha256":a.sha256})
}
async fn read(storage: &dyn AgentRuntimeStorage, path: &str) -> Option<Vec<u8>> {
    storage
        .read_file(Path::new(path), &FileReadOptions::default())
        .await
        .ok()
}
fn parse(b: &[u8]) -> Option<Value> {
    felan_json::parse(std::str::from_utf8(b).ok()?).ok()
}
async fn verify(
    storage: &dyn AgentRuntimeStorage,
    dir: &str,
    a: Asset,
    install: bool,
) -> Result<(), String> {
    if !install {
        let actual = read(storage, &format!("{dir}/.felan-install.json"))
            .await
            .and_then(|b| parse(&b));
        if !actual.is_some_and(|v| {
            marker(a)
                .as_object()
                .unwrap()
                .iter()
                .all(|(k, f)| v.get(k) == Some(f))
        }) {
            return Err("reviewed installation marker is missing or invalid".into());
        }
    }
    let package = read(storage, &format!("{dir}/package.json")).await;
    if install && package.is_none() {
        return Err("The extracted agent-browser package has no readable package.json.".into());
    }
    if !package
        .and_then(|b| parse(&b))
        .is_some_and(|v| v["version"] == VERSION)
    {
        return Err(if install {
            format!("The extracted package did not report agent-browser {VERSION}.")
        } else {
            "package metadata is missing or has the wrong version".into()
        });
    }
    if read(storage, &format!("{dir}/skill-data/core/SKILL.md"))
        .await
        .is_none_or(|b| b.is_empty())
    {
        return Err(if install {
            "The extracted agent-browser package is missing its version-matched core skill."
        } else {
            "version-matched core skill is missing"
        }
        .into());
    }
    if install {
        Ok(())
    } else {
        verify_binary(storage, dir, a, false).await
    }
}
async fn verify_binary(
    storage: &dyn AgentRuntimeStorage,
    dir: &str,
    a: Asset,
    install: bool,
) -> Result<(), String> {
    let name = a.executable_name;
    let binary = read(storage, &format!("{dir}/bin/{name}"))
        .await
        .ok_or_else(|| {
            if install {
                format!("The extracted package is missing {name}.")
            } else {
                format!("{name} is missing")
            }
        })?;
    if hex::encode(Sha256::digest(binary)) != a.sha256 {
        return Err(if install {
            format!(
                "The extracted {} did not match the reviewed SHA-256 digest.",
                a.name
            )
        } else {
            format!("{} failed its reviewed SHA-256 check", a.name)
        });
    }
    Ok(())
}
pub(super) async fn managed(rt: &dyn AgentRuntime, a: Asset) -> Result<String, String> {
    let storage = rt.storage(StorageScope::Agent);
    let mut ids = storage
        .list_files(
            Path::new(DIR),
            &ListFilesOptions {
                recursive: true,
                ..Default::default()
            },
        )
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|path| {
            let path = path.to_string_lossy().replace('\\', "/");
            let id = path.strip_suffix("/.felan-install.json")?;
            (id.len() == 36 && id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-'))
                .then(|| id.to_owned())
        })
        .collect::<Vec<_>>();
    ids.sort();
    let mut first = None;
    for id in ids {
        let dir = format!("{DIR}/{id}");
        match verify(storage, &dir, a, false).await {
            Ok(()) => {
                return Ok(join(
                    storage.root(),
                    &format!("{dir}/bin/{}", a.executable_name),
                ));
            }
            Err(e) => {
                first.get_or_insert(e);
            }
        }
    }
    Err(first.unwrap_or_else(|| "no verified managed installation was found".into()))
}
struct Miss {
    runtime: Weak<dyn AgentRuntime>,
    until: Instant,
    reason: String,
}
static MISSES: Mutex<Vec<Miss>> = Mutex::new(Vec::new());
pub fn invalidate_agent_browser_runtime_cache(rt: &Arc<dyn AgentRuntime>) {
    let key = Arc::downgrade(rt);
    MISSES.lock().unwrap().retain(|m| {
        !m.runtime.ptr_eq(&key) && m.runtime.strong_count() > 0 && m.until > Instant::now()
    });
}
pub fn managed_agent_browser_directory(rt: &dyn AgentRuntime) -> String {
    join(
        rt.storage(StorageScope::Agent).root(),
        "browser/agent-browser-0.45.1",
    )
}
pub async fn managed_agent_browser_executable(
    rt: &dyn AgentRuntime,
    env: &Environment<'_>,
) -> Option<String> {
    managed(rt, asset(rt, env, None).await?).await.ok()
}
pub async fn inspect(
    rt: &Arc<dyn AgentRuntime>,
    signal: Option<CancellationToken>,
) -> Result<Invocation, String> {
    if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
        return Err("agent-browser detection aborted".into());
    }
    let key = Arc::downgrade(rt);
    {
        let mut misses = MISSES.lock().unwrap();
        let now = Instant::now();
        misses.retain(|m| m.runtime.strong_count() > 0 && m.until > now);
        if let Some(m) = misses.iter().find(|m| m.runtime.ptr_eq(&key)) {
            return Err(m.reason.clone());
        }
    }
    let result = inspect_with_env(rt.as_ref(), &Environment::default(), signal).await;
    if let Err(e) = &result
        && e != "agent-browser detection aborted"
    {
        let mut misses = MISSES.lock().unwrap();
        misses.retain(|m| !m.runtime.ptr_eq(&key));
        misses.push(Miss {
            runtime: key,
            until: Instant::now() + Duration::from_secs(5),
            reason: e.clone(),
        });
    }
    result
}
pub async fn inspect_with_env(
    rt: &dyn AgentRuntime,
    env: &Environment<'_>,
    signal: Option<CancellationToken>,
) -> Result<Invocation, String> {
    let check = || {
        if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
            Err("agent-browser detection aborted".to_owned())
        } else {
            Ok(())
        }
    };
    check()?;
    let mut failed = vec![];
    let mut candidates = vec![];
    let a = asset(rt, env, signal.as_ref()).await;
    check()?;
    if let Some(a) = a {
        match managed(rt, a).await {
            Ok(cmd) => candidates.push((cmd, "managed")),
            Err(e) => failed.push(format!("managed: {e}")),
        }
    }
    candidates.push(("agent-browser".into(), "path"));
    for (cmd, source) in candidates {
        check()?;
        let res = checked(exec(rt, &cmd, &["--version"], 10000, signal.as_ref()).await);
        check()?;
        let err = match res {
            Err(e) => e,
            Ok(s) => match version(&s) {
                Some(VERSION) => return Ok(Invocation::new(cmd, source)),
                Some(v) => format!("version {v} does not match reviewed {VERSION}"),
                None => "did not report an agent-browser semantic version".into(),
            },
        };
        failed.push(format!("{source}: {err}"));
    }
    Err(format!(
        "agent-browser is unavailable ({}). Use /dependencies or install agent-browser on PATH.",
        prefix(&diagnostic(&failed.join("; ")), 320)
    ))
}

pub async fn install_managed_agent_browser(
    runtime: &Arc<dyn AgentRuntime>,
    env: &Environment<'_>,
    status: &(dyn Fn(&str) + Send + Sync),
) -> Result<Invocation, String> {
    let rt = runtime.as_ref();
    if rt.kind() != RuntimeKind::Host && (env.platform.is_none() || env.arch.is_none()) {
        return Err(format!(
            "Managed agent-browser {VERSION} installation is available only for host runtimes; preinstall the reviewed CLI on the target runtime PATH."
        ));
    }
    let a = asset(rt,env,None).await.ok_or_else(|| {
        let platform=env.platform.unwrap_or_else(||platform());
        let arch=env.arch.unwrap_or_else(||arch());
        format!("Managed agent-browser {VERSION} is unavailable for {platform}-{arch}; install a compatible CLI on PATH.")
    })?;
    let installed = install_reviewed(rt, status, a, ARCHIVE).await;
    if installed.is_ok() {
        invalidate_agent_browser_runtime_cache(runtime);
    }
    installed
}
pub(super) async fn install_reviewed(
    rt: &dyn AgentRuntime,
    status: &(dyn Fn(&str) + Send + Sync),
    a: Asset,
    archive_digest: &str,
) -> Result<Invocation, String> {
    let session = rt.storage(StorageScope::Session);
    let agent = rt.storage(StorageScope::Agent);
    let arch_rel = format!("browser/install-{}.tgz", Uuid::new_v4());
    let archive = join(session.root(), &arch_rel);
    let platform_rel = format!("browser/install-{}-platform.tgz", Uuid::new_v4());
    let platform_archive = join(session.root(), &platform_rel);
    let dir = format!("{DIR}/{}", Uuid::new_v4());
    let package = join(agent.root(), &dir);
    let cmd = join(agent.root(), &format!("{dir}/bin/{}", a.executable_name));
    let mut touched = false;
    let storage_error = |e: felan_runtime::Error| {
        format!(
            "Managed agent-browser installation failed: {}",
            diagnostic(&e.to_string())
        )
    };
    let result = async {
        session.mkdir(Path::new("browser"), true).await.map_err(storage_error)?;
        for (label, relative, path, url, digest) in [
            ("agent-browser", &arch_rel, &archive, "https://registry.npmjs.org/agent-browser/-/agent-browser-0.45.1.tgz", archive_digest),
            (a.name, &platform_rel, &platform_archive, a.archive_url, a.archive_sha512),
        ] {
            status(&format!("Downloading reviewed {label} {VERSION} package..."));
            let download_args = [
                "--proto", "=https", "--tlsv1.2", "--fail", "--silent", "--show-error", "--location",
                "--max-filesize", "100663296", url, "--output", path,
            ];
            checked(exec(rt, "curl", &download_args, 120000, None).await)
                .map_err(|e|format!("Failed to download {label}: {e}"))?;
            let bytes = session.read_file(Path::new(relative), &FileReadOptions { max_bytes: Some(100663297) }).await.map_err(storage_error)?;
            if bytes.len() > 100663296 {
                return Err(format!("The {label} archive exceeded 100663296 bytes; refusing to extract it."));
            }
            if STANDARD.encode(Sha512::digest(bytes)) != digest {
                return Err(format!("The {label} archive did not match the reviewed SHA-512 integrity; refusing to extract it."));
            }
        }
        status(&format!("Extracting agent-browser {VERSION} in Felan agent storage..."));
        touched = true;
        for path in [DIR, &dir] {
            agent.mkdir(Path::new(path), true).await.map_err(storage_error)?;
        }
        let extract_args = ["-xzf", &archive, "-C", &package, "--strip-components=1"];
        checked(exec(rt, "tar", &extract_args, 120000, None).await)
            .map_err(|e|format!("Failed to extract the reviewed agent-browser package: {e}"))?;
        verify(agent, &dir, a, true).await?;
        agent.mkdir(Path::new(&format!("{dir}/bin")), true).await.map_err(storage_error)?;
        let bin = join(agent.root(), &format!("{dir}/bin"));
        let member = format!("package/bin/{}", a.executable_name);
        let platform_args = ["-xzf", &platform_archive, "-C", &bin, "--strip-components=2", &member];
        checked(exec(rt, "tar", &platform_args, 120000, None).await)
            .map_err(|e|format!("Failed to extract the reviewed {} package: {e}", a.name))?;
        verify_binary(agent, &dir, a, true).await?;
        if a.executable_name != "agent-browser.exe" {
            checked(exec(rt, "chmod", &["755", &cmd], 10000, None).await)
                .map_err(|e|format!("The managed agent-browser executable could not be made executable: {e}"))?;
        }
        status("Verifying the managed agent-browser CLI and bundled skills...");
        let output = checked(exec(rt, &cmd, &["--version"], 10000, None).await)
            .map_err(|e|format!("Managed agent-browser could not be verified: {e}"))?;
        if version(&output) != Some(VERSION) {
            let reported = version(&output).unwrap_or("no version");
            return Err(format!("Managed agent-browser reported {reported} instead of {VERSION}."));
        }
        let record=format!("{}\n", felan_json::to_string(&marker(a)));
        agent.write_file(Path::new(&format!("{dir}/.felan-install.json")),record.as_bytes()).await.map_err(storage_error)?;
        Ok(Invocation::new(cmd,"managed"))
    }.await;
    let _ = session.remove(Path::new(&arch_rel), false).await;
    let _ = session.remove(Path::new(&platform_rel), false).await;
    if result.is_err() && touched {
        let _ = agent.remove(Path::new(&dir), true).await;
    }
    result.map_err(|e| diagnostic(&e))
}
