use crate::{GoogleOptions, endpoint::setting, now_ms};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use reqwest::Client;
use ring::{rand::SystemRandom, rsa::KeyPair, signature::RSA_PKCS1_SHA256};
use serde_json::{Value, json};
use std::path::PathBuf;
use url::{Host, Url};

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
const NO_ADC: &str = "Could not load the default credentials. Browse to https://cloud.google.com/docs/authentication/getting-started for more information.";

pub(crate) struct Token {
    pub(crate) authorization: String,
    pub(crate) quota_project: Option<String>,
}

fn path(o: &GoogleOptions) -> Result<(PathBuf, bool), String> {
    if let Some(path) = setting(o, None, "GOOGLE_APPLICATION_CREDENTIALS")
        .or_else(|| setting(o, None, "google_application_credentials"))
    {
        return Ok((PathBuf::from(path), true));
    }
    if let Some(config_dir) = setting(o, None, "CLOUDSDK_CONFIG") {
        return Ok((
            PathBuf::from(config_dir).join("application_default_credentials.json"),
            false,
        ));
    }
    let (env, folder) = if cfg!(windows) {
        ("APPDATA", "gcloud")
    } else {
        ("HOME", ".config/gcloud")
    };
    setting(o, None, env)
        .map(|dir| {
            (
                PathBuf::from(dir)
                    .join(folder)
                    .join("application_default_credentials.json"),
                false,
            )
        })
        .ok_or_else(|| NO_ADC.into())
}

pub(crate) async fn token(client: &Client, options: &GoogleOptions) -> Result<Token, String> {
    let (path, explicit) = path(options)?;
    let data = tokio::fs::read_to_string(&path).await.map_err(|_| {
        if explicit {
            "Unable to read Google application credentials file".into()
        } else {
            NO_ADC.to_owned()
        }
    })?;
    let credentials =
        felan_json::parse(&data).map_err(|_| "Invalid Google application credentials JSON")?;
    let endpoint = token_endpoint(options)?;
    let account = credentials["type"].as_str();
    let quota_project = setting(options, None, "GOOGLE_CLOUD_QUOTA_PROJECT")
        .or_else(|| credentials["quota_project_id"].as_str().map(str::to_owned));
    let form = match account {
        Some("authorized_user") => {
            let id = field(&credentials, "client_id")?;
            let secret = field(&credentials, "client_secret")?;
            let refresh = field(&credentials, "refresh_token")?;
            vec![
                ("refresh_token", refresh.into()),
                ("client_id", id.into()),
                ("client_secret", secret.into()),
                ("grant_type", "refresh_token".into()),
            ]
        }
        Some("service_account") | None => vec![
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:jwt-bearer".into(),
            ),
            ("assertion", assertion(&credentials)?),
        ],
        Some(_) => return Err("Unsupported Google application credentials type".into()),
    };
    let response = client
        .post(endpoint)
        .form(&form)
        .send()
        .await
        .map_err(|_| "Google token request failed")?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|_| "Unable to read Google token response")?;
    let body = felan_json::parse(&body).map_err(|_| "Invalid Google token response")?;
    if !status.is_success() {
        return Err(format!(
            "Google token request failed with status {}",
            status.as_u16()
        ));
    }
    let token = body["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Google token response has no access_token")?;
    let kind = if account == Some("authorized_user") {
        body["token_type"].as_str().unwrap_or("Bearer")
    } else {
        "Bearer"
    };
    Ok(Token {
        authorization: format!("{kind} {token}"),
        quota_project,
    })
}

fn token_endpoint(o: &GoogleOptions) -> Result<Url, String> {
    let endpoint = Url::parse(o.adc_token_endpoint.as_deref().unwrap_or(TOKEN_URL))
        .map_err(|_| "Invalid Google token endpoint")?;
    if o.adc_token_endpoint.is_some() {
        let local = match endpoint.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        if !local
            || endpoint.scheme() != "http"
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
        {
            return Err("Google token endpoint override must be a loopback HTTP URL".into());
        }
    }
    Ok(endpoint)
}

fn field<'a>(credentials: &'a Value, name: &str) -> Result<&'a str, String> {
    credentials[name]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("The incoming JSON object does not contain a {name} field"))
}

fn assertion(credentials: &Value) -> Result<String, String> {
    let email = field(credentials, "client_email")?;
    let pem = field(credentials, "private_key")?;
    let key = private_key(pem).ok_or("Invalid Google service account private key")?;
    let seconds = now_ms() / 1000;
    let claims =
        json!({"iss":email,"scope":SCOPE,"aud":TOKEN_URL,"iat":seconds,"exp":seconds + 3600});
    let unsigned = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256"}"#),
        URL_SAFE_NO_PAD.encode(felan_json::to_string(&claims))
    );
    let mut sig = vec![0; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        unsigned.as_bytes(),
        &mut sig,
    )
    .map_err(|_| "Unable to sign Google service account assertion")?;
    Ok(format!("{unsigned}.{}", URL_SAFE_NO_PAD.encode(sig)))
}

/// Reads an RSA private key from PEM, in PKCS#8 or in the older PKCS#1 form.
fn private_key(pem: &str) -> Option<KeyPair> {
    let (label, rest) = pem.split_once("-----BEGIN ")?.1.split_once("-----")?;
    let body = rest.split_once("-----END ")?.0;
    let der = STANDARD
        .decode(body.split_whitespace().collect::<String>())
        .ok()?;
    match label {
        "PRIVATE KEY" => KeyPair::from_pkcs8(&der).ok(),
        "RSA PRIVATE KEY" => KeyPair::from_der(&der).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_override_requires_a_loopback_http_address() {
        let mut options = GoogleOptions::default();
        for invalid in [
            "https://127.0.0.1/token",
            "http://example.invalid/token",
            "http://127.0.0.1@example.invalid/token",
            "http://name@127.0.0.1/token",
        ] {
            options.adc_token_endpoint = Some(invalid.into());
            assert!(token_endpoint(&options).is_err());
        }
        for valid in ["http://127.0.0.1:1234/token", "http://[::1]:1234/token"] {
            options.adc_token_endpoint = Some(valid.into());
            assert_eq!(token_endpoint(&options).unwrap().as_str(), valid);
        }
    }
}
