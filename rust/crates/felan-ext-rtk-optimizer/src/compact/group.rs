use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::Hash;

use super::text::{compact_path, prefix, rx, trim, utf16_len};

struct Groups<K, V> {
    indexes: HashMap<K, usize>,
    ordered: Vec<(K, V)>,
}

impl<K: Copy + Eq + Hash, V: Default> Groups<K, V> {
    fn new() -> Self {
        Self {
            indexes: HashMap::new(),
            ordered: Vec::new(),
        }
    }

    fn get_or_add(&mut self, key: K) -> &mut V {
        let index = *self.indexes.entry(key).or_insert_with(|| {
            let index = self.ordered.len();
            self.ordered.push((key, V::default()));
            index
        });
        &mut self.ordered[index].1
    }
}

pub(super) fn group_search(output: &str, max_results: usize) -> Option<String> {
    let mut files = Groups::<_, Vec<(&str, &str)>>::new();
    let mut total = 0;
    for line in output.split('\n') {
        if trim(line).is_empty() {
            continue;
        }
        if let Some(matches) =
            rx!(r"^([^\r\n\u{2028}\u{2029}]+?):(\d+)?:([^\r\n\u{2028}\u{2029}]+)$").captures(line)
        {
            let file = matches.get(1)?.as_str();
            let line_number = matches.get(2).map_or("?", |m| m.as_str());
            let content = matches.get(3)?.as_str();
            files.get_or_add(file).push((line_number, content));
            total += 1;
        }
    }
    if total == 0 {
        return None;
    }
    let mut result = format!("{total} matches in {} files:\n\n", files.ordered.len());
    files.ordered.sort_by_key(|(file, _)| *file);
    let mut shown = 0;
    for (file, matches) in files.ordered {
        if shown >= max_results {
            break;
        }
        let shown_matches = matches.len().min(10);
        let _ = writeln!(
            result,
            "> {} ({} matches):",
            compact_path(file, 50),
            matches.len()
        );
        for (number, content) in matches.iter().take(shown_matches) {
            let content = trim(content);
            if utf16_len(content) > 70 {
                let _ = writeln!(result, "    {number}: {}...", prefix(content, 67));
            } else {
                let _ = writeln!(result, "    {number}: {content}");
            }
        }
        if matches.len() > shown_matches {
            let _ = writeln!(result, "  +{} more", matches.len() - shown_matches);
        }
        result.push('\n');
        shown += shown_matches;
    }
    if total > shown {
        let _ = writeln!(result, "... +{} more", total - shown);
    }
    Some(result)
}

fn lint_issue(line: &str) -> Option<(&str, &str, bool)> {
    if let Some(m) =
        rx!(r"^([^\r\n\u{2028}\u{2029}]+):\d+:\d+:\s*([^\r\n\u{2028}\u{2029}]+)$").captures(line)
    {
        let file = m.get(1)?.as_str();
        let content = m.get(2)?.as_str();
        let warning = rx!(r"(?i-u:warning)").is_match(content);
        let rule = rx!(r"\[([^\r\n\u{2028}\u{2029}]+?)\]$")
            .captures(content)
            .and_then(|m| m.get(1))
            .map_or("unknown", |m| m.as_str());
        return Some((file, rule, warning));
    }
    let m = rx!(
        r"^(error|warning):\s*[^\r\n\u{2028}\u{2029}]+?\s+at\s+([^\r\n\u{2028}\u{2029}]+):\d+:\d+$"
    )
    .captures(line)?;
    Some((m.get(2)?.as_str(), "unknown", &m[1] == "warning"))
}

pub(super) fn aggregate_linter(output: &str, command: &str) -> Option<String> {
    if !rx!(r"^(?:(?:pnpm\s+)?(?:npx\s+)?eslint|(?:npx\s+)?prettier|ruff|pylint|mypy|flake8|black|cargo\s+clippy|golangci-lint)\b").is_match(command) {
        return None;
    }
    let name = [
        (rx!(r"(?:^|\s)eslint\b"), "ESLint"),
        (rx!(r"^ruff\b"), "Ruff"),
        (rx!(r"^pylint\b"), "Pylint"),
        (rx!(r"^mypy\b"), "MyPy"),
        (rx!(r"^flake8\b"), "Flake8"),
        (rx!(r"clippy\b"), "Clippy"),
        (rx!(r"^golangci-lint\b"), "GolangCI-Lint"),
        (rx!(r"prettier\b"), "Prettier"),
    ]
    .into_iter()
    .find(|(pattern, _)| pattern.is_match(command))
    .map_or("Linter", |(_, name)| name);
    let mut rules = Groups::<_, usize>::new();
    let mut files = Groups::<_, Vec<&str>>::new();
    let (mut warnings, mut errors) = (0, 0);
    for (file, rule, warning) in output.split('\n').filter_map(lint_issue) {
        *rules.get_or_add(rule) += 1;
        files.get_or_add(file).push(rule);
        if warning {
            warnings += 1;
        } else {
            errors += 1;
        }
    }
    if warnings + errors == 0 {
        return Some(format!("[OK] {name}: No issues found"));
    }
    let mut result = format!(
        "{name}: {errors} errors, {warnings} warnings in {} files\n═══════════════════════════════════════\nTop rules:\n",
        files.ordered.len()
    );
    rules
        .ordered
        .sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    for (rule, count) in rules.ordered.into_iter().take(10) {
        let _ = writeln!(result, "  {rule} ({count}x)");
    }
    result.push_str("\nTop files:\n");
    files
        .ordered
        .sort_by_key(|(_, issues)| std::cmp::Reverse(issues.len()));
    for (file, issues) in files.ordered.into_iter().take(10) {
        let _ = writeln!(
            result,
            "  {} ({} issues)",
            compact_path(file, 40),
            issues.len()
        );
        let mut rules = Groups::<_, usize>::new();
        for issue in issues {
            *rules.get_or_add(issue) += 1;
        }
        rules
            .ordered
            .sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        for (rule, count) in rules.ordered.into_iter().take(3) {
            let _ = writeln!(result, "    {rule} ({count})");
        }
    }
    Some(result)
}
