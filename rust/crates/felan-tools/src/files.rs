use icu_normalizer::DecomposingNormalizer;
use regex::Regex;
use std::{
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};
use url::Url;

pub(crate) fn resolve(cwd: &Path, path: &str) -> Result<PathBuf, String> {
    let s = path
        .replace(['\u{00a0}', '\u{202f}', '\u{205f}', '\u{3000}'], " ")
        .replace(|c| ('\u{2000}'..='\u{200a}').contains(&c), " ");
    let s = s.strip_prefix('@').unwrap_or(&s);
    let p = if s == "~" || s.starts_with("~/") {
        std::env::home_dir()
            .ok_or("Home directory not found")?
            .join(s.strip_prefix("~/").unwrap_or("").trim_start_matches('/'))
    } else if s.starts_with("file://") {
        let u = Url::parse(s).map_err(|_| "Invalid URL")?;
        if u.host_str().is_some() && !cfg!(windows) {
            return Err(format!(
                "File URL host must be \"localhost\" or empty on {}",
                if cfg!(target_os = "macos") {
                    "darwin"
                } else {
                    "linux"
                }
            ));
        }
        if u.path().to_ascii_lowercase().contains("%2f") {
            return Err("File URL path must not include encoded / characters".into());
        }
        let bytes = u.path().as_bytes();
        if bytes.iter().enumerate().any(|(i, b)| {
            *b == b'%'
                && !bytes
                    .get(i + 1..i + 3)
                    .is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit))
        }) {
            return Err("URI malformed".into());
        }
        let path = u.to_file_path().map_err(|_| "Invalid file URL path")?;
        if path.to_str().is_none() {
            return Err("URI malformed".into());
        }
        path
    } else {
        cwd.join(s)
    };
    Ok(clean(&p))
}
pub(crate) fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c.as_os_str()),
        }
    }
    out
}
pub(crate) async fn read_path(cwd: &Path, s: &str) -> Result<PathBuf, String> {
    let path = resolve(cwd, s)?;
    let p = path.to_string_lossy();
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Ok(path);
    }
    static AM_PM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" ((?i:am|pm))\.").unwrap());
    let am = AM_PM.replace_all(&p, "\u{202f}$1.");
    let nfd = DecomposingNormalizer::new_nfd().normalize(&p);
    for variant in [
        am.as_ref(),
        nfd.as_ref(),
        &p.replace('\'', "’"),
        &nfd.replace('\'', "’"),
    ] {
        if variant != p && tokio::fs::try_exists(variant).await.unwrap_or(false) {
            return Ok(variant.into());
        }
    }
    Ok(path)
}
