pub(crate) fn is_windows_runtime_path(path: &str) -> bool {
    is_windows_absolute(path) || uses_windows_separators(path)
}

pub(crate) fn join_runtime_path(base: &str, child: &str) -> String {
    let windows = is_windows_runtime_path(base);
    let separator = if windows { "\\" } else { "/" };
    let other = if windows { '/' } else { '\\' };
    let base = base.replace(other, separator);
    let prefix = base.trim_end_matches(separator);
    let prefix = if prefix.is_empty() && base.starts_with(separator) {
        separator
    } else {
        prefix
    };
    let mut result = prefix.to_owned();
    for part in child.split(['/', '\\']).filter(|part| !part.is_empty()) {
        if !result.is_empty() && !result.ends_with(separator) {
            result.push_str(separator);
        }
        result.push_str(part);
    }
    result
}

pub(crate) fn normalize_runtime_path(path: &str, cwd: &str) -> String {
    let windows =
        is_windows_absolute(path) || is_windows_absolute(cwd) || uses_windows_separators(cwd);
    let cwd = cwd.replace('\\', "/");
    let path = path.replace('\\', "/");
    let candidate = if path.starts_with('/') || (windows && has_drive_prefix(&path)) {
        path
    } else {
        format!("{}/{}", cwd.trim_end_matches('/'), path)
    };
    let (prefix, remainder, protected) = if windows && has_drive_prefix(&candidate) {
        (format!("{}/", &candidate[..2]), &candidate[2..], 0)
    } else if let Some(remainder) = candidate.strip_prefix("//").filter(|_| windows) {
        ("//".into(), remainder, 2)
    } else if let Some(remainder) = candidate.strip_prefix('/') {
        ("/".into(), remainder, 0)
    } else {
        (String::new(), candidate.as_str(), 0)
    };
    let mut parts = Vec::new();
    for part in remainder.split('/') {
        match part {
            "" | "." => (),
            ".." => {
                if parts.len() > protected {
                    parts.pop();
                }
            }
            _ => parts.push(part),
        }
    }
    let mut result = prefix + &parts.join("/");
    if result.is_empty() {
        result.push('.');
    }
    if windows {
        result = result.to_lowercase();
    }
    let is_root = result == "/" || (result.len() == 3 && has_drive_prefix(&result));
    if !is_root && result.ends_with('/') {
        result.pop();
    }
    result
}

pub(crate) fn is_runtime_path_under_root(path: &str, root: &str, cwd: &str) -> bool {
    let path = normalize_runtime_path(path, cwd);
    let root = normalize_runtime_path(root, cwd);
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|tail| tail.starts_with('/'))
}

fn is_windows_absolute(path: &str) -> bool {
    path.starts_with("\\\\")
        || matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

fn has_drive_prefix(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':'] | [drive, b':', b'/', ..] if drive.is_ascii_alphabetic())
}

fn uses_windows_separators(path: &str) -> bool {
    path.contains('\\') && !path.contains('/')
}
