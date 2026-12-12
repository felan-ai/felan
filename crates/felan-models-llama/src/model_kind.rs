use icu_collator::{Collator, CollatorBorrowed};
use serde_json::{Value, json};
use std::{cmp::Ordering, sync::LazyLock};

use crate::{Error, Result};

enum Kind<'a> {
    Preset,
    ModelsDir,
    Cache,
    PresetRepo(&'a str),
    PresetDraft(&'a str),
    Unknown,
}

impl Kind<'_> {
    fn rank(&self) -> u8 {
        match self {
            Self::Preset | Self::ModelsDir | Self::Unknown => 0,
            Self::Cache => 1,
            Self::PresetRepo(_) => 2,
            Self::PresetDraft(_) => 3,
        }
    }

    fn label(&self) -> Option<String> {
        Some(match self {
            Self::Preset => "preset".into(),
            Self::ModelsDir => "models-dir".into(),
            Self::Cache => "hf cache".into(),
            Self::PresetRepo(preset) => format!("hf cache · same repo as {preset}"),
            Self::PresetDraft(preset) => format!("hf cache · draft for {preset}"),
            Self::Unknown => return None,
        })
    }
}

pub(crate) struct Entry<'a> {
    pub(crate) model: &'a Value,
    kind: Kind<'a>,
}

impl Entry<'_> {
    pub(crate) fn compare(&self, other: &Self) -> Ordering {
        static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
            Collator::try_new(Default::default(), Default::default())
                .expect("built-in ICU collation data")
        });
        llama_model_is_loaded(other.model)
            .cmp(&llama_model_is_loaded(self.model))
            .then_with(|| self.kind.rank().cmp(&other.kind.rank()))
            .then_with(|| COLLATOR.compare(id(self.model), id(other.model)))
    }

    pub(crate) fn add_metadata(&self, definition: &mut Value) {
        definition["rank"] = json!(self.kind.rank());
        if let Some(label) = self.kind.label() {
            definition["label"] = json!(label);
        }
    }
}

pub fn llama_model_is_loaded(model: &Value) -> bool {
    matches!(
        model["status"]["value"].as_str(),
        Some("loaded" | "sleeping")
    )
}

pub(crate) fn classify(catalog: &[Value]) -> Result<Vec<Entry<'_>>> {
    let repos = preset_repos(catalog, "--hf-repo")?;
    let drafts = preset_repos(catalog, "--hf-repo-draft")?;
    Ok(catalog
        .iter()
        .map(|model| {
            let kind = match model["source"].as_str() {
                Some("preset") => Kind::Preset,
                Some("models_dir") => Kind::ModelsDir,
                Some("cache") => {
                    let lower = id(model).to_lowercase();
                    if let Some(preset) = repo_owner(&lower, &repos) {
                        Kind::PresetRepo(preset)
                    } else if let Some(preset) = repo_owner(&lower, &drafts) {
                        Kind::PresetDraft(preset)
                    } else {
                        Kind::Cache
                    }
                }
                _ => Kind::Unknown,
            };
            Entry { model, kind }
        })
        .collect())
}

fn id(model: &Value) -> &str {
    model["id"].as_str().unwrap_or_default()
}

fn preset_repos<'a>(catalog: &'a [Value], flag: &str) -> Result<Vec<(&'a str, String)>> {
    let mut repos = Vec::new();
    for model in catalog.iter().filter(|model| model["source"] == "preset") {
        let Some(args) = model["status"]["args"].as_array() else {
            continue;
        };
        for pair in args.windows(2).filter(|pair| pair[0] == flag) {
            let repo = pair[1].as_str().ok_or_else(|| {
                Error::new(
                    "TypeError",
                    if pair[1].is_null() {
                        "Cannot read properties of null (reading 'toLowerCase')"
                    } else {
                        "args[(index + 1)].toLowerCase is not a function"
                    },
                )
            })?;
            repos.push((id(model), repo.to_lowercase()));
        }
    }
    Ok(repos)
}

fn repo_owner<'a>(id: &str, repos: &[(&'a str, String)]) -> Option<&'a str> {
    repos
        .iter()
        .find(|(_, repo)| {
            if repo.contains(':') {
                id == repo
            } else {
                id.strip_prefix(repo)
                    .is_some_and(|tag| tag.starts_with(':'))
            }
        })
        .map(|(preset, _)| *preset)
}
