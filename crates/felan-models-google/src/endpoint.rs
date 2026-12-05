use crate::{GENERATIVE_AI, GoogleOptions, VERTEX, missing_key};
use felan_models::Model;
use regex::Regex;
use std::sync::LazyLock;
use url::Url;

pub(crate) struct Target {
    pub(crate) vertex: bool,
    pub(crate) key: Option<String>,
    cloud: Option<(String, String)>,
    base: String,
    version: &'static str,
    collection: bool,
}

impl Target {
    pub(crate) fn new(model: &Model, options: &GoogleOptions) -> Result<Self, String> {
        if model.api == GENERATIVE_AI {
            let key = options
                .common
                .api_key
                .as_ref()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| missing_key(model))?;
            let custom = !model.base_url.is_empty();
            return Ok(Self {
                vertex: false,
                key: Some(key.clone()),
                cloud: None,
                collection: false,
                base: if custom {
                    model.base_url.clone()
                } else {
                    "https://generativelanguage.googleapis.com".into()
                },
                version: if custom { "" } else { "v1" },
            });
        }
        if model.api != VERTEX {
            return Err(format!("No API provider registered for api: {}", model.api));
        }
        let key = options
            .common
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "gcp-vertex-credentials" && !placeholder(s));
        let cloud = if key.is_none() {
            let project = setting(options, options.project.as_deref(), "GOOGLE_CLOUD_PROJECT")
                .or_else(|| setting(options, None, "GCLOUD_PROJECT"))
                .ok_or("Vertex AI requires a project ID. Set GOOGLE_CLOUD_PROJECT/GCLOUD_PROJECT or pass project in options.")?;
            let location = setting(options, options.location.as_deref(), "GOOGLE_CLOUD_LOCATION")
                .ok_or("Vertex AI requires a location. Set GOOGLE_CLOUD_LOCATION or pass location in options.")?;
            Some((project, location))
        } else {
            None
        };
        let base = model.base_url.trim();
        let collection = !base.is_empty() && !base.contains("{location}");
        let version = if collection && versioned(base) {
            ""
        } else {
            "v1"
        };
        let base = if collection {
            base.into()
        } else {
            match cloud.as_ref().map(|(_, l)| l.as_str()) {
                None | Some("global") => "https://aiplatform.googleapis.com".into(),
                Some(location @ ("eu" | "us")) => {
                    format!("https://aiplatform.{location}.rep.googleapis.com")
                }
                Some(location) => {
                    if !location
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    {
                        return Err("Invalid Vertex AI location".into());
                    }
                    format!("https://{location}-aiplatform.googleapis.com")
                }
            }
        };
        Ok(Self {
            vertex: true,
            key: key.map(str::to_owned),
            cloud,
            base,
            version,
            collection,
        })
    }

    fn resource_path(&self) -> String {
        let (project, location) = self
            .cloud
            .as_ref()
            .map_or(("undefined", "undefined"), |(p, l)| {
                (p.as_str(), l.as_str())
            });
        format!("projects/{project}/locations/{location}")
    }

    pub(crate) fn cached_content(&self, name: &str) -> String {
        let name = if name.contains('/') {
            name.to_owned()
        } else {
            format!("cachedContents/{name}")
        };
        if self.vertex && name.starts_with("cachedContents/") {
            format!("{}/{}", self.resource_path(), name)
        } else if self.vertex && name.starts_with("locations/") {
            let project = self.cloud.as_ref().map_or("undefined", |(p, _)| p.as_str());
            format!("projects/{project}/{name}")
        } else {
            name
        }
    }

    pub(crate) fn url(&self, id: &str) -> Result<Url, String> {
        if id.is_empty() {
            return Err("model is required and must be a string".into());
        }
        if id.contains("..") || id.contains(['?', '&']) {
            return Err("invalid model parameter".into());
        }
        let mut parts = vec![self.base.strip_suffix('/').unwrap_or(&self.base).to_owned()];
        if !self.version.is_empty() {
            parts.push(self.version.into());
        }
        let model = if self.vertex {
            if ["publishers/", "projects/", "models/"]
                .iter()
                .any(|prefix| id.starts_with(prefix))
            {
                id.into()
            } else if let Some((publisher, tail)) = id.split_once('/') {
                format!(
                    "publishers/{publisher}/models/{}",
                    tail.split('/').next().unwrap_or_default()
                )
            } else {
                format!("publishers/google/models/{id}")
            }
        } else if id.starts_with("models/") || id.starts_with("tunedModels/") {
            id.into()
        } else {
            format!("models/{id}")
        };
        if self.vertex
            && !self.collection
            && self.cloud.is_some()
            && !model.starts_with("projects/")
        {
            parts.push(self.resource_path());
        }
        parts.push(format!("{model}:streamGenerateContent?alt=sse"));
        let mut url = Url::parse(&parts.join("/")).map_err(|_| "Invalid URL")?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("Invalid URL".into());
        }
        if !url.query_pairs().any(|(k, v)| k == "alt" && v == "sse") {
            let pairs: Vec<_> = url
                .query_pairs()
                .filter(|(k, _)| k != "alt")
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            url.query_pairs_mut()
                .clear()
                .extend_pairs(pairs)
                .append_pair("alt", "sse");
        }
        Ok(url)
    }
}

pub(crate) fn setting(
    options: &GoogleOptions,
    explicit: Option<&str>,
    name: &str,
) -> Option<String> {
    explicit
        .filter(|v| !v.is_empty())
        .or_else(|| {
            options
                .common
                .env
                .get(name)
                .map(String::as_str)
                .filter(|v| !v.is_empty())
        })
        .map(str::to_owned)
        .or_else(|| std::env::var(name).ok().filter(|v| !v.is_empty()))
}

fn placeholder(s: &str) -> bool {
    s.strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .is_some_and(|s| !s.is_empty() && !s.contains('>'))
}

fn versioned(base: &str) -> bool {
    static VERSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^v[0-9]+(?:beta[0-9]*)?$").expect("valid version pattern"));
    let url = Url::parse(base).ok();
    url.as_ref()
        .map_or(base, Url::path)
        .split('/')
        .any(|p| VERSION.is_match(p))
}
