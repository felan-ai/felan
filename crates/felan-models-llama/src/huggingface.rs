use crate::http::{self, Error, Result, Transport};

use felan_models::CancellationToken;
use indexmap::IndexMap;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::HashSet,
    fmt::Write,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use tokio::time::Instant;
use url::form_urlencoded;

pub const DEFAULT_HUGGING_FACE_URL: &str = "https://huggingface.co";

pub async fn find_hugging_face_token<'a>(
    env: impl Fn(&str) -> Option<&'a str>,
    home: &Path,
) -> Option<String> {
    if let Some(token) = env("HF_TOKEN").map(http::js_trim).filter(|s| !s.is_empty()) {
        return Some(token.into());
    }
    let paths = [
        env("HF_TOKEN_PATH")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
        env("HF_HOME")
            .filter(|s| !s.is_empty())
            .map(|s| Path::new(s).join("token")),
        env("XDG_CACHE_HOME")
            .filter(|s| !s.is_empty())
            .map(|s| Path::new(s).join("huggingface/token")),
        Some(home.join(".cache/huggingface/token")),
    ];
    let mut seen = HashSet::new();
    for path in paths.iter().flatten().filter(|path| seen.insert(*path)) {
        if let Ok(bytes) = tokio::fs::read(path).await {
            let utf8 = String::from_utf8_lossy(&bytes);
            let token = http::js_trim(&utf8);
            if !token.is_empty() {
                return Some(token.into());
            }
        }
    }
    None
}

pub struct HuggingFaceClient<'a> {
    transport: &'a dyn Transport,
    token: Option<String>,
    base_url: String,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct HuggingFaceModel {
    pub id: String,
    pub downloads: f64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Gate {
    Public,
    Auto,
    Manual,
}

impl Serialize for Gate {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Public => serializer.serialize_bool(false),
            Self::Auto => serializer.serialize_str("auto"),
            Self::Manual => serializer.serialize_str("manual"),
        }
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Quantization {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct HuggingFaceDetails {
    pub id: String,
    pub gated: Gate,
    pub quantizations: Vec<Quantization>,
}

impl<'a> HuggingFaceClient<'a> {
    pub fn new(transport: &'a dyn Transport, token: Option<String>, base_url: &str) -> Self {
        Self {
            transport,
            token,
            base_url: base_url.trim_end_matches('/').into(),
        }
    }

    async fn request(&self, path: &str, signal: &CancellationToken) -> Result<Value> {
        let request = http::wire_request(&self.base_url, path, self.token.as_deref(), None)?;
        let deadline = Instant::now() + http::TIMEOUT;
        let response = http::within(signal, Some(deadline), self.transport.fetch(request))
            .await?
            .map_err(|error| error.error)?;
        let payload = http::json_body(response.body, signal, deadline)
            .await
            .unwrap_or(Value::Null);
        if response.status == 429 {
            let delay = response
                .headers
                .get("retry-after")
                .and_then(|s| http::js_number(s))
                .filter(|n| *n != 0.0)
                .or_else(|| {
                    let rule = response.headers.get("ratelimit")?;
                    rule.split(';').find_map(|part| {
                        let value = part.strip_prefix("t=")?;
                        let digits = &value[..value.bytes().take_while(u8::is_ascii_digit).count()];
                        if digits.is_empty() {
                            return None;
                        }
                        http::js_number(digits)
                    })
                });
            let message = delay.filter(|n| *n != 0.0).map_or_else(
                || "Hugging Face rate limit reached".into(),
                |n| {
                    format!(
                        "Hugging Face rate limit reached; retry in {}s",
                        http::js_number_string(n)
                    )
                },
            );
            return Err(Error::message(message));
        }
        if !http::ok(response.status) {
            let message = payload["error"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map_or_else(
                    || format!("Hugging Face returned HTTP {}", response.status),
                    str::to_owned,
                );
            return Err(Error::message(message));
        }
        Ok(payload)
    }

    pub async fn search(
        &self,
        query: &str,
        signal: &CancellationToken,
    ) -> Result<Vec<HuggingFaceModel>> {
        let query = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("search", query),
                ("filter", "gguf"),
                ("sort", "downloads"),
                ("direction", "-1"),
                ("limit", "20"),
            ])
            .finish();
        let payload = self
            .request(&format!("/api/models?{query}"), signal)
            .await?;
        let results = payload
            .as_array()
            .ok_or_else(|| Error::message("Hugging Face returned invalid search results"))?;
        Ok(results
            .iter()
            .filter_map(|row| {
                Some(HuggingFaceModel {
                    id: row["id"].as_str()?.into(),
                    downloads: row["downloads"].as_f64().unwrap_or_default(),
                })
            })
            .collect())
    }

    pub async fn details(
        &self,
        id: &str,
        signal: &CancellationToken,
    ) -> Result<HuggingFaceDetails> {
        let encoded = encode_id(id);
        let payload = self
            .request(&format!("/api/models/{encoded}?blobs=true"), signal)
            .await?;
        if !(payload.is_object() || payload.is_array()) {
            return Err(Error::message(
                "Hugging Face returned invalid model details",
            ));
        }
        let mut sizes = IndexMap::<String, (f64, bool)>::new();
        for file in payload["siblings"].as_array().into_iter().flatten() {
            let Some(name) = file["rfilename"].as_str().and_then(quantization) else {
                continue;
            };
            let (total, complete) = sizes.entry(name).or_insert((0.0, true));
            if let Some(size) = file["size"].as_f64() {
                *total += size;
            } else {
                *complete = false;
            }
        }
        let mut quantizations: Vec<_> = sizes
            .into_iter()
            .map(|(name, (total, complete))| Quantization {
                name,
                size: complete.then_some(total),
            })
            .collect();
        static COLLATOR: LazyLock<icu_collator::CollatorBorrowed<'static>> = LazyLock::new(|| {
            icu_collator::Collator::try_new(Default::default(), Default::default())
                .expect("built-in ICU collation data")
        });
        quantizations.sort_by(|l, r| {
            let size = |v: &Quantization| v.size.unwrap_or(9_007_199_254_740_991.0);
            (r.name == "Q4_K_M")
                .cmp(&(l.name == "Q4_K_M"))
                .then_with(|| {
                    size(l)
                        .partial_cmp(&size(r))
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| COLLATOR.compare(&l.name, &r.name))
                })
        });
        Ok(HuggingFaceDetails {
            id: payload["id"].as_str().unwrap_or(id).into(),
            gated: match payload["gated"].as_str() {
                Some("manual") => Gate::Manual,
                Some("auto") => Gate::Auto,
                _ => Gate::Public,
            },
            quantizations,
        })
    }
}

fn encode_id(id: &str) -> String {
    let mut encoded = String::new();
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.!~*'()".contains(&b) {
            encoded.push(char::from(b));
        } else {
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    encoded
}

fn quantization(file: &str) -> Option<String> {
    static QUANT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[-_.])((?:UD-)?(?:IQ[0-9](?:_[A-Z0-9]+)+|Q[0-9](?:_[A-Z0-9]+)+|BF16|F16|F32|MXFP[0-9](?:_[A-Z0-9]+)*))$").expect("valid quantization pattern")
    });
    static SHARD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"-[0-9]{5}-of-[0-9]{5}$").expect("valid shard pattern"));
    let name = file.rsplit('/').next()?;
    let lower = name.to_lowercase();
    if lower.starts_with("mmproj") || !lower.ends_with(".gguf") {
        return None;
    }
    let stem = name.get(..name.len() - 5)?;
    let stem = SHARD.replace(stem, "");
    Some(QUANT.captures(&stem)?.get(1)?.as_str().to_uppercase())
}
