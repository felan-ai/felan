use super::text::{prefix, rx, trim, utf16_len};

pub(super) fn is_build(command: &str) -> bool {
    rx!(r"^(?:cargo\s+(?:build|check)|bun\s+build|npm\s+run\s+build|yarn\s+build|pnpm\s+build|(?:npx\s+)?tsc|make|cmake|gradle|mvn|go\s+(?:build|install)|python\s+setup\.py\s+build|pip\s+install)\b").is_match(command)
}

fn diagnostic_blocks<'a>(
    output: &'a str,
    mut classify: impl FnMut(&'a str) -> Line,
    continuation: &str,
) -> Vec<Vec<&'a str>> {
    let mut blocks = Vec::new();
    let mut current = Vec::new();
    let mut blanks = 0;
    for line in output.split('\n') {
        match classify(line) {
            Line::Start => {
                if !current.is_empty() {
                    blocks.push(std::mem::take(&mut current));
                }
                current.push(line);
                blanks = 0;
            }
            Line::Skip => (),
            Line::Other if !current.is_empty() => {
                if trim(line).is_empty() {
                    blanks += 1;
                    if blanks >= 2 && current.len() > 3 {
                        blocks.push(std::mem::take(&mut current));
                    } else {
                        current.push(line);
                    }
                } else if line.starts_with(crate::shapes::js_space)
                    || line.starts_with(continuation)
                {
                    current.push(line);
                    blanks = 0;
                } else {
                    blocks.push(std::mem::take(&mut current));
                }
            }
            Line::Other => (),
        }
    }
    if !current.is_empty() {
        blocks.push(current);
    }
    blocks
}

enum Line {
    Start,
    Skip,
    Other,
}

pub(super) fn filter_build(output: &str, command: &str) -> Option<String> {
    if !is_build(command) {
        return None;
    }
    let mut compiled = 0;
    let mut warnings = 0;
    let errors = diagnostic_blocks(
        output,
        |line| {
            if rx!(r"^\s*(?:Compiling|Checking|Building)\s+").is_match(line) {
                compiled += 1;
                Line::Skip
            } else if rx!(r"^\s*(?:Downloading|Downloaded|Fetching|Fetched|Updating|Updated|Generated|Creating|Running)\s+").is_match(line) {
                Line::Skip
            } else if ["error[", "error:", "[ERROR]", "FAIL"].iter().any(|prefix| line.starts_with(prefix)) {
                Line::Start
            } else if ["warning:", "[WARNING]", "warn:"].iter().any(|prefix| line.starts_with(prefix)) {
                warnings += 1;
                Line::Skip
            } else {
                Line::Other
            }
        },
        "-->",
    );
    if errors.is_empty() && warnings == 0 {
        return Some(format!("[OK] Build successful ({compiled} units compiled)"));
    }
    let mut result = Vec::new();
    if !errors.is_empty() {
        result.push(format!("[ERROR] {} error(s):", errors.len()));
        for block in errors.iter().take(5) {
            result.extend(block.iter().take(10).map(|line| (*line).to_owned()));
            if block.len() > 10 {
                result.push("  ...".into());
            }
        }
        if errors.len() > 5 {
            result.push(format!("... and {} more errors", errors.len() - 5));
        }
    }
    if warnings > 0 {
        result.push(format!("\n[WARN] {warnings} warning(s)"));
    }
    Some(result.join("\n"))
}

pub(super) fn is_test(command: &str) -> bool {
    rx!(r"^(?:(?:npm|pnpm|yarn|bun|cargo|go)\s+test|pytest|python\s+-m\s+pytest|(?:pnpm\s+)?(?:npx\s+)?vitest|(?:npx\s+)?jest|mocha|ava|tap)\b").is_match(command)
}

pub(super) fn aggregate_test(output: &str, command: &str) -> Option<String> {
    if !is_test(command) {
        return None;
    }
    let stats = [
        rx!(r"test result:\s*\w+\.\s*(\d+)\s*passed;\s*(\d+)\s*failed;(?:\s*(\d+)\s*ignored;)?"),
        rx!(r"(\d+)\s*(?i-u:passed)(?:,\s*(\d+)\s*(?i-u:failed))?(?:,\s*(\d+)\s*(?i-u:skipped))?"),
        rx!(r"(\d+)\s*(?i-u:pass)(?:,\s*(\d+)\s*(?i-u:fail))?(?:,\s*(\d+)\s*(?i-u:skip))?"),
        rx!(r"(?i-u:tests?):\s*(\d+)\s*(?i-u:passed)(?:,\s*(\d+)\s*(?i-u:failed))?(?:,\s*(\d+)\s*(?i-u:skipped))?"),
    ].into_iter().find_map(|pattern| pattern.captures(output));
    let number = |n: usize| {
        stats
            .as_ref()
            .and_then(|stats| stats.get(n))
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .unwrap_or_default()
    };
    let (mut passed, mut failed, skipped) = (number(1), number(2), number(3));
    if passed == 0. && failed == 0. {
        for line in output.split('\n') {
            if rx!(r"\b(?:ok|PASS)\b|[✓✔]").is_match(line) {
                passed += 1.;
            }
            if rx!(r"\b(?:FAIL|fail)\b|[✗✕]").is_match(line) {
                failed += 1.;
            }
        }
    }
    let mut result = vec![
        "Test Results:".into(),
        format!("   PASS: {} passed", js_number(passed)),
    ];
    if failed > 0. {
        result.push(format!("   FAIL: {} failed", js_number(failed)));
    }
    if skipped > 0. {
        result.push(format!("   SKIP: {} skipped", js_number(skipped)));
    }
    if failed > 0. {
        let blocks = diagnostic_blocks(
            output,
            |line| {
                if rx!(r"^(?:FAIL|FAILED)\s+|^\s*(?:●|✕)\s+|test\s+\w+\s+\.\.\.\s*FAILED|thread\s+'\w+'\s+panicked").is_match(line) { Line::Start } else { Line::Other }
            },
            "-",
        );
        if !blocks.is_empty() {
            result.push("\n   Failures:".into());
        }
        for block in blocks.iter().take(5) {
            result.push(format!("   - {}", shorten(block[0], 70)));
            for line in block
                .iter()
                .skip(1)
                .take(3)
                .filter(|line| !trim(line).is_empty())
            {
                result.push(format!("     {}", shorten(line, 65)));
            }
            if block.len() > 4 {
                result.push(format!("     ... ({} more lines)", block.len() - 4));
            }
        }
        if blocks.len() > 5 {
            result.push(format!("   ... and {} more failures", blocks.len() - 5));
        }
    }
    Some(result.join("\n"))
}

fn js_number(n: f64) -> String {
    if n.is_infinite() {
        "Infinity".into()
    } else {
        felan_json::number_to_string(n)
    }
}

fn shorten(line: &str, limit: usize) -> String {
    if utf16_len(line) <= limit {
        line.to_owned()
    } else {
        format!("{}...", prefix(line, limit))
    }
}

pub(super) fn compact_status(output: &str) -> String {
    if !output.contains('\n') && trim(output).is_empty() {
        return "Clean working tree".into();
    }
    let mut branch = "";
    let (mut staged, mut modified, mut untracked, mut conflicts) =
        (Vec::new(), Vec::new(), Vec::new(), 0);
    for line in output.split('\n') {
        if line.starts_with("##") {
            if let Some(b) = rx!(r"## ([^\r\n\u{2028}\u{2029}]+)")
                .captures(line)
                .and_then(|m| m.get(1))
            {
                branch = b.as_str().split("...").next().unwrap_or_default();
            }
            continue;
        }
        let mut chars = line.char_indices();
        let Some((_, first)) = chars.next() else {
            continue;
        };
        let Some((_, second)) = chars.next() else {
            continue;
        };
        let Some((idx, space)) = chars.next() else {
            continue;
        };
        let file = &line[idx + space.len_utf8()..];
        if matches!(first, 'M' | 'A' | 'D' | 'R' | 'C') {
            staged.push(file);
        }
        if first == 'U' {
            conflicts += 1;
        }
        if matches!(second, 'M' | 'D') {
            modified.push(file);
        }
        if first == '?' && second == '?' {
            untracked.push(file);
        }
    }
    let mut result = vec![format!("Branch: {branch}")];
    for (name, files, limit) in [
        ("Staged", staged, 5),
        ("Modified", modified, 5),
        ("Untracked", untracked, 3),
    ] {
        if !files.is_empty() {
            result.push(format!("{name}: {} files", files.len()));
            result.extend(files.iter().take(limit).map(|file| format!("  {file}")));
            if files.len() > limit {
                result.push(format!("  ... +{} more", files.len() - limit));
            }
        }
    }
    if conflicts > 0 {
        result.push(format!("Conflicts: {conflicts} files"));
    }
    trim(&result.join("\n")).into()
}

fn compact_diff(output: &str) -> String {
    let mut result = Vec::new();
    let mut have_file = false;
    let (mut added, mut removed) = (0, 0);
    let mut hunk = None;
    for line in output.split('\n') {
        if result.len() >= 50 {
            result.push("\n... (more changes truncated)".into());
            break;
        }
        if line.starts_with("diff --git") {
            if have_file && (added > 0 || removed > 0) {
                result.push(format!("  +{added} -{removed}"));
            }
            let file = rx!(r"diff --git a/[^\r\n\u{2028}\u{2029}]+ b/([^\r\n\u{2028}\u{2029}]+)")
                .captures(line)
                .and_then(|m| m.get(1))
                .map_or("unknown", |m| m.as_str());
            result.push(format!("\n> {file}"));
            have_file = true;
            (added, removed) = (0, 0);
            hunk = None;
            continue;
        }
        if line.starts_with("@@") {
            hunk = Some(0);
            let info = rx!(r"@@ [^\r\n\u{2028}\u{2029}]+ @@")
                .find(line)
                .map_or("@@", |m| m.as_str());
            result.push(format!("  {info}"));
            continue;
        }
        let Some(count) = &mut hunk else { continue };
        let record = if line.starts_with('+') && !line.starts_with("+++") {
            added += 1;
            true
        } else if line.starts_with('-') && !line.starts_with("---") {
            removed += 1;
            true
        } else {
            *count > 0 && !line.starts_with('\\')
        };
        if record && *count < 10 {
            result.push(format!("  {line}"));
            *count += 1;
            if *count == 10 {
                result.push("  ... (truncated)".into());
            }
        }
    }
    if have_file && (added > 0 || removed > 0) {
        result.push(format!("  +{added} -{removed}"));
    }
    result.join("\n")
}

pub(super) fn compact_git(output: &str, command: &str) -> Option<String> {
    if !rx!(r"^git\s+(?:diff|status|log|show|stash)\b").is_match(command) {
        return None;
    }
    if command.starts_with("git diff") {
        return output
            .split(['\r', '\n', '\u{2028}', '\u{2029}'])
            .any(|line| line.starts_with("diff --git "))
            .then(|| compact_diff(output));
    }
    if command.starts_with("git status") {
        return rx!(r"(?:^|[\r\n\u{2028}\u{2029}])(?:## |[MADR CU?]\S)")
            .is_match(output)
            .then(|| compact_status(output));
    }
    if command.starts_with("git log") {
        let mut lines = output.split('\n');
        let result = lines
            .by_ref()
            .take(20)
            .map(|line| {
                if utf16_len(line) > 80 {
                    format!("{}...", prefix(line, 77))
                } else {
                    line.into()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let remaining = lines.count();
        return Some(if remaining > 0 {
            format!("{result}\n... and {remaining} more commits")
        } else {
            result
        });
    }
    None
}
