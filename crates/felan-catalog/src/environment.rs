use crate::builtin_catalog;
use indexmap::IndexMap;

pub fn find_env_keys<'a>(
    provider: &str,
    env: &'a IndexMap<String, String>,
) -> impl Iterator<Item = &'static str> + 'a {
    builtin_catalog()
        .env_keys(provider)
        .iter()
        .map(String::as_str)
        .filter(|key| env.get(*key).is_some_and(|s| !s.is_empty()))
}

/// `env` is the effective provider environment. The caller checks whether the selected ADC file exists.
pub fn env_api_key(
    provider: &str,
    env: &IndexMap<String, String>,
    adc_exists: bool,
) -> Option<String> {
    if let Some(key) = find_env_keys(provider, env)
        .find(|key| provider != "anthropic" || *key != "ANTHROPIC_AUTH_TOKEN")
    {
        return env.get(key).cloned();
    }
    let has = |key| env.get(key).is_some_and(|s| !s.is_empty());
    let authenticated = match provider {
        "google-vertex" => {
            adc_exists
                && (has("GOOGLE_CLOUD_PROJECT") || has("GCLOUD_PROJECT"))
                && has("GOOGLE_CLOUD_LOCATION")
        }
        "amazon-bedrock" => {
            has("AWS_PROFILE")
                || (has("AWS_ACCESS_KEY_ID") && has("AWS_SECRET_ACCESS_KEY"))
                || [
                    "AWS_BEARER_TOKEN_BEDROCK",
                    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
                    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
                    "AWS_WEB_IDENTITY_TOKEN_FILE",
                ]
                .iter()
                .any(|key| has(*key))
        }
        _ => false,
    };
    authenticated.then(|| "<authenticated>".into())
}
