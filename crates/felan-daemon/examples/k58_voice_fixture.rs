#[cfg(unix)]
mod fixture {
    use async_trait::async_trait;
    use base64::Engine;
    use felan_auth::host::subscription::{Auth, ModelRuntime as AuthRuntime};
    use felan_daemon::{
        Error, Result,
        host_voice::LocalHostVoice,
        lifecycle::{DaemonService, ServiceOptions, sibling_coordinator, start_service},
        provider::{
            CreateContext, Declaration, EnvironmentRequest, HostServices, HostServicesRequest,
            Instance, ProviderFactory, SESSION_RUNTIME, Service, SessionComposition,
            SessionCompositionRequest, SessionEnvironment, SessionRuntimeProvider,
            local_installation,
        },
        server::SessionServer,
        target::{LaunchArgs, TargetKind},
    };
    use felan_extension::providers::ModelRuntime;
    use felan_models::{
        AssistantMessage, AssistantMessageEvent, AssistantMessageEventStream, Context, Model,
        RequestAuth, StreamFn, StreamOptions,
    };
    use serde_json::{Value, json};
    use std::{path::Path, sync::Arc};

    struct Models {
        origin: String,
        catalog: Vec<Model>,
    }

    impl StreamFn for Models {
        fn stream(
            &self,
            model: &Model,
            context: &Context,
            options: StreamOptions,
        ) -> felan_extension::Result<AssistantMessageEventStream> {
            let body = felan_json::to_string(&json!({
                "model": {"id": model.id, "provider": model.provider, "api": model.api},
                "context": context,
                "options": {"reasoning": options.reasoning, "maxTokens": options.max_tokens},
            }));
            let client = felan_tls::http_client_builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| "Could not create the synthetic router HTTP client".to_owned())?;
            let url = format!("{}/router", self.origin);
            let (sender, stream) = AssistantMessageEventStream::channel();
            tokio::spawn(async move {
                let complete = async {
                    let response = client
                        .post(url)
                        .header("content-type", "application/json")
                        .body(body)
                        .send()
                        .await
                        .map_err(|_| "Synthetic router request failed")?
                        .error_for_status()
                        .map_err(|_| "Synthetic router returned an HTTP error")?;
                    let bytes = response
                        .bytes()
                        .await
                        .map_err(|_| "Synthetic router body failed")?;
                    let text = std::str::from_utf8(&bytes)
                        .map_err(|_| "Synthetic router returned invalid UTF-8")?;
                    let value = felan_json::parse(text)
                        .map_err(|_| "Synthetic router returned invalid JSON")?;
                    serde_json::from_value::<AssistantMessage>(value)
                        .map_err(|_| "Synthetic router returned an invalid assistant message")
                };
                tokio::select! {
                    biased;
                    () = options.signal.cancelled() => {},
                    result = complete => match result {
                        Ok(message) => sender.push(AssistantMessageEvent::Done {
                            reason: message.stop_reason,
                            message,
                        }),
                        Err(message) => eprintln!("{message}"),
                    },
                }
            });
            Ok(stream)
        }
    }

    #[async_trait]
    impl ModelRuntime for Models {
        fn models(&self) -> Box<dyn Iterator<Item = &Model> + '_> {
            Box::new(self.catalog.iter())
        }

        fn find(&self, provider: &str, id: &str) -> Option<&Model> {
            self.catalog
                .iter()
                .find(|model| model.provider == provider && model.id == id)
        }

        async fn available_models(
            &self,
            provider: Option<&str>,
        ) -> felan_extension::Result<Vec<&Model>> {
            Ok(self
                .catalog
                .iter()
                .filter(|model| provider.is_none_or(|provider| model.provider == provider))
                .collect())
        }

        async fn resolve_auth(
            &self,
            _: &Model,
            _: &StreamOptions,
        ) -> felan_extension::Result<RequestAuth> {
            Err("Voice must use provider authentication".into())
        }
    }

    #[async_trait]
    impl AuthRuntime for Models {
        fn is_using_subscription(&self, provider: &str) -> bool {
            provider == "openai-codex"
        }

        fn model_base_url(&self, _: &str, _: &str) -> Option<String> {
            None
        }

        async fn auth(&self, provider: &str, _: Option<&str>) -> felan_auth::Result<Option<Auth>> {
            if provider != "openai-codex" {
                return Ok(None);
            }
            let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
                br#"{"https://api.openai.com/auth":{"chatgpt_account_id":"synthetic-k58-account"}}"#,
            );
            Ok(Some(Auth {
                source: "OAuth".into(),
                api_key: Some(format!("header.{payload}.signature")),
                base_url: Some(format!("{}/backend///", self.origin)),
                headers: [
                    ("x-provider".into(), "synthetic".into()),
                    ("Authorization".into(), "stale".into()),
                ]
                .into_iter()
                .collect(),
            }))
        }
    }

    struct Runtime {
        inner: Arc<dyn SessionRuntimeProvider>,
        models: Arc<Models>,
        voice: bool,
    }

    #[async_trait]
    impl SessionRuntimeProvider for Runtime {
        fn create_host_services(&self, request: HostServicesRequest) -> Result<HostServices> {
            let mut services = self.inner.create_host_services(request)?;
            services.voice = self.voice.then(|| {
                Arc::new(LocalHostVoice::new(
                    self.models.clone(),
                    self.models.clone(),
                )) as Arc<dyn felan_daemon::host_voice::HostVoice>
            });
            Ok(services)
        }

        fn create_model_runtime(&self, agent_dir: &Path) -> Result<Arc<dyn ModelRuntime>> {
            self.inner.create_model_runtime(agent_dir)
        }

        fn create_host_model_runtime(&self, _: &Path) -> Result<Arc<dyn ModelRuntime>> {
            Ok(self.models.clone())
        }

        fn resolve_environment(
            &self,
            request: EnvironmentRequest,
        ) -> Result<Arc<SessionEnvironment>> {
            self.inner.resolve_environment(request)
        }

        fn validate_configuration(
            &self,
            environment: &Arc<SessionEnvironment>,
            packages: &[String],
            overrides: &[Value],
        ) -> Result<()> {
            self.inner
                .validate_configuration(environment, packages, overrides)
        }

        fn configuration(&self, packages: &[String]) -> Result<Vec<Value>> {
            self.inner.configuration(packages)
        }

        async fn prepare(&self, request: SessionCompositionRequest) -> Result<SessionComposition> {
            self.inner.prepare(request).await
        }
    }

    struct Factory {
        inner: Arc<dyn ProviderFactory>,
        models: Arc<Models>,
        voice: bool,
    }

    #[async_trait]
    impl ProviderFactory for Factory {
        fn declaration(&self) -> Declaration {
            self.inner.declaration()
        }

        async fn create(&self, context: CreateContext) -> Result<Instance> {
            let mut instance = self.inner.create(context).await?;
            let Some(Service::SessionRuntime(runtime)) =
                instance.implementations.get_mut(SESSION_RUNTIME)
            else {
                return Err(Error::new(
                    "unavailable",
                    "Missing fixture session runtime.",
                ));
            };
            *runtime = Arc::new(Runtime {
                inner: runtime.clone(),
                models: self.models.clone(),
                voice: self.voice,
            });
            Ok(instance)
        }
    }

    pub async fn start(args: LaunchArgs) -> Result<DaemonService> {
        let invalid = || {
            Error::new(
                "invalid_target",
                "The voice fixture requires isolated inputs.",
            )
        };
        let temporary = Path::new("/tmp").canonicalize()?;
        let root = std::env::var_os("FELAN_K58_ROOT").ok_or_else(invalid)?;
        let root = Path::new(&root).canonicalize()?;
        let env_path = |key| -> Result<_> {
            let path = std::env::var_os(key).ok_or_else(invalid)?;
            Ok(Path::new(&path).canonicalize()?)
        };
        if args.target.kind != TargetKind::Isolated
            || root.parent() != Some(temporary.as_path())
            || !root
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("felan-k58-slot7-"))
            || args.target.directory.canonicalize()? != root.join("rt")
            || args.target.store_roots.as_deref()
                != Some(std::slice::from_ref(&args.target.directory))
            || env_path("HOME")? != root.join("home")
            || env_path("FELAN_AGENT_DIR")? != root.join("rt/agent")
            || args
                .host_config
                .as_ref()
                .map(|path| path.canonicalize())
                .transpose()?
                != Some(root.join("rt/agent/host.json"))
            || std::env::var("FELAN_COMPARE_SLOT").as_deref() != Ok("7")
            || std::env::var("FELAN_DEPENDENCY_INSTALLS").as_deref() != Ok("deny")
        {
            return Err(invalid());
        }
        let voice = match std::env::var("FELAN_K58_VOICE").as_deref() {
            Ok("present") => true,
            Ok("absent") => false,
            _ => return Err(invalid()),
        };
        let origin = std::env::var("FELAN_K58_ORIGIN").map_err(|_| invalid())?;
        let url = url::Url::parse(&origin).map_err(|_| invalid())?;
        if url.scheme() != "http"
            || url.host_str() != Some("127.0.0.1")
            || url.port().is_none_or(|port| port == 0)
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || origin != url.origin().ascii_serialization()
        {
            return Err(invalid());
        }
        let mut model = felan_catalog::builtin_catalog()
            .find("anthropic", "claude-opus-5")
            .ok_or_else(|| Error::new("unavailable", "Missing fixture model template."))?
            .clone();
        model.id = "gpt-6.1-sol".into();
        model.provider = "openai-codex".into();
        model.api = "openai-codex-responses".into();
        let models = Arc::new(Models {
            origin,
            catalog: vec![model],
        });
        let (manager, mut factories) =
            local_installation(Vec::<String>::new(), Default::default())?;
        let factory = factories
            .get_mut("@felan-ai/felan/providers/session-runtime")
            .ok_or_else(|| Error::new("unavailable", "Missing fixture runtime factory."))?;
        *factory = Arc::new(Factory {
            inner: factory.clone(),
            models,
            voice,
        });
        let coordinator = sibling_coordinator(&args.target.directory)?;
        start_service(
            args,
            ServiceOptions::new(manager, factories, coordinator),
            Arc::new(SessionServer::new(Arc::new(|_| None))),
        )
        .await
    }
}

#[cfg(unix)]
felan_daemon::daemon_main!(fixture::start);

#[cfg(not(unix))]
fn main() {}
