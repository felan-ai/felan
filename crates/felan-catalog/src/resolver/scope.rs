use super::{
    ReferenceRequest, ReferenceResult, ThinkingSuffix, compare, resolve_reference, split_suffix,
};
use crate::Model;
mod brace;
mod class;

mod glob;

use glob::Glob;
use serde::Serialize;
use std::collections::HashSet;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedModel<'a> {
    pub model: &'a Model,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
}
#[derive(Serialize)]
pub struct ScopeDiagnostic {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub code: &'static str,
    pub message: String,
    pub pattern: String,
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope<'a> {
    pub scoped_models: Vec<ScopedModel<'a>>,
    pub diagnostics: Vec<ScopeDiagnostic>,
}

pub fn resolve_scope<'a, S: AsRef<str>>(
    patterns: &[S],
    models: impl IntoIterator<Item = &'a Model>,
) -> Scope<'a> {
    let mut result = Scope::default();
    let mut seen = HashSet::new();
    let models: Vec<_> = models.into_iter().collect();
    for pattern in patterns {
        let pattern = pattern.as_ref();
        let glob = pattern.contains(['*', '?', '[']);
        let (text, level) = if glob {
            split_suffix(pattern).map_or((pattern, None), |(p, l)| (p, Some(l.to_owned())))
        } else {
            (pattern, None)
        };
        let req = ReferenceRequest {
            text,
            provider: None,
            thinking_suffix: if glob {
                ThinkingSuffix::None
            } else {
                ThinkingSuffix::Lenient
            },
            fuzzy: !glob,
        };
        let mut warn = |code, message| {
            result.diagnostics.push(ScopeDiagnostic {
                kind: "warning",
                code,
                message,
                pattern: pattern.into(),
            })
        };
        let (matches, level, ambiguous) =
            match resolve_reference(&req, models.iter().copied(), |_| true) {
                ReferenceResult::Resolved {
                    model,
                    warning,
                    thinking_level,
                } => {
                    if let Some(w) = warning {
                        warn("invalid-thinking-level", w);
                    }
                    (vec![model], level.or(thinking_level), false)
                }
                ReferenceResult::Ambiguous {
                    candidates,
                    warning,
                    thinking_level,
                    ..
                } => {
                    if let Some(w) = warning {
                        warn("invalid-thinking-level", w);
                    }
                    (candidates, level.or(thinking_level), true)
                }
                ReferenceResult::NotFound { .. } if glob => {
                    let matcher = Glob::new(text);
                    let selected = models
                        .iter()
                        .copied()
                        .filter(|m| {
                            matcher.matches(&format!("{}/{}", m.provider, m.id))
                                || matcher.matches(&m.id)
                        })
                        .collect();
                    (selected, level, false)
                }
                ReferenceResult::NotFound { .. } => (vec![], level, false),
            };
        if matches.is_empty() {
            warn("no-match", format!("No models match pattern \"{pattern}\""));
        }
        if ambiguous {
            let mut providers: Vec<_> = matches.iter().map(|m| m.provider.as_str()).collect();
            providers.sort_by(|a, b| compare(a, b));
            providers.dedup();
            warn(
                "ambiguous",
                format!(
                    "Pattern \"{pattern}\" matches several providers: {}. Use provider/id to choose one.",
                    providers.join(", ")
                ),
            );
        }
        for model in matches {
            if seen.insert((
                &model.provider,
                &model.id,
                model.r#type.as_deref().unwrap_or("chat"),
            )) {
                result.scoped_models.push(ScopedModel {
                    model,
                    thinking_level: level.clone(),
                });
            }
        }
    }
    result
}
