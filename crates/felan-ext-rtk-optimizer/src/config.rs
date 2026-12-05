use felan_extension::config::{Config as Settings, ConfigDefinition, ConfigField, FieldType};
use serde_json::json;
use std::sync::Arc;

pub(crate) struct Config {
    pub enabled: bool,
    pub suggest: bool,
    pub guard: bool,
    pub rewrite_notifications: bool,
    pub track_savings: bool,
    pub output: crate::compact::Config,
}

pub(crate) fn definition() -> ConfigDefinition {
    let boolean =
        |value, description| ConfigField::new(FieldType::Boolean, json!(value), description);
    let choice = |value, description, choices: &[&str]| {
        let mut f = ConfigField::new(FieldType::String, json!(value), description);
        f.values = Some(choices.iter().map(|v| (*v).into()).collect());
        f
    };
    fn range(value: u32, description: &str, min: u32, max: u32) -> ConfigField {
        let mut f = ConfigField::new(FieldType::Number, json!(value), description);
        f.validate = Some(Arc::new(move |v| {
            (!v.as_f64()
                .is_some_and(|x| x.fract() == 0. && (f64::from(min)..=f64::from(max)).contains(&x)))
            .then(|| format!("must be an integer from {min} to {max}"))
        }));
        f
    }
    ConfigDefinition {
        id: "rtkOptimizer".into(),
        title: "RTK optimizer".into(),
        fields: [
            (
                "enabled",
                boolean(true, "Enable RTK command rewriting and compaction"),
            ),
            (
                "mode",
                choice(
                    "rewrite",
                    "Rewrite commands or only suggest rewrites",
                    &["rewrite", "suggest"],
                ),
            ),
            (
                "guardWhenRtkMissing",
                boolean(true, "Bypass RTK when the executable is unavailable"),
            ),
            (
                "showRewriteNotifications",
                boolean(false, "Show rewrite notifications"),
            ),
            (
                "compactionEnabled",
                boolean(true, "Enable output compaction"),
            ),
            (
                "stripAnsi",
                boolean(true, "Strip ANSI sequences from command output"),
            ),
            (
                "readCompaction",
                boolean(false, "Enable lossy read compaction"),
            ),
            ("truncate", boolean(true, "Enable hard output truncation")),
            (
                "truncateMaxChars",
                range(
                    12_000,
                    "Maximum characters after truncation",
                    1_000,
                    200_000,
                ),
            ),
            (
                "sourceCodeFilteringEnabled",
                boolean(false, "Enable source-code filtering"),
            ),
            (
                "preserveExactSkillReads",
                boolean(false, "Preserve exact skill reads"),
            ),
            (
                "sourceFiltering",
                choice(
                    "none",
                    "Source-code filtering level",
                    &["none", "minimal", "aggressive"],
                ),
            ),
            ("smartTruncate", boolean(false, "Enable smart truncation")),
            (
                "smartTruncateMaxLines",
                range(220, "Maximum lines for smart truncation", 40, 4_000),
            ),
            (
                "aggregateTestOutput",
                boolean(true, "Aggregate test output"),
            ),
            ("filterBuildOutput", boolean(true, "Filter build output")),
            ("compactGitOutput", boolean(true, "Compact Git output")),
            (
                "aggregateLinterOutput",
                boolean(true, "Aggregate linter output"),
            ),
            ("groupSearchOutput", boolean(true, "Group search output")),
            ("trackSavings", boolean(true, "Track output savings")),
        ]
        .into_iter()
        .map(|(name, field)| (name.into(), field))
        .collect(),
    }
}

impl Config {
    pub(crate) fn from(settings: &Settings) -> Self {
        let flag = |name| settings[name].as_bool().expect("resolved RTK flag");
        let size = |name| settings[name].as_f64().expect("resolved RTK limit") as usize;
        Self {
            enabled: flag("enabled"),
            suggest: settings["mode"] == "suggest",
            guard: flag("guardWhenRtkMissing"),
            rewrite_notifications: flag("showRewriteNotifications"),
            track_savings: flag("trackSavings"),
            output: crate::compact::Config {
                enabled: flag("compactionEnabled"),
                strip_ansi: flag("stripAnsi"),
                read_compaction: flag("readCompaction"),
                truncate: flag("truncate"),
                truncate_max_chars: size("truncateMaxChars"),
                source_code_filtering_enabled: flag("sourceCodeFilteringEnabled"),
                preserve_exact_skill_reads: flag("preserveExactSkillReads"),
                source_filtering: settings["sourceFiltering"]
                    .as_str()
                    .expect("resolved RTK filter")
                    .into(),
                smart_truncate: flag("smartTruncate"),
                smart_truncate_max_lines: size("smartTruncateMaxLines"),
                aggregate_test_output: flag("aggregateTestOutput"),
                filter_build_output: flag("filterBuildOutput"),
                compact_git_output: flag("compactGitOutput"),
                aggregate_linter_output: flag("aggregateLinterOutput"),
                group_search_output: flag("groupSearchOutput"),
            },
        }
    }

    pub(crate) fn source_filter_note(&self) -> bool {
        let o = &self.output;
        self.enabled
            && o.enabled
            && o.read_compaction
            && o.source_code_filtering_enabled
            && o.source_filtering != "none"
            && (o.smart_truncate || o.truncate)
    }
}
