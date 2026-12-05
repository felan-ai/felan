use super::command::{
    aggregate_test, compact_git, compact_status, filter_build, is_build, is_test,
};
use super::group::{aggregate_linter, group_search};
use super::source::{Language, detect_language, filter_aggressive, filter_minimal, smart_truncate};
use super::text::{compact_path, normalize_command, truncate_head_tail};
use super::{Config, ContentBlock, Options, Value, compact, json, strip_ansi};

fn configuration(source: &Value) -> Config {
    let source = &source["outputCompaction"];
    let flag = |name| source[name].as_bool().unwrap();
    Config {
        enabled: flag("enabled"),
        strip_ansi: flag("stripAnsi"),
        read_compaction: source["readCompaction"]["enabled"].as_bool().unwrap(),
        truncate: source["truncate"]["enabled"].as_bool().unwrap(),
        truncate_max_chars: source["truncate"]["maxChars"].as_u64().unwrap() as usize,
        source_code_filtering_enabled: flag("sourceCodeFilteringEnabled"),
        preserve_exact_skill_reads: flag("preserveExactSkillReads"),
        source_filtering: source["sourceCodeFiltering"].as_str().unwrap().into(),
        smart_truncate: source["smartTruncate"]["enabled"].as_bool().unwrap(),
        smart_truncate_max_lines: source["smartTruncate"]["maxLines"].as_u64().unwrap() as usize,
        aggregate_test_output: flag("aggregateTestOutput"),
        filter_build_output: flag("filterBuildOutput"),
        compact_git_output: flag("compactGitOutput"),
        aggregate_linter_output: flag("aggregateLinterOutput"),
        group_search_output: flag("groupSearchOutput"),
    }
}

fn compact_result(event: &Value, config: &Value, options: &Value) -> Value {
    let content = serde_json::from_value::<Vec<ContentBlock>>(event["content"].clone()).unwrap();
    match compact(
        event["toolName"].as_str().unwrap(),
        event["input"].as_object().unwrap(),
        &content,
        &configuration(config),
        Options {
            cwd: options["cwd"].as_str().unwrap(),
            agent_dir: options["agentDir"].as_str().unwrap(),
            command: options["command"].as_str(),
            failed: options["failed"].as_bool().unwrap_or_default(),
        },
    ) {
        Some(outcome) => {
            json!({"changed": true, "content": outcome.content, "techniques": outcome.techniques, "metadata": outcome.metadata})
        }
        None => json!({"changed": false, "techniques": []}),
    }
}

fn language_name(lang: Language) -> &'static str {
    match lang {
        Language::TypeScript => "typescript",
        Language::JavaScript => "javascript",
        Language::Python => "python",
        Language::Rust => "rust",
        Language::Go => "go",
        Language::Java => "java",
        Language::C => "c",
        Language::Cpp => "cpp",
        Language::Unknown => "unknown",
    }
}

fn invoke(name: &str, args: &[Value]) -> Value {
    let str_at = |index: usize| args[index].as_str().unwrap();
    let int_at = |index: usize| args[index].as_u64().unwrap() as usize;
    let command = |index: usize| normalize_command(args[index].as_str()).unwrap_or_default();
    let language = |index| match str_at(index) {
        "typescript" => Language::TypeScript,
        "rust" => Language::Rust,
        other => panic!("unhandled fixture language: {other}"),
    };
    match name {
        "compactToolResult" => compact_result(&args[0], &args[1], &args[2]),
        "stripAnsi" => json!(strip_ansi(str_at(0))),
        "stripAnsiFast" => {
            let result = strip_ansi(str_at(0));
            assert!(matches!(result, std::borrow::Cow::Borrowed(_)));
            json!(result)
        }
        "normalizeCommandForDetection" => json!(normalize_command(args[0].as_str())),
        "isBuildCommand" => json!(is_build(&command(0))),
        "filterBuildOutput" => json!(filter_build(str_at(0), &command(1))),
        "isTestCommand" => json!(is_test(&command(0))),
        "aggregateTestOutput" => json!(aggregate_test(str_at(0), &command(1))),
        "compactGitOutput" => json!(compact_git(str_at(0), &command(1))),
        "compactStatus" => json!(compact_status(str_at(0))),
        "aggregateLinterOutput" => json!(aggregate_linter(str_at(0), &command(1))),
        "compactPath" => json!(compact_path(str_at(0), int_at(1))),
        "groupSearchResults" => json!(group_search(
            str_at(0),
            args.get(1).map_or(50, |_| int_at(1))
        )),
        "detectLanguage" => json!(language_name(detect_language(str_at(0)))),
        "filterMinimal" => json!(filter_minimal(str_at(0), language(1))),
        "filterAggressive" => json!(filter_aggressive(str_at(0), language(1))),
        "smartTruncate" => json!(smart_truncate(str_at(0), int_at(1))),
        "truncate" => {
            json!(truncate_head_tail(str_at(0), int_at(1), 1.0 / 3.0, |_| "...".into()).0)
        }
        "truncateHeadTail" => {
            let (text, omitted) = truncate_head_tail(str_at(0), int_at(1), 1.0 / 3.0, |omitted| {
                format!("\n[{omitted} omitted]\n")
            });
            json!({"text": text, "omittedCharacters": omitted})
        }
        other => panic!("unhandled fixture call: {other}"),
    }
}

fn replay(title: &str) {
    let cases = felan_json::parse(include_str!("../../tests/compact-oracle.json")).unwrap();
    for (index, call) in cases[title].as_array().unwrap().iter().enumerate() {
        let name = call["name"].as_str().unwrap();
        let actual = invoke(name, call["args"].as_array().unwrap());
        assert_eq!(
            felan_json::to_string(&actual),
            felan_json::to_string(&call["result"]),
            "{title}, call {}: {name}",
            index + 1
        );
    }
}

macro_rules! oracle_cases {
    ($($test:ident: $title:literal),+ $(,)?) => {$(
        #[test]
        fn $test() { replay($title); }
    )+};
}

oracle_cases! {
    command_metadata: "compacts ordinary command output and records metadata",
    codex_envelope: "preserves the Codex envelope while compacting only its Output payload",
    stdin_origin: "uses an originating Codex command for write_stdin chunks",
    exact_read_default_or_range: "keeps reads exact by default and when a range is explicit",
    windows_skill: "preserves Windows-runtime skill reads on a non-Windows controller",
    read_banner: "marks opt-in lossy read truncation with a banner",
    anchor_boundaries: "never cuts through anchored read lines",
    grep_by_file: "groups grep output by file",
    command_head_and_tail: "retains both ends of a large command result",
    failed_command: "does not turn failed output into a synthetic success",
    complete_json: "preserves complete JSON instead of cutting it",
    unrelated_tool: "leaves unrelated tools untouched",
    non_text: "preserves non-text blocks beside compacted Codex output",
    ansi: "strips CSI and OSC ANSI sequences without copying plain text",
    command_detection: "normalizes environment-prefixed command chains for detection",
    build: "detects and compacts build output",
    test_output: "summarizes test runs and retains failure details",
    git: "compacts raw git diff, status, and log output only for matching commands",
    linter: "aggregates linter issues by rule and file",
    search: "groups search results and shortens long paths",
    source: "detects languages and filters source at minimal and aggressive levels",
    truncation: "applies smart line truncation and hard head-tail character truncation",
    mixed_content: "records mixed content counts, failure truncation, and per-block technique order",
    anchor_transforms: "records anchor-preserving transforms and guarded read filters",
    unicode_and_directives: "records Unicode-safe truncation and preserved source directives",
}
