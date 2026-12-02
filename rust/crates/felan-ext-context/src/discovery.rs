use indexmap::IndexSet;
use regex::Regex;
use std::{
    borrow::Cow,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};

static FILE_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i-u:<file)[\t-\r \u{00a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+",
        r#"[^>]*(?-u:\b)(?i-u:name)=(?:"([^"\r\n\u{2028}\u{2029}]*)"|'([^'\r\n\u{2028}\u{2029}]*)')[^>]*>"#,
    ))
    .expect("valid CLI file tag pattern")
});

pub(crate) fn file_block_names(text: &str) -> Vec<String> {
    FILE_TAG
        .captures_iter(text)
        .filter_map(|m| {
            let name = m.get(1).or_else(|| m.get(2))?.as_str();
            let decoded = if name.contains('&') {
                Cow::Owned(
                    name.replace("&quot;", "\"")
                        .replace("&apos;", "'")
                        .replace("&lt;", "<")
                        .replace("&gt;", ">")
                        .replace("&amp;", "&"),
                )
            } else {
                Cow::Borrowed(name)
            };
            let name = decoded.trim_matches(js_whitespace);
            (!name.is_empty()).then(|| name.to_owned())
        })
        .collect::<IndexSet<_>>()
        .into_iter()
        .collect()
}

pub(crate) fn js_whitespace(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn normalize_absolute(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => (),
            Component::ParentDir => {
                result.pop();
            }
            component => result.push(component),
        }
    }
    result
}

pub(crate) fn observed_path(observed: &str, cwd: &Path) -> Option<(PathBuf, PathBuf)> {
    let observed = observed.trim_matches(js_whitespace);
    let observed = observed.strip_prefix('@').unwrap_or(observed);
    if observed.is_empty() || !cwd.is_absolute() {
        return None;
    }

    let cwd = normalize_absolute(cwd);
    let file = normalize_absolute(&join(&cwd, Path::new(observed)));
    if !file.is_absolute() || !inside(&file, &cwd) {
        return None;
    }
    Some((file, cwd))
}

pub(crate) fn comparison_path(path: &Path) -> Cow<'_, str> {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        Cow::Owned(path.replace('\\', "/").to_lowercase())
    } else {
        path
    }
}

fn inside(path: &Path, root: &Path) -> bool {
    if cfg!(windows) {
        let path = comparison_path(path);
        let root = comparison_path(root);
        path == root
            || path
                .strip_prefix(root.as_ref())
                .is_some_and(|suffix| root.ends_with('/') || suffix.starts_with('/'))
    } else {
        path.starts_with(root)
    }
}

fn join(cwd: &Path, path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if !path.has_root()
            && let Some(Component::Prefix(prefix)) = path.components().next()
            && let Prefix::Disk(drive) = prefix.kind()
            && let Some(Component::Prefix(base)) = cwd.components().next()
            && base.kind() == Prefix::Disk(drive)
            && let Ok(relative) = path.strip_prefix(prefix.as_os_str())
        {
            return cwd.join(relative);
        }
    }
    cwd.join(path)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn posix_backslashes_do_not_alias_directory_separators() {
        let cwd = Path::new("/workspace");
        assert!(observed_path(r"/workspace\alias/file", cwd).is_none());
        let (file, _) = observed_path(r"nested\literal/file", cwd).unwrap();
        assert_eq!(
            comparison_path(file.parent().unwrap()),
            r"/workspace/nested\literal"
        );
    }
}
