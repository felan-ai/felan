mod scope;
pub use scope::{Scope, ScopeDiagnostic, ScopedModel, resolve_scope};

use crate::{Model, default_model, default_models};
use indexmap::IndexMap;
use serde::Serialize;
use std::{borrow::Cow, cmp::Ordering, sync::LazyLock};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ThinkingSuffix {
    None,
    Strict,
    Lenient,
}

pub struct ReferenceRequest<'a> {
    pub text: &'a str,
    pub provider: Option<&'a str>,
    pub thinking_suffix: ThinkingSuffix,
    pub fuzzy: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target<'a> {
    pub provider: &'a str,
    pub provider_models: Vec<&'a Model>,
    pub model_text: String,
    pub model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
}

#[derive(Serialize)]
#[serde(
    tag = "status",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum ReferenceResult<'a> {
    Resolved {
        model: &'a Model,
        #[serde(skip_serializing_if = "Option::is_none")]
        thinking_level: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    Ambiguous {
        candidates: Vec<&'a Model>,
        usable_count: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        thinking_level: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    NotFound {
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<Target<'a>>,
    },
}

fn compare(a: &str, b: &str) -> Ordering {
    static COLLATOR: LazyLock<icu_collator::CollatorBorrowed<'static>> = LazyLock::new(|| {
        icu_collator::Collator::try_new(Default::default(), Default::default())
            .expect("built-in ICU collation data")
    });
    COLLATOR.compare(a, b)
}

fn valid_level(level: &str) -> bool {
    matches!(
        level,
        "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
    )
}
fn split_suffix(text: &str) -> Option<(&str, &str)> {
    text.rsplit_once(':')
        .filter(|(_, level)| valid_level(level))
}

fn split_prefix<'a, 'b>(text: &'a str, models: &[&'b Model]) -> Option<(&'b str, &'a str)> {
    text.match_indices('/').rev().find_map(|(i, _)| {
        let prefix = text[..i].trim().to_lowercase();
        let rest = text[i + 1..].trim();
        if rest.is_empty() || prefix.is_empty() {
            return None;
        }
        models
            .iter()
            .filter(|m| m.provider.trim().to_lowercase() == prefix)
            .map(|m| m.provider.as_str())
            .max_by_key(|p| p.encode_utf16().count())
            .map(|p| (p, rest))
    })
}

fn alias(id: &str) -> bool {
    !id.rsplit_once('-')
        .is_some_and(|(_, s)| s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit()))
}

fn fuzzy<'a>(text: &str, models: &[&'a Model]) -> Vec<&'a Model> {
    let lower = text.to_lowercase();
    models
        .iter()
        .copied()
        .filter(|m| m.id.to_lowercase().contains(&lower) || m.name.to_lowercase().contains(&lower))
        .collect()
}
fn best<'a>(models: &[&'a Model]) -> Option<&'a Model> {
    let mut best: Option<&Model> = None;
    for &model in models {
        let rank = model.rank.unwrap_or(0.0);
        if rank.is_nan() {
            return None;
        }
        if best.is_none_or(|current| {
            let current_rank = current.rank.unwrap_or(0.0);
            rank < current_rank
                || (rank == current_rank
                    && alias(&model.id)
                        .cmp(&alias(&current.id))
                        .then_with(|| compare(&model.id, &current.id))
                        .is_gt())
        }) {
            best = Some(model);
        }
    }
    best
}
fn same_provider(models: &[&Model]) -> bool {
    models
        .first()
        .is_none_or(|first| models.iter().all(|m| m.provider == first.provider))
}
fn one(model: &Model) -> ReferenceResult<'_> {
    ReferenceResult::Resolved {
        model,
        thinking_level: None,
        warning: None,
    }
}
fn many(candidates: Vec<&Model>, usable_count: usize) -> ReferenceResult<'_> {
    ReferenceResult::Ambiguous {
        candidates,
        usable_count,
        thinking_level: None,
        warning: None,
    }
}

fn select<'a>(
    text: &str,
    pool: &[&'a Model],
    allow_fuzzy: bool,
    usable: &impl Fn(&str) -> bool,
) -> Option<ReferenceResult<'a>> {
    let lower = text.to_lowercase();
    let raw: Vec<_> = pool
        .iter()
        .copied()
        .filter(|m| m.id.to_lowercase() == lower)
        .collect();
    let named = split_prefix(text, pool).and_then(|(p, rest)| {
        let provider_models: Vec<_> = pool.iter().copied().filter(|m| m.provider == p).collect();
        let rest_lower = rest.to_lowercase();
        provider_models
            .iter()
            .copied()
            .find(|m| m.id.to_lowercase() == rest_lower)
            .or_else(|| raw.iter().copied().find(|m| m.provider == p))
            .or_else(|| {
                allow_fuzzy
                    .then(|| best(&fuzzy(rest, &provider_models)))
                    .flatten()
            })
    });
    let mut candidates: Vec<_> = named.into_iter().collect();
    candidates.extend(
        raw.into_iter()
            .filter(|m| named.is_none_or(|n| !std::ptr::eq(n, *m))),
    );
    if let Some(first) = candidates.first() {
        if same_provider(&candidates) || named.is_some_and(|m| usable(&m.provider)) {
            return Some(one(first));
        }
        let others: Vec<_> = candidates[usize::from(named.is_some())..]
            .iter()
            .copied()
            .filter(|m| usable(&m.provider))
            .collect();
        if others.len() == 1 {
            return Some(one(others[0]));
        }
        if let Some(model) = named
            && others.is_empty()
        {
            return Some(one(model));
        }
        return Some(many(candidates, others.len()));
    }
    if !allow_fuzzy {
        return None;
    }
    let mut matches = fuzzy(text, pool);
    let mut has_usable = false;
    if !same_provider(&matches) {
        let active: Vec<_> = matches
            .iter()
            .copied()
            .filter(|m| usable(&m.provider))
            .collect();
        if !active.is_empty() {
            matches = active;
            has_usable = true;
        }
    }
    let model = best(&matches)?;
    matches.retain(|m| m.id == model.id);
    if same_provider(&matches) {
        Some(one(model))
    } else {
        let n = if has_usable { matches.len() } else { 0 };
        Some(many(matches, n))
    }
}

pub fn resolve_reference<'a>(
    request: &ReferenceRequest<'_>,
    models: impl IntoIterator<Item = &'a Model>,
    usable: impl Fn(&str) -> bool,
) -> ReferenceResult<'a> {
    let text = request.text.trim();
    if text.is_empty() {
        return ReferenceResult::NotFound { target: None };
    }
    let constraint = request
        .provider
        .filter(|p| !p.is_empty())
        .map(str::to_lowercase);
    let pool: Vec<_> = models
        .into_iter()
        .filter(|m| {
            constraint
                .as_ref()
                .is_none_or(|p| m.provider.to_lowercase() == *p)
        })
        .collect();
    let mut part = text;
    let mut suffixes = Vec::new();
    loop {
        if let Some(mut found) = select(part, &pool, request.fuzzy, &usable) {
            let (level, warning) = match &mut found {
                ReferenceResult::Resolved {
                    thinking_level,
                    warning,
                    ..
                }
                | ReferenceResult::Ambiguous {
                    thinking_level,
                    warning,
                    ..
                } => (thinking_level, warning),
                ReferenceResult::NotFound { .. } => unreachable!(),
            };
            for (pattern, suffix) in suffixes.into_iter().rev() {
                if valid_level(suffix) {
                    *level = warning.is_none().then(|| suffix.to_owned());
                } else {
                    *level = None;
                    *warning = Some(format!(
                        "Invalid thinking level \"{suffix}\" in pattern \"{pattern}\". Using default instead."
                    ));
                }
            }
            return found;
        }
        let Some((base, suffix)) = part.rsplit_once(':') else {
            break;
        };
        if request.thinking_suffix == ThinkingSuffix::None
            || request.thinking_suffix == ThinkingSuffix::Strict && !valid_level(suffix)
        {
            break;
        }
        suffixes.push((part, suffix));
        part = base;
    }
    let split = split_prefix(text, &pool);
    let anchor = if constraint.is_some() {
        pool.first().copied()
    } else {
        split.and_then(|(p, _)| pool.iter().copied().find(|m| m.provider == p))
    };
    let target = anchor.map(|m| {
        let model_text = split.map_or(text, |(_, rest)| rest);
        let suffix = (request.thinking_suffix != ThinkingSuffix::None)
            .then(|| split_suffix(model_text))
            .flatten();
        Target {
            provider: &m.provider,
            provider_models: pool
                .iter()
                .copied()
                .filter(|n| n.provider == m.provider)
                .collect(),
            model_text: model_text.into(),
            model_id: suffix.map_or(model_text, |(base, _)| base).into(),
            thinking_level: suffix.map(|(_, level)| level.to_owned()),
        }
    });
    ReferenceResult::NotFound { target }
}

pub fn exact_reference<'a>(
    text: &str,
    models: impl IntoIterator<Item = &'a Model>,
) -> Option<&'a Model> {
    match resolve_reference(
        &ReferenceRequest {
            text,
            provider: None,
            thinking_suffix: ThinkingSuffix::None,
            fuzzy: false,
        },
        models,
        |_| true,
    ) {
        ReferenceResult::Resolved { model, .. } => Some(model),
        _ => None,
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliResult<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<Cow<'a, Model>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
pub fn resolve_cli<'a>(
    provider: Option<&str>,
    text: Option<&str>,
    thinking: Option<&str>,
    inline_key: bool,
    models: impl IntoIterator<Item = &'a Model>,
    usable: impl Fn(&str) -> bool,
) -> CliResult<'a> {
    let error = |msg: String| CliResult {
        error: Some(msg),
        ..Default::default()
    };
    let Some(text) = text.filter(|s| !s.is_empty()) else {
        return CliResult::default();
    };
    let models: Vec<_> = models.into_iter().collect();
    if models.is_empty() {
        return error(
            "No models available. Check your installation or add models to models.json.".into(),
        );
    }
    if let Some(p) = provider.filter(|p| !p.is_empty())
        && !models
            .iter()
            .any(|m| m.provider.to_lowercase() == p.to_lowercase())
    {
        return error(format!(
            "Unknown provider \"{p}\". Use --list-models to see available providers/models."
        ));
    }
    let req = ReferenceRequest {
        text,
        provider,
        thinking_suffix: ThinkingSuffix::Strict,
        fuzzy: true,
    };
    match resolve_reference(&req, models, |p| !inline_key && usable(p)) {
        ReferenceResult::Resolved {
            model,
            thinking_level,
            warning,
        } => CliResult {
            model: Some(Cow::Borrowed(model)),
            thinking_level,
            warning,
            error: None,
        },
        ReferenceResult::Ambiguous {
            candidates,
            usable_count,
            ..
        } => {
            let mut ids: Vec<_> = candidates
                .iter()
                .map(|m| format!("{}/{}", m.provider, m.id))
                .collect();
            ids.sort_by(|a, b| compare(a, b));
            let hint = if inline_key {
                "--api-key does not choose a provider."
            } else if usable_count == 0 {
                "No matching provider is authenticated."
            } else {
                "More than one matching provider is authenticated."
            };
            error(format!(
                "Model \"{text}\" is ambiguous across providers: {}. {hint} Use --provider or provider/model.",
                ids.join(", ")
            ))
        }
        ReferenceResult::NotFound { target: None } => error(format!(
            "Model \"{text}\" not found. Use --list-models to see available models."
        )),
        ReferenceResult::NotFound {
            target: Some(target),
        } => {
            let (id, level) = if thinking.is_some() {
                (target.model_text, None)
            } else {
                (target.model_id, target.thinking_level)
            };
            let base = default_model(target.provider)
                .and_then(|id| target.provider_models.iter().copied().find(|m| m.id == id))
                .unwrap_or(target.provider_models[0]);
            let mut model = base.clone();
            model.id = id.clone();
            model.name = id.clone();
            if thinking
                .or(level.as_deref())
                .is_some_and(|s| !s.is_empty() && s != "off")
            {
                model.reasoning = true;
            }
            CliResult {
                model: Some(Cow::Owned(model)),
                thinking_level: level,
                warning: Some(format!(
                    "Model \"{id}\" not found for provider \"{}\". Using custom model id.",
                    target.provider
                )),
                error: None,
            }
        }
    }
}

#[derive(Default)]
pub struct InitialSettings<'a> {
    pub continuing: bool,
    pub default_provider: Option<&'a str>,
    pub default_id: Option<&'a str>,
    pub default_thinking: Option<&'a str>,
    pub model_thinking_levels: IndexMap<String, String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitialModel<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<&'a Model>,
    pub thinking_level: String,
}

pub fn initial_model<'a>(
    settings: &InitialSettings<'_>,
    scoped: &[ScopedModel<'a>],
    all: impl IntoIterator<Item = &'a Model>,
    available: &[&'a Model],
    usable: impl Fn(&str) -> bool,
) -> InitialModel<'a> {
    let level = |m: &Model| {
        settings
            .model_thinking_levels
            .get(&format!("{}/{}", m.provider, m.id))
            .map(String::as_str)
            .or(settings.default_thinking)
            .unwrap_or("medium")
            .to_owned()
    };
    if !settings.continuing
        && let Some(s) = scoped.first()
    {
        return InitialModel {
            model: Some(s.model),
            thinking_level: s.thinking_level.clone().unwrap_or_else(|| level(s.model)),
        };
    }
    if let (Some(p), Some(id)) = (settings.default_provider, settings.default_id)
        && usable(p)
        && let Some(m) = all.into_iter().find(|m| m.provider == p && m.id == id)
    {
        return InitialModel {
            model: Some(m),
            thinking_level: level(m),
        };
    }
    let model = default_models()
        .iter()
        .find_map(|(p, id)| {
            available
                .iter()
                .copied()
                .find(|m| m.provider == *p && m.id == *id)
        })
        .or_else(|| available.first().copied());
    InitialModel {
        model,
        thinking_level: "medium".into(),
    }
}
