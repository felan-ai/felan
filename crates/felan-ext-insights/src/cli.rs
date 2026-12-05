use crate::data::is_whitespace;
use felan_extension::CompletionItem;

const USAGE: &str = "[--no-open] [--since <N>d] [--refresh|-r] [--md]";
const MAX_RANGE_DAYS: u32 = 99_999_999;
const FLAGS: [(&str, &str, &str); 5] = [
    (
        "--no-open",
        "--no-open",
        "Generate the report without opening it",
    ),
    (
        "--since",
        "--since <N>d",
        "Analyze sessions from the last N days",
    ),
    (
        "--refresh",
        "--refresh",
        "Force reparsing of unchanged session files",
    ),
    ("-r", "-r", "Alias for --refresh"),
    (
        "--md",
        "--md",
        "Export Markdown when Markdown output is available",
    ),
];

pub(crate) struct Options {
    pub open_report: bool,
    pub since_days: Option<u32>,
    pub refresh: bool,
    pub markdown: bool,
}

fn tokens(args: &str) -> impl DoubleEndedIterator<Item = &str> {
    args.split(is_whitespace).filter(|s| !s.is_empty())
}

pub(crate) fn parse(args: &str) -> Result<Options, String> {
    let mut tokens = tokens(args);
    let mut options = Options {
        open_report: true,
        since_days: None,
        refresh: false,
        markdown: false,
    };
    while let Some(token) = tokens.next() {
        match token {
            "--no-open" => options.open_report = false,
            "--refresh" | "-r" => options.refresh = true,
            "--md" => options.markdown = true,
            "--since" => {
                let value = tokens.next().ok_or(
                    "Missing value for --since. Use --since <N>d, for example --since 7d.",
                )?;
                options.since_days = Some(value.strip_suffix('d')
                    .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|s| s.trim_start_matches('0').parse::<u32>().ok())
                    .filter(|n| (1..=MAX_RANGE_DAYS).contains(n))
                    .ok_or_else(|| format!("Invalid --since value \"{value}\". Use a positive day range like 7d or 30d."))?);
            }
            other if other.starts_with('-') => {
                return Err(format!(
                    "Unknown option \"{other}\". Supported options: {USAGE}."
                ));
            }
            other => {
                return Err(format!(
                    "Unexpected argument \"{other}\". Usage: /insights {USAGE}."
                ));
            }
        }
    }
    Ok(options)
}

pub(crate) fn completions(args: &str) -> Vec<CompletionItem> {
    let prefix = tokens(args)
        .next_back()
        .filter(|s| s.starts_with('-'))
        .unwrap_or_default();
    FLAGS
        .into_iter()
        .filter(|(value, _, _)| value.starts_with(prefix))
        .map(|(value, label, description)| CompletionItem {
            value: value.into(),
            label: label.into(),
            description: Some(description.into()),
        })
        .collect()
}

#[cfg(test)]
pub(crate) fn since_cutoff(options: &Options, now: i64) -> Option<i64> {
    options
        .since_days
        .map(|days| now - i64::from(days) * crate::date::DAY_MS)
}
