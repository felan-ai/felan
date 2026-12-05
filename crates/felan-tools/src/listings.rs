use crate::{
    MAX_BYTES, MAX_SAFE, Outcome, err, files, js_num, read::head, slice_index, string, text,
};
use felan_runtime::{AgentRuntime, CancellationToken, ExecOptions, ListFilesOptions};
use icu_collator::{Collator, CollatorPreferences};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::path::Path;

fn path_arg(args: &Value) -> &str {
    args["path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(".")
}
async fn directory(
    rt: &dyn AgentRuntime,
    path: &Path,
    signal: Option<&CancellationToken>,
) -> Result<bool, String> {
    let opt = ListFilesOptions {
        limit: Some(0),
        signal: signal.cloned(),
        ..Default::default()
    };
    match rt.list_files(path, &opt).await {
        Ok(_) => Ok(true),
        Err(e) if signal.is_some_and(CancellationToken::is_cancelled) => Err(e.to_string()),
        Err(_) => Ok(false),
    }
}
pub(crate) async fn grep(rt: &dyn AgentRuntime, a: &Value, signal: &CancellationToken) -> Outcome {
    let path = path_arg(a);
    if !directory(rt, Path::new(path), None).await? {
        rt.read_file(Path::new(path), &Default::default())
            .await
            .map_err(err)?;
    }
    let mut args = vec![
        "--line-number".into(),
        "--color=never".into(),
        "--hidden".into(),
    ];
    if a["ignoreCase"] == true {
        args.push("--ignore-case".into());
    }
    if a["literal"] == true {
        args.push("--fixed-strings".into());
    }
    if let Some(g) = a["glob"].as_str().filter(|s| !s.is_empty()) {
        args.extend(["--glob".into(), g.into()]);
    }
    if let Some(c) = a["context"].as_f64().filter(|&x| x > 0.0) {
        args.extend(["--context".into(), js_num(c)]);
    }
    args.extend(["--".into(), string(a, "pattern")?.into(), path.into()]);
    let r = rt
        .exec(
            "rg",
            &args,
            &ExecOptions {
                signal: Some(signal.clone()),
                max_output_bytes: Some(MAX_BYTES),
                ..Default::default()
            },
        )
        .await
        .map_err(err)?;
    if r.killed {
        return Err("Operation aborted".into());
    }
    if r.code == 1 {
        return Ok(text("No matches found", None));
    }
    if r.code != 0 {
        return Err(if r.stderr.is_empty() {
            format!("ripgrep exited with code {}", r.code)
        } else {
            r.stderr
        });
    }
    let lines: Vec<_> = r
        .stdout
        .strip_suffix('\n')
        .unwrap_or(&r.stdout)
        .split('\n')
        .collect();
    let n = a["limit"].as_f64().unwrap_or(100.0);
    let mut output = lines[..slice_index(n, lines.len())].join("\n");
    let mut d = Map::new();
    let mut notices = Vec::new();
    if lines.len() as f64 > n {
        d.insert("matchLimitReached".into(), json!(n));
        notices.push(format!("{} matches limit reached", js_num(n)));
    }
    if r.truncated == Some(true) {
        d.insert("outputTruncated".into(), json!(true));
        d.insert("maxOutputBytes".into(), json!(MAX_BYTES));
        notices.push(format!("output truncated at {MAX_BYTES} bytes"));
    }
    if !notices.is_empty() {
        output += &format!("\n[{}]", notices.join("; "));
    }
    Ok(text(output, (!d.is_empty()).then_some(Value::Object(d))))
}
pub(crate) fn ls_limit(a: &Value) -> Result<usize, String> {
    let x = a["limit"].as_f64().unwrap_or(500.0);
    if x.fract() != 0.0 || !(0.0..=MAX_SAFE as f64).contains(&x) {
        Err("limit must be a non-negative safe integer".into())
    } else {
        Ok(x as usize)
    }
}
pub(crate) async fn ls(
    rt: &dyn AgentRuntime,
    a: &Value,
    limit: usize,
    signal: &CancellationToken,
) -> Outcome {
    let p = files::resolve(rt.cwd(), path_arg(a))?;
    if !directory(rt, &p, Some(signal)).await?
        && rt.read_file(&p, &Default::default()).await.is_err()
    {
        return Err(format!("Path not found: {}", p.display()));
    }
    if !directory(rt, &p, Some(signal)).await? {
        return Err(format!("Not a directory: {}", p.display()));
    }
    let opt = ListFilesOptions {
        limit: Some((limit + 1).min(MAX_SAFE)),
        include_directories: true,
        signal: Some(signal.clone()),
        ..Default::default()
    };
    let mut names: Vec<_> = rt
        .list_files(&p, &opt)
        .await
        .map_err(|e| format!("Cannot read directory: {e}"))?
        .iter()
        .map(|x| x.to_string_lossy().replace('\\', "/"))
        .collect();
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|k| std::env::var(k).ok().filter(|s| !s.is_empty()))
        .unwrap_or_default();
    let id = locale
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .replace('_', "-");
    let preferences = id
        .parse()
        .ok()
        .map(|locale| CollatorPreferences::from_locale_strict(&locale).unwrap_or_else(|p| p))
        .unwrap_or_default();
    let collator = Collator::try_new(preferences, Default::default()).map_err(err)?;
    names.sort_by(|x, y| collator.compare(&x.to_lowercase(), &y.to_lowercase()));
    let limit = limit.max(1);
    let mut rows = Vec::new();
    let mut reached = false;
    for mut name in names {
        if rows.len() >= limit {
            reached = true;
            break;
        }
        match directory(rt, &p.join(&name), Some(signal)).await {
            Ok(true) => name.push('/'),
            Ok(false) => {}
            Err(_) => continue,
        }
        rows.push(name);
    }
    if rows.is_empty() {
        return Ok(text("(empty directory)", None));
    }
    Ok(list_result(rows, limit, reached, true))
}
fn units(s: &str) -> String {
    s.encode_utf16()
        .map(|u| {
            char::from_u32(if (0xd800..=0xdfff).contains(&u) {
                0x10000 + u as u32
            } else {
                u as u32
            })
            .unwrap()
        })
        .collect()
}
fn glob(p: &str) -> Result<Regex, String> {
    let s = units(p);
    let mut chars = s.chars().peekable();
    let mut re = String::from(r"(?s)\A");
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.next_if_eq(&'*').is_some() => {
                re.push_str(if chars.next_if_eq(&'/').is_some() {
                    "(?:.*/)?"
                } else {
                    ".*"
                })
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            _ => re.push_str(&regex::escape(&c.to_string())),
        }
    }
    re.push_str(r"\z");
    Regex::new(&re).map_err(err)
}
fn relative(p: &Path, base: &Path) -> String {
    let a: Vec<_> = p.components().collect();
    let b: Vec<_> = base.components().collect();
    let count = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut parts = vec!["..".into(); b.len() - count];
    parts.extend(a[count..].iter().map(|s| s.as_os_str().to_string_lossy()));
    parts.join("/")
}
pub(crate) async fn find(rt: &dyn AgentRuntime, a: &Value, signal: &CancellationToken) -> Outcome {
    let root = files::resolve(rt.cwd(), path_arg(a))?;
    if !directory(rt, &root, Some(signal)).await? {
        return Err(format!("Path not found: {}", root.display()));
    }
    let limit = a["limit"].as_f64().unwrap_or(1000.).floor().max(1.0) as usize;
    let pattern = string(a, "pattern")?;
    let matcher = glob(pattern)?;
    let ignore = ["**/node_modules/**", "**/.git/**"];
    let ignores = [glob(ignore[0])?, glob(ignore[1])?];
    let opts = ListFilesOptions {
        recursive: true,
        pattern: Some(pattern.into()),
        limit: Some(limit.saturating_add(1)),
        ignore: ignore.map(String::from).to_vec(),
        signal: Some(signal.clone()),
        ..Default::default()
    };
    let mut rows = Vec::new();
    for path in rt.list_files(&root, &opts).await.map_err(err)? {
        let p = path.to_string_lossy().replace('\\', "/");
        let u = units(&p);
        if matcher.is_match(&u) && !ignores.iter().any(|r| r.is_match(&u)) {
            let mut name = relative(&files::clean(&root.join(p.trim_start_matches('/'))), &root);
            if p.ends_with('/') && !name.ends_with('/') {
                name.push('/');
            }
            rows.push(name);
            if rows.len() > limit {
                break;
            }
        }
    }
    if rows.is_empty() {
        return Ok(text("No files found matching pattern", None));
    }
    let reached = rows.len() > limit;
    rows.truncate(limit);
    Ok(list_result(rows, limit, reached, false))
}
fn list_result(
    rows: Vec<String>,
    limit: usize,
    reached: bool,
    ls: bool,
) -> felan_agent::AgentToolResult {
    let h = head(rows.join("\n"), MAX_SAFE);
    let mut output = h.text;
    let mut d = Map::new();
    let mut notices = Vec::new();
    if reached {
        let (key, n) = if ls {
            (
                "entryLimitReached",
                format!(
                    "{limit} entries limit reached. Use limit={} for more",
                    limit * 2
                ),
            )
        } else {
            (
                "resultLimitReached",
                format!("{limit} results limit reached"),
            )
        };
        notices.push(n);
        d.insert(key.into(), json!(limit));
    }
    if let Some(t) = h.truncated {
        notices.push("50.0KB limit reached".into());
        d.insert("truncation".into(), t);
    }
    if !notices.is_empty() {
        output += &format!("\n\n[{}]", notices.join(". "));
    }
    text(output, (!d.is_empty()).then_some(Value::Object(d)))
}
