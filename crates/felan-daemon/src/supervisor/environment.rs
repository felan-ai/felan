use crate::{
    Error, Result,
    lifecycle::sibling_coordinator,
    network::proxy_setting,
    target::{DaemonTarget, TRIAL_HOME_ENV, TargetKind, resolve_daemon_target},
};
use std::{collections::BTreeMap, env, fs, io, os::unix::process::CommandExt, process::Command};

const SPACE: [char; 2] = [' ', '\t'];
const WHITESPACE: [char; 3] = [' ', '\t', '\n'];

fn next_line(input: &str) -> &str {
    input.split_once('\n').map_or("", |(_, rest)| rest)
}

fn parse(input: &str) -> BTreeMap<String, String> {
    let input = input.replace('\r', "");
    let mut rest = input.trim_matches(WHITESPACE);
    let mut entries = BTreeMap::new();
    while !rest.is_empty() {
        let line = rest.split('\n').next().unwrap_or_default();
        if line.starts_with('#') {
            rest = next_line(rest);
            continue;
        }
        let Some((key, _)) = line.split_once('=') else {
            rest = next_line(rest).trim_start_matches(WHITESPACE);
            continue;
        };
        rest = &rest[key.len() + 1..];
        let key = key.trim_matches(SPACE);
        if rest.is_empty() || rest.starts_with('\n') {
            if key != "__proto__" {
                entries.insert(key.into(), String::new());
            }
            rest = next_line(rest);
            continue;
        }
        rest = rest.trim_start_matches(WHITESPACE);
        if key.is_empty() {
            continue;
        }
        let key = key
            .strip_prefix("export ")
            .unwrap_or(key)
            .trim_start_matches(SPACE);
        let value;
        if let Some(quote @ ('"' | '\'' | '`')) = rest.chars().next() {
            if let Some((quoted, tail)) = rest[1..].split_once(quote) {
                value = if quote == '"' {
                    quoted.replace("\\n", "\n")
                } else {
                    quoted.into()
                };
                if key != "__proto__" {
                    entries.insert(key.into(), value);
                }
                rest = next_line(tail);
                continue;
            } else {
                value = rest.split('\n').next().unwrap_or_default().into();
            }
        } else {
            value = rest
                .split(['#', '\n'])
                .next()
                .unwrap_or_default()
                .trim_matches(SPACE)
                .into();
        }
        if key != "__proto__" {
            entries.insert(key.into(), value);
        }
        rest = next_line(rest).trim_start_matches(WHITESPACE);
    }
    entries
}

fn overlay(entries: &BTreeMap<String, String>) -> BTreeMap<&str, &str> {
    entries
        .iter()
        .filter_map(|(key, value)| {
            // Node's environment uses C strings even when parseEnv returns embedded NULs.
            let key = key.split('\0').next()?;
            (!key.is_empty()).then_some((key, value.split('\0').next()?))
        })
        .collect()
}

#[doc(hidden)]
pub fn load_agent_environment(target: &DaemonTarget) -> Result<()> {
    let coordinator = if target.kind == TargetKind::Trial {
        std::path::PathBuf::new()
    } else {
        sibling_coordinator(&target.directory)?
    };
    let resolved = resolve_daemon_target(target, &coordinator)?;
    resolved.assert_trial_environment()?;
    resolved.check_trial_data_paths()?;
    let file = resolved.agent_dir().join(".env");
    let contents = (|| {
        let path = resolved.canonical(&file)?;
        if !fs::metadata(&path)?.is_file() {
            return Err(io::Error::other("not a regular file").into());
        }
        Ok(fs::read(path)?)
    })();
    let contents: Vec<u8> = match contents {
        Ok(contents) => contents,
        Err(Error { code: "ENOENT", .. }) => Vec::new(),
        Err(_) => {
            eprintln!("Felan daemon could not read .env; using the inherited environment.");
            Vec::new()
        }
    };
    let entries = parse(&String::from_utf8_lossy(&contents));
    let mut updates = overlay(&entries);
    if resolved.is_trial() {
        for key in ["HOME", "TMPDIR", "PWD", TRIAL_HOME_ENV] {
            updates.remove(key);
        }
        updates.insert("FELAN_AGENT_DIR", resolved.agent_dir().to_str().unwrap());
    }
    // Some lower-level clients construct their own HTTP clients from inherited environment variables.
    let proxy = resolved
        .canonical(&resolved.agent_dir().join("settings.json"))
        .ok()
        .filter(|path| fs::metadata(path).is_ok_and(|meta| meta.is_file()))
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|contents| felan_json::parse(&contents).ok());
    if let Ok(Some(proxy)) = proxy_setting(proxy.as_ref().and_then(|v| v.get("httpProxy"))) {
        for key in ["HTTP_PROXY", "HTTPS_PROXY"] {
            if env::var_os(key).is_none() {
                updates.entry(key).or_insert(proxy);
            }
        }
    }
    updates.retain(|key, value| env::var_os(key).is_none_or(|s| s != *value));
    if updates.is_empty() {
        return Ok(());
    }
    let exe = env::current_exe()?;
    let mut args = env::args_os();
    let argv0 = args.next().unwrap_or_else(|| exe.clone().into_os_string());
    Err(Command::new(exe)
        .arg0(argv0)
        .args(args)
        .envs(updates)
        .exec()
        .into())
}

#[cfg(test)]
mod tests {
    use super::{overlay, parse};
    use std::collections::BTreeMap;

    #[test]
    fn matches_node_parse_env() {
        let cases =
            felan_json::parse(include_str!("../../tests/agent-environment/cases.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let input = case["input"].as_str().unwrap();
            let expected: BTreeMap<String, String> =
                serde_json::from_value(case["expected"].clone()).unwrap();
            assert_eq!(parse(input), expected, "parseEnv input {input:?}");
        }
    }

    #[test]
    fn environment_overlay_is_idempotent() {
        let entries =
            parse("A=override\nB=\nC=\"value\"\nD\0prefix=abc\0rest\nD\0second=new\0rest");
        let mut env = BTreeMap::from([("A", "inherited"), ("B", ""), ("OTHER", "preserved")]);
        let mut updates = overlay(&entries);
        updates.retain(|key, value| env.get(key) != Some(value));
        assert_eq!(updates.keys().copied().collect::<Vec<_>>(), ["A", "C", "D"]);
        env.extend(updates);
        assert_eq!(env["A"], "override");
        assert_eq!(env["D"], "new");
        assert_eq!(env["OTHER"], "preserved");
        assert!(
            overlay(&entries)
                .iter()
                .all(|(key, value)| env.get(key) == Some(value))
        );
    }
}
