use felan_extension::ExtensionApi;
use felan_runtime::{CancellationToken, ExecOptions};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub(crate) fn age(commit: i64, now: i64) -> String {
    let seconds = (now / 1000).saturating_sub(commit).max(0);
    let (n, suffix) = match seconds {
        0..60 => (seconds, "s"),
        60..3600 => (seconds / 60, "m"),
        3600..172800 => (seconds / 3600, "h"),
        172800..2592000 => (seconds / 86400, "d"),
        2592000..31104000 => (seconds / 2592000, "mo"),
        _ => (seconds / 31104000, "y"),
    };
    format!("{n}{suffix}")
}
static UP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.\.\.([^\s\[]+)").unwrap());
static AHEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"ahead ([0-9]+)").unwrap());
static BEHIND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"behind ([0-9]+)").unwrap());
static AB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\+([0-9]+) -([0-9]+)$").unwrap());
fn capture<'a>(re: &Regex, s: &'a str, i: usize) -> Option<&'a str> {
    re.captures(s)?.get(i).map(|m| m.as_str())
}
pub(crate) fn parse(status: &str) -> Option<Value> {
    if status.is_empty() {
        return None;
    }
    let lines = || status.split('\n').filter(|s| !s.is_empty());
    let header = |prefix: &str| {
        lines()
            .find_map(|s| s.strip_prefix(prefix))
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let (branch, changed, stash, name, a, b) = if lines().any(|s| s.starts_with("# branch.")) {
        let ab = header("# branch.ab ").unwrap_or("");
        (
            header("# branch.head ").map(|s| if s == "(detached)" { "detached" } else { s }),
            lines().filter(|s| !s.starts_with('#')).count(),
            header("# stash ")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0),
            header("# branch.upstream "),
            capture(&AB, ab, 1),
            capture(&AB, ab, 2),
        )
    } else {
        let part = header("## ").unwrap_or("");
        let raw = part.split("...").next()?.split(' ').next()?.trim();
        (
            (!raw.is_empty()).then_some(if raw == "HEAD" { "detached" } else { raw }),
            lines().filter(|s| !s.starts_with("## ")).count(),
            0,
            capture(&UP, part, 1),
            capture(&AHEAD, part, 1),
            capture(&BEHIND, part, 1),
        )
    };
    let mut result = json!({});
    if let Some(b) = branch {
        result["branch"] = json!(b)
    }
    result["changedFiles"] = json!(changed);
    result["stashCount"] = json!(stash);
    let (a, b) = (
        a.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0),
        b.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0),
    );
    if name.is_some() || a != 0 || b != 0 {
        let mut up = json!({});
        if let Some(name) = name {
            up["name"] = json!(name)
        }
        up["ahead"] = json!(a);
        up["behind"] = json!(b);
        result["upstream"] = up;
    }
    Some(result)
}
async fn run(
    api: &ExtensionApi,
    args: &[&str],
    cwd: &str,
    signal: &CancellationToken,
) -> Option<String> {
    if signal.is_cancelled() {
        return None;
    }
    let args = args.iter().map(|s| (*s).into()).collect::<Vec<_>>();
    let r = api
        .exec(
            "git",
            &args,
            ExecOptions {
                cwd: Some(cwd.into()),
                timeout: Some(1200),
                signal: Some(signal.clone()),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    let s = r.stdout.trim();
    (r.code == 0 && !r.killed && !s.is_empty()).then(|| s.to_owned())
}
pub(crate) async fn refresh(
    api: &ExtensionApi,
    cwd: &str,
    signal: &CancellationToken,
    previous: Option<&Value>,
) -> Option<Value> {
    let working = api
        .config
        .get("showWorkingTree")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let stash = api
        .config
        .get("showStashCount")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let root = run(api, &["rev-parse", "--show-toplevel"], cwd, signal).await?;
    let status = async {
        if working {
            let mut args = vec!["status", "--porcelain=v2", "--branch"];
            if stash {
                args.push("--show-stash")
            };
            run(api, &args, cwd, signal).await
        } else {
            None
        }
    };
    let (sha, status, tag, ts) = tokio::join!(
        run(api, &["rev-parse", "--short", "HEAD"], cwd, signal),
        status,
        run(api, &["describe", "--tags", "--exact-match"], cwd, signal),
        run(api, &["log", "-1", "--format=%ct"], cwd, signal)
    );
    let mut out = json!({});
    if let Some(status) = status.as_deref().and_then(parse) {
        if let Some(b) = status.get("branch") {
            out["branch"] = b.clone()
        }
        out["dirty"] = json!(status["changedFiles"] != 0);
        out["changedFiles"] = status["changedFiles"].clone();
        out["stashCount"] = status["stashCount"].clone();
        if let Some(u) = status.get("upstream") {
            out["upstream"] = u.clone()
        }
    } else if let Some(prev) = previous {
        for k in ["branch", "dirty", "changedFiles", "stashCount", "upstream"] {
            if let Some(v) = prev.get(k) {
                out[k] = v.clone()
            }
        }
    }
    if !working {
        let (branch, up, counts, stashes) = tokio::join!(
            run(api, &["rev-parse", "--abbrev-ref", "HEAD"], cwd, signal),
            run(
                api,
                &["rev-parse", "--abbrev-ref", "@{upstream}"],
                cwd,
                signal
            ),
            run(
                api,
                &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
                cwd,
                signal
            ),
            async {
                if stash {
                    run(api, &["stash", "list", "--format=%H"], cwd, signal).await
                } else {
                    None
                }
            }
        );
        if let Some(branch) = branch {
            out["branch"] = json!(branch)
        }
        if let (Some(name), Some(counts)) = (up, counts)
            && let [a, b] = counts.split_whitespace().collect::<Vec<_>>()[..]
            && let (Ok(a), Ok(b)) = (a.parse::<u64>(), b.parse::<u64>())
        {
            out["upstream"] = json!({"name":name,"ahead":a,"behind":b});
        }
        if let Some(stashes) = stashes {
            out["stashCount"] = json!(stashes.lines().filter(|s| !s.is_empty()).count());
        }
    }
    if let Some(v) = sha {
        out["sha"] = json!(v)
    }
    if let Some(v) = tag {
        out["tag"] = json!(v)
    }
    if let Some(t) = ts.and_then(|s| s.parse().ok()) {
        out["timeSinceCommit"] = json!(age(t, crate::now()));
    }
    out["repoName"] = json!(
        root.rsplit(['/', '\\'])
            .find(|s| !s.is_empty())
            .unwrap_or(&root)
    );
    let obj = out.as_object_mut()?;
    if !working {
        obj.shift_remove("dirty");
        obj.shift_remove("changedFiles");
    }
    if !stash {
        obj.shift_remove("stashCount");
    }
    Some(out)
}
