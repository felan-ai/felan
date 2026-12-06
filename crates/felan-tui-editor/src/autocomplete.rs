use std::{
    collections::HashSet, future::Future, io, path::PathBuf, pin::Pin, process::Stdio, rc::Rc,
    sync::LazyLock,
};

use felan_tui_core::{
    fuzzy::fuzzy_filter,
    utils::{autocomplete_boundary, autocomplete_separator},
};
pub use felan_tui_widgets::SelectItem as AutocompleteItem;
use futures::future::{Either, select};
use tokio::io::AsyncReadExt;
pub use tokio_util::sync::CancellationToken;

use crate::text::{byte, js_space, trim, units};

pub type CompletionFuture<T> = Pin<Box<dyn Future<Output = T>>>;
pub type EditorLines = Vec<Rc<String>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub line: usize,
    pub col: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutocompleteSuggestions {
    pub items: Vec<AutocompleteItem>,
    pub prefix: String,
}

pub struct Completion {
    pub lines: EditorLines,
    pub cursor: Cursor,
}

pub trait AutocompleteProvider {
    fn trigger_characters(&self) -> &[char] {
        &[]
    }
    fn get_suggestions(
        &self,
        lines: EditorLines,
        cursor: Cursor,
        force: bool,
        cancel: CancellationToken,
    ) -> CompletionFuture<Option<AutocompleteSuggestions>>;
    fn apply_completion(
        &self,
        lines: EditorLines,
        cursor: Cursor,
        item: &AutocompleteItem,
        prefix: &str,
    ) -> Completion;
    fn should_trigger_file_completion(&self, _lines: &[Rc<String>], _cursor: Cursor) -> bool {
        true
    }
}

pub type ArgumentCompletions = Rc<dyn Fn(&str) -> CompletionFuture<Option<Vec<AutocompleteItem>>>>;

#[derive(Clone)]
pub struct SlashCommand {
    pub name: String,
    pub description: Option<String>,
    pub argument_hint: Option<String>,
    pub argument_completions: Option<ArgumentCompletions>,
}

impl SlashCommand {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            argument_hint: None,
            argument_completions: None,
        }
    }
}

impl From<AutocompleteItem> for SlashCommand {
    fn from(item: AutocompleteItem) -> Self {
        Self {
            description: item.description,
            ..Self::new(item.value)
        }
    }
}

pub struct DirectoryEntry {
    pub name: String,
    pub is_directory: bool,
}

pub trait AutocompleteIo {
    fn read_dir(&self, directory: &str) -> io::Result<Vec<DirectoryEntry>>;
    fn is_directory(&self, path: &str) -> bool;
    fn run_fd(
        &self,
        executable: &str,
        args: Vec<String>,
        cancel: CancellationToken,
    ) -> CompletionFuture<io::Result<String>>;
}

#[derive(Default)]
pub struct RealAutocompleteIo;

impl AutocompleteIo for RealAutocompleteIo {
    fn read_dir(&self, directory: &str) -> io::Result<Vec<DirectoryEntry>> {
        std::fs::read_dir(directory)?
            .map(|entry| {
                let entry = entry?;
                let kind = entry.file_type()?;
                Ok(DirectoryEntry {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    is_directory: kind.is_dir() || (kind.is_symlink() && entry.path().is_dir()),
                })
            })
            .collect()
    }

    fn is_directory(&self, path: &str) -> bool {
        std::path::Path::new(path).is_dir()
    }

    fn run_fd(
        &self,
        executable: &str,
        args: Vec<String>,
        cancel: CancellationToken,
    ) -> CompletionFuture<io::Result<String>> {
        let executable = PathBuf::from(executable);
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Ok(String::new());
            }
            tokio::runtime::Handle::try_current()
                .map_err(|_| io::Error::other("fd requires a Tokio runtime"))?;
            let mut command = tokio::process::Command::new(executable);
            command
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let mut child = command.spawn()?;
            let mut stdout = child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("fd stdout is unavailable"))?;
            let mut bytes = Vec::new();
            let read = async {
                stdout.read_to_end(&mut bytes).await?;
                child.wait().await
            };
            let status = match select(Box::pin(read), Box::pin(cancel.cancelled())).await {
                Either::Left((status, _)) => Some(status?),
                Either::Right(_) => None,
            };
            if let Some(status) = status {
                if status.success() {
                    Ok(String::from_utf8_lossy(&bytes).into_owned())
                } else {
                    Ok(String::new())
                }
            } else {
                child.kill().await?;
                Ok(String::new())
            }
        })
    }
}

#[derive(Clone)]
pub struct CombinedAutocompleteProvider {
    commands: Rc<[SlashCommand]>,
    base_path: Rc<str>,
    home: Rc<str>,
    fd_path: Option<Rc<str>>,
    io: Rc<dyn AutocompleteIo>,
}

impl CombinedAutocompleteProvider {
    pub fn new(
        commands: Vec<SlashCommand>,
        base_path: impl Into<Rc<str>>,
        home: impl Into<Rc<str>>,
        fd_path: Option<String>,
        io: Rc<dyn AutocompleteIo>,
    ) -> Self {
        Self {
            commands: commands.into(),
            base_path: base_path.into(),
            home: home.into(),
            fd_path: fd_path.filter(|s| !s.is_empty()).map(Rc::from),
            io,
        }
    }

    fn commands(&self, prefix: &str) -> Vec<AutocompleteItem> {
        let bare = fuzzy_filter(&self.commands, prefix, |cmd| {
            cmd.name.strip_prefix("skill:").unwrap_or(&cmd.name)
        });
        let missed: Vec<_> = self
            .commands
            .iter()
            .filter(|cmd| {
                cmd.name.starts_with("skill:") && !bare.iter().any(|&hit| std::ptr::eq(hit, *cmd))
            })
            .collect();
        let other = fuzzy_filter(&missed, prefix, |cmd| &cmd.name);
        bare.into_iter()
            .chain(other.into_iter().copied())
            .map(|cmd| {
                let hint = cmd.argument_hint.as_deref().filter(|s| !s.is_empty());
                let desc = cmd.description.as_deref().filter(|s| !s.is_empty());
                let description = match (hint, desc) {
                    (Some(hint), Some(desc)) => Some(format!("{hint} — {desc}")),
                    (Some(text), None) | (None, Some(text)) => Some(text.to_owned()),
                    _ => None,
                };
                AutocompleteItem {
                    value: cmd.name.clone(),
                    label: cmd.name.clone(),
                    description,
                }
            })
            .collect()
    }

    fn expand_home(&self, path: &str) -> String {
        if path == "~" {
            self.home.to_string()
        } else if let Some(tail) = path.strip_prefix("~/") {
            let mut expanded = join(&self.home, tail);
            if path.ends_with('/') && !expanded.ends_with('/') {
                expanded.push('/');
            }
            expanded
        } else {
            path.to_owned()
        }
    }

    fn files(&self, prefix: &str) -> Vec<AutocompleteItem> {
        let (raw, at, quoted) = parse_prefix(prefix);
        let expanded = self.expand_home(raw);
        let (dir, stem) = if raw.is_empty() || raw == "~" || raw.ends_with('/') {
            (expanded.as_str(), "")
        } else {
            (dirname(&expanded), basename(&expanded))
        };
        let search = if raw.starts_with('~') || expanded.starts_with('/') {
            dir.to_owned()
        } else {
            join(&self.base_path, dir)
        };
        let Ok(entries) = self.io.read_dir(&search) else {
            return Vec::new();
        };
        let stem = stem.to_lowercase();
        let mut suggestions: Vec<_> = entries
            .into_iter()
            .filter(|entry| entry.name.to_lowercase().starts_with(&stem))
            .map(|entry| {
                let DirectoryEntry { name, is_directory } = entry;
                let path = if raw.ends_with('/') {
                    format!("{raw}{name}")
                } else if let Some(tail) = raw.strip_prefix("~/") {
                    format!("~/{}", join(dirname(tail), &name))
                } else if raw.starts_with('/') {
                    format!("{}/{name}", dirname(raw).trim_end_matches('/'))
                } else if raw.contains(['/', '\\']) {
                    let normalized = join(dirname(raw), &name);
                    if raw.starts_with("./") {
                        format!("./{normalized}")
                    } else {
                        normalized
                    }
                } else if raw.starts_with('~') {
                    format!("~/{name}")
                } else {
                    name.clone()
                };
                let suffix = if is_directory { "/" } else { "" };
                let path = format!("{}{suffix}", display_path(&path));
                AutocompleteItem {
                    value: completion_value(&path, at, quoted),
                    label: format!("{name}{suffix}"),
                    description: None,
                }
            })
            .collect();
        suggestions.sort_by(|a, b| {
            b.label
                .ends_with('/')
                .cmp(&a.label.ends_with('/'))
                .then_with(|| compare(&a.label, &b.label))
        });
        suggestions
    }

    async fn fuzzy_files(
        &self,
        query: &str,
        quoted: bool,
        cancel: CancellationToken,
    ) -> Vec<AutocompleteItem> {
        let Some(fd) = &self.fd_path else {
            return Vec::new();
        };
        let normalized = display_path(query);
        let scoped = normalized.rsplit_once('/').and_then(|(base, tail)| {
            let base = format!("{base}/");
            let directory = if base.starts_with("~/") {
                self.expand_home(&base)
            } else if base.starts_with('/') {
                base.clone()
            } else {
                join(&self.base_path, &base)
            };
            self.io
                .is_directory(&directory)
                .then_some((directory, tail, base))
        });
        let (dir, query, base) = scoped
            .as_ref()
            .map_or((&*self.base_path, query, ""), |(dir, query, base)| {
                (dir.as_str(), *query, base.as_str())
            });
        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        let lower = query.to_lowercase();
        for depth in [true, false] {
            if cancel.is_cancelled() {
                return Vec::new();
            }
            let args = fd_args(dir, query, depth);
            let Ok(output) = self.io.run_fd(fd, args, cancel.clone()).await else {
                continue;
            };
            for mut path in trim(&output)
                .split('\n')
                .filter(|s| !s.is_empty())
                .map(display_path)
            {
                if path.starts_with("./") {
                    path.drain(..2);
                }
                let stripped = path.trim_end_matches('/');
                if stripped == ".git"
                    || stripped.starts_with(".git/")
                    || stripped.contains("/.git/")
                    || !seen.insert(path.clone())
                {
                    continue;
                }
                let is_directory = path.ends_with('/');
                let mut score = if lower.is_empty() {
                    1
                } else {
                    let name = basename(stripped).to_lowercase();
                    if name == lower {
                        100
                    } else if name.starts_with(&lower) {
                        80
                    } else if name.contains(&lower) {
                        50
                    } else if path.to_lowercase().contains(&lower) {
                        30
                    } else {
                        0
                    }
                };
                if score > 0 {
                    if !lower.is_empty() && is_directory {
                        score += 10;
                    }
                    let depth = path.split('/').filter(|s| !s.is_empty()).count();
                    entries.push((path, is_directory, score, depth));
                }
            }
        }
        if cancel.is_cancelled() {
            return Vec::new();
        }
        entries.sort_by(|(a, _, sa, da), (b, _, sb, db)| {
            sb.cmp(sa)
                .then(da.cmp(db))
                .then_with(|| units(a).cmp(&units(b)))
                .then_with(|| compare(a, b))
        });
        entries
            .into_iter()
            .take(20)
            .map(|(path, is_dir, _, _)| {
                let suffix = if is_dir { "/" } else { "" };
                let stripped = path.strip_suffix('/').unwrap_or(&path);
                let description = format!("{base}{stripped}");
                AutocompleteItem {
                    value: completion_value(&format!("{description}{suffix}"), true, quoted),
                    label: format!("{}{suffix}", basename(stripped)),
                    description: Some(description),
                }
            })
            .collect()
    }
}

impl AutocompleteProvider for CombinedAutocompleteProvider {
    fn get_suggestions(
        &self,
        lines: EditorLines,
        cursor: Cursor,
        force: bool,
        cancel: CancellationToken,
    ) -> CompletionFuture<Option<AutocompleteSuggestions>> {
        let provider = self.clone();
        Box::pin(async move {
            let before = before_cursor(&lines, cursor);
            let token = last_token(before);
            let quoted = quoted_prefix(before);
            let (prefix, items) = if let Some(at) = quoted
                .filter(|p| p.starts_with('@'))
                .or_else(|| token.starts_with('@').then_some(token))
            {
                let (raw, _, quoted) = parse_prefix(at);
                (at, provider.fuzzy_files(raw, quoted, cancel).await)
            } else if let Some(command) = before
                .trim_start_matches(js_space)
                .strip_prefix('/')
                .filter(|_| !force)
            {
                if let Some((name, args)) = command.split_once(' ') {
                    let completer = provider
                        .commands
                        .iter()
                        .find(|cmd| cmd.name == name)?
                        .argument_completions
                        .as_ref()?;
                    (args, completer(args).await?)
                } else {
                    (
                        before.trim_start_matches(js_space),
                        provider.commands(command),
                    )
                }
            } else {
                let path = quoted.or_else(|| {
                    (force
                        || token.contains('/')
                        || token.starts_with('.')
                        || (token.is_empty()
                            && !before.is_empty()
                            && autocomplete_boundary(before)))
                    .then_some(token)
                })?;
                (path, provider.files(path))
            };
            (!items.is_empty()).then(|| AutocompleteSuggestions {
                items,
                prefix: prefix.to_owned(),
            })
        })
    }

    fn apply_completion(
        &self,
        lines: EditorLines,
        cursor: Cursor,
        item: &AutocompleteItem,
        prefix: &str,
    ) -> Completion {
        apply_completion(lines, cursor, item, prefix)
    }

    fn should_trigger_file_completion(&self, lines: &[Rc<String>], cursor: Cursor) -> bool {
        let before = trim(before_cursor(lines, cursor));
        !before.starts_with('/') || before.contains(' ')
    }
}

pub fn apply_completion(
    mut lines: EditorLines,
    cursor: Cursor,
    item: &AutocompleteItem,
    prefix: &str,
) -> Completion {
    let line = lines.get(cursor.line).map_or("", |line| line.as_str());
    let end = byte(line, cursor.col);
    let start_units = cursor.col as isize - units(prefix) as isize;
    let start = if start_units < 0 {
        units(line).saturating_sub(start_units.unsigned_abs())
    } else {
        start_units as usize
    };
    let before = &line[..byte(line, start)];
    let after = &line[end..];
    let after =
        if (prefix.starts_with('"') || prefix.starts_with("@\"")) && item.value.ends_with('"') {
            after.strip_prefix('"').unwrap_or(after)
        } else {
            after
        };
    let slash = prefix
        .strip_prefix('/')
        .is_some_and(|p| trim(before).is_empty() && !p.contains('/'));
    let dir = item.label.ends_with('/');
    let leading = if slash { "/" } else { "" };
    let trailing = if slash || (prefix.starts_with('@') && !dir) {
        " "
    } else {
        ""
    };
    let col = units(before) + leading.len() + units(&item.value) + trailing.len()
        - usize::from(!slash && dir && item.value.ends_with('"'));
    let text = Rc::new(format!("{before}{leading}{}{trailing}{after}", item.value));
    if cursor.line >= lines.len() {
        lines.resize_with(cursor.line + 1, Rc::default);
    }
    lines[cursor.line] = text;
    Completion {
        lines,
        cursor: Cursor { col, ..cursor },
    }
}

fn before_cursor(lines: &[Rc<String>], cursor: Cursor) -> &str {
    let line = lines.get(cursor.line).map_or("", |line| line.as_str());
    &line[..byte(line, cursor.col)]
}

fn delimiter(c: char) -> bool {
    matches!(c, ' ' | '\t' | '"' | '\'' | '=') || autocomplete_separator(c.encode_utf8(&mut [0; 4]))
}

fn closer(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '<' => Some('>'),
        '`' => Some('`'),
        _ => None,
    }
}

fn last_token(text: &str) -> &str {
    let mut token = text.rsplit(delimiter).next().unwrap_or("");
    while let Some(close) = token.chars().next().and_then(closer) {
        if token[1..].contains(close) {
            break;
        }
        token = &token[1..];
    }
    token
}

pub(crate) fn quoted_prefix(text: &str) -> Option<&str> {
    let mut current = None;
    for (pos, _) in text.match_indices('"') {
        current = if current.is_some() { None } else { Some(pos) };
    }
    let quote = current?;
    let start = if text[..quote].ends_with('@') {
        quote - 1
    } else {
        quote
    };
    let before = text[..start].trim_end_matches(|c| closer(c).is_some());
    (autocomplete_boundary(before) || before.chars().next_back().is_some_and(delimiter))
        .then_some(&text[start..])
}

fn parse_prefix(prefix: &str) -> (&str, bool, bool) {
    let at = prefix.starts_with('@');
    let rest = prefix.strip_prefix('@').unwrap_or(prefix);
    (
        rest.strip_prefix('"').unwrap_or(rest),
        at,
        rest.starts_with('"'),
    )
}

fn completion_value(path: &str, at: bool, quoted: bool) -> String {
    let prefix = if at { "@" } else { "" };
    if quoted || autocomplete_separator(path) {
        format!("{prefix}\"{path}\"")
    } else {
        format!("{prefix}{path}")
    }
}

fn display_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn dirname(path: &str) -> &str {
    match path.trim_end_matches('/').rfind('/') {
        None if path.starts_with('/') => "/",
        None => ".",
        Some(0) => "/",
        Some(i) => &path[..i],
    }
}

fn basename(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

fn join(base: &str, tail: &str) -> String {
    let path = if base.is_empty() {
        tail.to_owned()
    } else if tail.is_empty() {
        base.to_owned()
    } else {
        format!("{base}/{tail}")
    };
    let absolute = path.starts_with('/');
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if absolute => {}
            _ => parts.push(part),
        }
    }
    let mut joined = parts.join("/");
    if absolute {
        joined.insert(0, '/');
    } else if joined.is_empty() {
        joined.push('.');
    }
    if path.ends_with('/') && !joined.ends_with('/') {
        joined.push('/');
    }
    joined
}

fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    static COLLATOR: LazyLock<Option<icu_collator::CollatorBorrowed<'static>>> =
        LazyLock::new(|| {
            icu_collator::Collator::try_new(Default::default(), Default::default()).ok()
        });
    COLLATOR
        .as_ref()
        .map_or_else(|| a.cmp(b), |c| c.compare(a, b))
}

fn fd_args(directory: &str, query: &str, depth: bool) -> Vec<String> {
    let mut args: Vec<_> = [
        "--base-directory",
        directory,
        "--max-results",
        "100",
        "--type",
        "f",
        "--type",
        "d",
        "--follow",
        "--hidden",
        "--exclude",
        ".git",
        "--exclude",
        ".git/*",
        "--exclude",
        ".git/**",
    ]
    .map(str::to_owned)
    .into();
    if depth {
        args.extend(["--max-depth".into(), "1".into()]);
    }
    let query = display_path(query);
    if !query.is_empty() {
        let pattern = if query.contains('/') {
            args.push("--full-path".into());
            let trimmed = query.trim_matches('/');
            if trimmed.is_empty() {
                query
            } else {
                let separator = r"[\\/]";
                let mut result = trimmed
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .map(fd_escape)
                    .collect::<Vec<_>>()
                    .join(separator);
                if query.ends_with('/') {
                    result.push_str(separator);
                }
                result
            }
        } else {
            fd_escape(&query)
        };
        args.extend(["--".into(), pattern]);
    }
    args
}

fn fd_escape(s: &str) -> String {
    let mut result = String::new();
    for c in s.chars() {
        if ".*+?^${}()|[]\\".contains(c) {
            result.push('\\');
        }
        result.push(c);
    }
    result
}
