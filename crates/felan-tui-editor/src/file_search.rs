use std::{
    io,
    sync::{Mutex, PoisonError},
};

use ignore::{WalkBuilder, WalkState, overrides::OverrideBuilder};
use regex::bytes::RegexBuilder;
use tokio_util::sync::CancellationToken;

use crate::autocomplete::FileSearch;

const MAX_RESULTS: usize = 100;

/// Lists what `fd --max-results 100 --type f --type d --follow --hidden` lists with `.git` excluded:
/// the same ignore files, and a pattern that is case-sensitive only when it has an uppercase letter.
pub(crate) fn run(search: &FileSearch, cancel: &CancellationToken) -> io::Result<String> {
    let root = std::path::absolute(&search.directory)?;
    let pattern = RegexBuilder::new(&search.pattern)
        .case_insensitive(!search.pattern.chars().any(char::is_uppercase))
        .dot_matches_new_line(true)
        .build()
        .map_err(io::Error::other)?;
    let mut exclude = OverrideBuilder::new(&root);
    for glob in ["!.git", "!.git/*", "!.git/**"] {
        exclude.add(glob).map_err(io::Error::other)?;
    }
    let found = Mutex::new(Vec::new());
    WalkBuilder::new(&root)
        .hidden(false)
        .follow_links(true)
        .max_depth(search.shallow.then_some(1))
        .overrides(exclude.build().map_err(io::Error::other)?)
        .add_custom_ignore_filename(".fdignore")
        .build_parallel()
        .run(|| {
            Box::new(|entry| {
                if cancel.is_cancelled() {
                    return WalkState::Quit;
                }
                let Ok(entry) = entry else {
                    return WalkState::Continue;
                };
                let directory = match entry.file_type() {
                    Some(kind) if kind.is_dir() => true,
                    Some(kind) if kind.is_file() => false,
                    _ => return WalkState::Continue,
                };
                let path = entry.path();
                let subject = if search.full_path {
                    path.as_os_str()
                } else {
                    entry.file_name()
                };
                let Some(relative) = path.strip_prefix(&root).ok().filter(|_| entry.depth() > 0)
                else {
                    return WalkState::Continue;
                };
                if !pattern.is_match(subject.as_encoded_bytes()) {
                    return WalkState::Continue;
                }
                let mut line = relative.to_string_lossy().into_owned();
                if directory {
                    line.push('/');
                }
                let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
                if found.len() < MAX_RESULTS {
                    found.push(line);
                }
                if found.len() < MAX_RESULTS {
                    WalkState::Continue
                } else {
                    WalkState::Quit
                }
            })
        });
    if cancel.is_cancelled() {
        return Ok(String::new());
    }
    Ok(found
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .join("\n"))
}
