use serde_json::{Value, json};
use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

static INSTANCE: LazyLock<String> =
    LazyLock::new(|| uuid::Uuid::new_v4().simple().to_string()[..6].to_owned());
static NEXT_CLI: AtomicUsize = AtomicUsize::new(1);

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

pub(crate) struct Logs {
    agent_dir: PathBuf,
    debug: Option<PathBuf>,
    stream: Option<PathBuf>,
}

impl Logs {
    pub(crate) fn new(agent_dir: &Path) -> Self {
        Self {
            agent_dir: agent_dir.into(),
            debug: (std::env::var("CLAUDE_BRIDGE_DEBUG").as_deref() == Ok("1")).then(|| {
                env_path("CLAUDE_BRIDGE_DEBUG_PATH")
                    .unwrap_or_else(|| agent_dir.join("claude-bridge.log"))
            }),
            stream: env_path("CLAUDE_BRIDGE_RECORD_STREAM"),
        }
    }

    pub(crate) fn debug(&self, message: fmt::Arguments<'_>) {
        if let Some(path) = &self.debug {
            let _ = append_debug(path, message);
        }
    }

    pub(crate) fn configure_cli(&self, tag: &'static str, options: &mut Value) -> Option<CliLog> {
        let path = self.debug.as_ref()?;
        let seq = NEXT_CLI.fetch_add(1, Ordering::Relaxed);
        let stamp = now_timestamp().replace([':', '.'], "-");
        let directory = parent(path).join("cc-cli-logs");
        let _ = fs::create_dir_all(&directory);
        let file = directory.join(format!("{stamp}-{tag}-{seq}.log"));
        self.debug(format_args!("cli-debug: {tag} #{seq} → {}", file.display()));
        options["debug"] = json!(true);
        options["debugFile"] = json!(file);
        Some(CliLog {
            path: path.clone(),
            tag,
            seq,
        })
    }

    pub(crate) fn diagnostic(&self, label: &str, data: Value) {
        let mut row = json!({"ts":now_timestamp(), "moduleInstanceId":*INSTANCE, "label":label});
        if let Value::Object(data) = data {
            row.as_object_mut()
                .expect("diagnostic header is an object")
                .extend(data);
        }
        let path = self.agent_dir.join("claude-bridge-diag.log");
        if append(&path, format_args!("{}", felan_json::to_string(&row))).is_ok() {
            self.debug(format_args!("DIAG: {label} (see {})", path.display()));
        }
    }

    pub(crate) fn record(&self, message: &Value) {
        if let Some(path) = &self.stream {
            let _ = append(path, format_args!("{}", felan_json::to_string(message)));
        }
    }

    pub(crate) fn integrity(
        &self,
        msg: &str,
        cwd: &Path,
        path: &Path,
        notify: bool,
    ) -> Option<String> {
        self.debug(format_args!("WARNING session verify: {msg}"));
        if !notify {
            return None;
        }
        let realpath = fs::canonicalize(cwd).map_or_else(
            |e| format!("<failed: {e}>"),
            |p| p.to_string_lossy().into_owned(),
        );
        self.diagnostic("session_verify_fail", json!({"msg":msg,"jsonlPath":path,"cwd":cwd,"realpath":realpath,"claudeConfigDir":env_path("CLAUDE_CONFIG_DIR")}));
        let guidance = self.debug.as_ref().map_or_else(
            || " Rerun with CLAUDE_BRIDGE_DEBUG=1 to capture a debug log.".into(),
            |p| {
                format!(
                    " Debug log: {}. Review it for private data before sharing.",
                    p.display()
                )
            },
        );
        Some(format!(
            "Session file issue: {msg}\nSee the @felan-ai/ext-claude-code README (Compatibility section) and run /claude-code status for troubleshooting.{guidance}"
        ))
    }
}

pub(crate) struct CliLog {
    path: PathBuf,
    tag: &'static str,
    seq: usize,
}

impl CliLog {
    pub(crate) fn stderr(&self, text: &str) {
        for line in text.lines().filter(|s| !s.is_empty()) {
            let _ = append_debug(
                &self.path,
                format_args!("[cli-stderr {}#{}] {line}", self.tag, self.seq),
            );
        }
    }
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn append_debug(path: &Path, message: fmt::Arguments<'_>) -> io::Result<()> {
    append(
        path,
        format_args!("[{}] [{}] {message}", now_timestamp(), *INSTANCE),
    )
}

fn append(path: &Path, row: fmt::Arguments<'_>) -> io::Result<()> {
    fs::create_dir_all(parent(path))?;
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(format!("{row}\n").as_bytes())
}

fn now_timestamp() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    iso_timestamp(millis)
}

pub(crate) fn iso_timestamp(millis: u64) -> String {
    let seconds = millis / 1_000;
    let seconds_of_day = seconds % 86_400;
    // Gregorian cycles start in March so that leap days fall at the end of a year.
    let days = seconds / 86_400 + 719_468;
    let era = days / 146_097;
    let day = days % 146_097;
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let year = era * 400 + year + u64::from(month >= 10);
    let month = (month + 2) % 12 + 1;
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day / 60) % 60;
    let second = seconds_of_day % 60;
    format!(
        "{year:04}-{month:02}-{date:02}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        millis % 1_000
    )
}
