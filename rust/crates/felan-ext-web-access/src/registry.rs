use crate::providers::OpenAiAuth;
use felan_extension::providers::SessionModels;
use felan_models::Model;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use std::sync::LazyLock;
use url::Url;

fn official(provider: &str, endpoint: &str) -> bool {
    Url::parse(endpoint).is_ok_and(|u| {
        u.scheme() == "https"
            && u.username().is_empty()
            && u.password().is_none()
            && match provider {
                "openai" => u.host_str() == Some("api.openai.com"),
                "openai-codex" => {
                    u.host_str() == Some("chatgpt.com")
                        && u.port().is_none()
                        && (u.path() == "/backend-api" || u.path().starts_with("/backend-api/"))
                }
                _ => false,
            }
    })
}
pub(super) async fn configured(reg: Option<&SessionModels>) -> bool {
    let Some(reg) = reg else {
        return false;
    };
    for m in reg.get_all() {
        if official(&m.provider, &m.base_url)
            && reg.has_configured_auth(&m.provider).await.unwrap_or(false)
        {
            return true;
        }
    }
    false
}
fn pick<'a>(models: &'a [Model], provider: &str) -> Option<&'a Model> {
    static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
        let prefs = CollatorPreferences::from_locale_strict(&"en-u-kn-true".parse().unwrap())
            .unwrap_or_else(|p| p);
        Collator::try_new(prefs, Default::default()).expect("built-in ICU collation data")
    });
    static SIMPLE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^gpt-[0-9]+(?:\.[0-9]+)?$").unwrap());
    let mut list: Vec<_> = models
        .iter()
        .filter(|m| {
            m.provider == provider
                && official(provider, &m.base_url)
                && !m.id.split('-').any(|s| matches!(s, "pro" | "ultra"))
        })
        .collect();
    list.sort_by(|a, b| COLLATOR.compare(&b.id, &a.id));
    list.iter()
        .copied()
        .find(|m| m.id.contains("terra"))
        .or_else(|| list.iter().copied().find(|m| SIMPLE.is_match(&m.id)))
        .or_else(|| list.first().copied())
}
pub(super) async fn auth(reg: Option<&SessionModels>) -> Option<OpenAiAuth> {
    let reg = reg?;
    let models = reg.get_all();
    for provider in ["openai-codex", "openai"] {
        if let Some(model) = pick(&models, provider)
            && let Ok(auth) = reg
                .get_api_key_and_headers(model, &Default::default())
                .await
            && let Some(api_key) = auth.api_key.filter(|s| !s.is_empty())
        {
            return Some(OpenAiAuth {
                api_key,
                headers: auth.headers.into_iter().collect(),
                model: model.id.clone(),
                codex: provider == "openai-codex",
            });
        }
    }
    None
}
