use async_trait::async_trait;
use felan_daemon::{
    Error, Result,
    provider::{
        CreateContext, Declaration, Instance, ProviderFactory, ProviderHooks, ProviderScope,
        Service, Services,
    },
};
use felan_ext_felan_api::service::{Fetch, FetchRequest, FetchResponse, Options, PlatformService};
use felan_extension::services::{
    FELAN_PLATFORM_SERVICE, FelanPlatform, PlatformRequest, PlatformResponse, ProvidedService,
};
use futures::StreamExt;
use reqwest::{
    Client, StatusCode,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue},
    redirect::Policy,
};
use std::{net::IpAddr, sync::Arc};
use tokio_util::sync::CancellationToken;

pub(crate) const SPEC: &str = "@felan-ai/felan/providers/felan-platform";
pub(crate) const IDENTITY: &str = "felan-daemon-bin/platform/v1";

pub(crate) struct PlatformFactory(Options, Option<Arc<felan_daemon::network::HttpSettings>>);

impl PlatformFactory {
    pub(crate) fn from_environment(env: impl Fn(&str) -> Option<String>) -> Self {
        let value = |name| {
            let raw = env(name)?;
            let s =
                raw.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
            (!s.is_empty()).then(|| s.to_owned())
        };
        Self(
            Options {
                api_key: value("FELAN_API_KEY"),
                base_url: Some(
                    value("FELAN_API_URL").unwrap_or_else(|| "https://app.felan.ai".into()),
                ),
                docs_base_url: Some(
                    value("FELAN_DOCS_URL").unwrap_or_else(|| "https://felan.ai/docs".into()),
                ),
                team_slug: value("FELAN_TEAM_SLUG"),
                ..Options::default()
            },
            None,
        )
    }

    pub(crate) fn with_http(mut self, http: Arc<felan_daemon::network::HttpSettings>) -> Self {
        self.1 = Some(http);
        self
    }
}

#[async_trait]
impl ProviderFactory for PlatformFactory {
    fn declaration(&self) -> Declaration {
        Declaration {
            scope: ProviderScope::Daemon,
            provides: vec![FELAN_PLATFORM_SERVICE.key().to_string()],
            requires: vec![],
            optional: vec![],
            options: None,
        }
    }

    async fn create(&self, context: CreateContext) -> Result<Instance> {
        let mut implementations = Services::new();
        if self.0.api_key.is_some() {
            let builder = felan_tls::http_client_builder().redirect(Policy::none());
            let http = match &self.1 {
                Some(http) => http.configure(builder),
                None => builder.no_proxy(),
            }
            .build()
            .map_err(|_| {
                Error::new(
                    "unavailable",
                    "Felan Platform HTTP client could not be initialized.",
                )
            })?;
            let platform = PlatformService::explicit(self.0.clone(), Some(Arc::new(Http(http))))
                .map_err(|message| Error::new("unavailable", message))?;
            let service = ProvidedService::new(
                &FELAN_PLATFORM_SERVICE,
                Arc::new(BoundPlatform {
                    platform,
                    lifetime: context.signal,
                }),
            );
            implementations.insert(service.key.to_string(), Service::Extension(service));
        }
        Ok(Instance {
            implementations,
            hooks: Box::new(Hooks),
            inline_extensions: vec![],
        })
    }
}

struct Hooks;

#[async_trait]
impl ProviderHooks for Hooks {
    async fn dispose(&self) -> Result<()> {
        Ok(())
    }
}

struct BoundPlatform {
    platform: PlatformService,
    lifetime: CancellationToken,
}

#[async_trait]
impl FelanPlatform for BoundPlatform {
    fn team_slug(&self) -> Option<&str> {
        self.platform.team_slug()
    }

    async fn execute(
        &self,
        request: PlatformRequest,
        signal: Option<&CancellationToken>,
    ) -> felan_extension::Result<PlatformResponse> {
        tokio::select! {
            biased;
            _ = self.lifetime.cancelled() => Err("This operation was aborted".into()),
            response = self.platform.execute(request, signal) => response,
        }
    }
}

struct Http(Client);

#[async_trait]
impl Fetch for Http {
    async fn fetch_without_redirects(
        &self,
        request: FetchRequest,
        _: &CancellationToken,
    ) -> felan_extension::Result<FetchResponse> {
        if request.headers.contains_key("Authorization")
            && request.url.scheme() != "https"
            && !request.url.host_str().is_some_and(|host| {
                host == "localhost"
                    || host
                        .trim_matches(['[', ']'])
                        .parse::<IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
            })
        {
            return Err("Felan API credentials require HTTPS outside loopback.".into());
        }
        let method = reqwest::Method::from_bytes(request.method.as_bytes())
            .map_err(|_| "Invalid HTTP method.")?;
        let mut builder = self.0.request(method, request.url);
        for (name, value) in request.headers {
            let mut value = HeaderValue::try_from(value).map_err(|_| "Invalid HTTP header.")?;
            value.set_sensitive(name.eq_ignore_ascii_case(AUTHORIZATION.as_str()));
            builder = builder.header(name, value);
        }
        if let Some(body) = request.body {
            builder = builder.body(body);
        }
        let response = builder.send().await.map_err(|_| "HTTP request failed.")?;
        let status = response.status();
        if matches!(
            status,
            StatusCode::MOVED_PERMANENTLY
                | StatusCode::FOUND
                | StatusCode::SEE_OTHER
                | StatusCode::TEMPORARY_REDIRECT
                | StatusCode::PERMANENT_REDIRECT
        ) {
            return Err("HTTP redirect rejected.".into());
        }
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = response
            .bytes_stream()
            .map(|chunk| {
                chunk
                    .map(|bytes| bytes.to_vec())
                    .map_err(|_| "HTTP response could not be read.".into())
            })
            .boxed();
        Ok(FetchResponse {
            status: status.as_u16(),
            content_type,
            body,
        })
    }
}

#[cfg(test)]
mod tests;
