use serde_json::Value;

const SYSTEM_PATHS: &[&str] = &[
    "/applications",
    "/bin",
    "/boot",
    "/cores",
    "/dev",
    "/etc",
    "/home",
    "/lib",
    "/lib64",
    "/library",
    "/media",
    "/mnt",
    "/network",
    "/opt",
    "/perflogs",
    "/private",
    "/proc",
    "/program files",
    "/program files (x86)",
    "/programdata",
    "/recovery",
    "/root",
    "/run",
    "/sbin",
    "/sys",
    "/system",
    "/system volume information",
    "/tmp",
    "/usr",
    "/users",
    "/var",
    "/volumes",
    "/windows",
];

const HOME_BUILTINS: &[&str] = &[
    ".trash",
    "applications",
    "desktop",
    "documents",
    "downloads",
    "library",
    "movies",
    "music",
    "pictures",
    "public",
];

pub(crate) fn js_whitespace(ch: char) -> bool {
    matches!(ch, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn has_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', ..])
}

pub fn validate_auto_index_path(path: &str) -> Result<String, String> {
    if path.is_empty() {
        return Err("path is empty".into());
    }
    let path = path.replace('\\', "/");
    let normalized = path.trim_end_matches('/');
    let without_drive = if has_drive(normalized) {
        &normalized[2..]
    } else {
        normalized
    };
    if without_drive.is_empty() {
        return Err("refusing to auto-index filesystem root".into());
    }
    if SYSTEM_PATHS.contains(&without_drive.to_lowercase().as_str()) {
        return Err(format!(
            "refusing to auto-index system directory: {normalized}"
        ));
    }
    if let Some(path) = without_drive.strip_prefix('/') {
        let mut parts = path.split('/');
        let base = parts.next().unwrap_or_default().replace('ſ', "s");
        if (base.eq_ignore_ascii_case("users") || base.eq_ignore_ascii_case("home"))
            && parts.next().is_some_and(|user| !user.is_empty())
        {
            match (parts.next(), parts.next()) {
                (None, _) => return Err("refusing to auto-index home directory".into()),
                (Some(dir), None) if HOME_BUILTINS.contains(&dir.to_lowercase().as_str()) => {
                    return Err("refusing to auto-index builtin user directory".into());
                }
                _ => {}
            }
        }
    }
    Ok(normalized.to_owned())
}

pub fn validate_configured(value: &Value) -> Option<String> {
    validate_configured_auto_index_path(value).err()
}

fn validate_configured_auto_index_path(value: &Value) -> Result<(), String> {
    let value = value.as_str().ok_or("must be a string")?;
    if value.is_empty() {
        return Ok(());
    }
    if value != value.trim_matches(js_whitespace) {
        return Err("must not include leading or trailing whitespace".into());
    }
    if value.contains('\0') {
        return Err("must not contain NUL bytes".into());
    }
    if !(value.starts_with('/')
        || value.starts_with("\\\\")
        || (has_drive(value) && matches!(value.as_bytes().get(2), Some(b'/' | b'\\'))))
    {
        return Err("must be an absolute path".into());
    }
    if value
        .split(['/', '\\'])
        .any(|segment| matches!(segment, "." | ".."))
    {
        return Err("must not contain dot path segments".into());
    }
    validate_auto_index_path(value).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_project_paths_on_posix_and_windows() {
        for (path, normalized) in [
            (
                "/Users/alice/Downloads/child",
                "/Users/alice/Downloads/child",
            ),
            (r"C:\Users\alice\code\", "C:/Users/alice/code"),
            (r"\\server\share\repos", "//server/share/repos"),
        ] {
            assert_eq!(validate_auto_index_path(path).as_deref(), Ok(normalized));
            assert_eq!(validate_configured_auto_index_path(&json!(path)), Ok(()));
        }
    }

    #[test]
    fn rejects_roots_and_exact_system_or_user_directories() {
        for (path, reason) in [
            ("", "path is empty"),
            ("/", "refusing to auto-index filesystem root"),
            (r"C:\", "refusing to auto-index filesystem root"),
            ("d:", "refusing to auto-index filesystem root"),
            (
                "/System",
                "refusing to auto-index system directory: /System",
            ),
            (
                r"C:\Windows\",
                "refusing to auto-index system directory: C:/Windows",
            ),
            ("/home/bob", "refusing to auto-index home directory"),
            ("/Uſers/alice", "refusing to auto-index home directory"),
            (
                "/Users/alice/Downloads",
                "refusing to auto-index builtin user directory",
            ),
        ] {
            assert_eq!(validate_auto_index_path(path), Err(reason.into()));
        }
    }

    #[test]
    fn distinguishes_empty_config_from_an_unsafe_configured_root() {
        assert_eq!(validate_configured_auto_index_path(&json!("")), Ok(()));
        for (value, reason) in [
            (json!(null), "must be a string"),
            (json!("work/repos"), "must be an absolute path"),
            (json!("d:"), "must be an absolute path"),
            (
                json!("/work/repos/../etc"),
                "must not contain dot path segments",
            ),
            (
                json!("\u{feff}/work"),
                "must not include leading or trailing whitespace",
            ),
            (json!("/work\0other"), "must not contain NUL bytes"),
        ] {
            assert_eq!(
                validate_configured_auto_index_path(&value),
                Err(reason.into())
            );
        }
    }
}
