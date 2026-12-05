use super::*;

fn model(provider: &str, id: &str) -> Model {
    serde_json::from_value(json!({
        "provider": provider, "id": id, "name": "", "api": "openai-completions",
        "baseUrl": "http://example.invalid", "reasoning": false, "input": ["text"],
        "cost": {"input":0, "output":0, "cacheRead":0, "cacheWrite":0},
        "contextWindow": 100, "maxTokens": 20,
    }))
    .unwrap()
}

#[test]
fn classifies_model_families_and_tiers() {
    for (provider, id, family, tier) in [
        ("openai-codex", "~GPT-6-astra-mini", "openai", Xhigh),
        ("openai", "gpt-5.5", "openai", High),
        ("openai", "gpt-5.5.1", "openai", Medium),
        ("openai", "gpt-5.5-luna-sol", "openai", Low),
        ("openai", "o3", "openai", High),
        ("anthropic", "claude-opus-haiku", "anthropic", High),
        ("anthropic", "claude-fable-opus", "anthropic", Xhigh),
        ("anthropic", "claude-small", "anthropic", Medium),
        ("google-vertex", "gemini-4-flash_lite-pro", "google", Low),
        ("google", "gemini-4-flash-max", "google", High),
        ("deepseek", "deepseek-r1-flash", "deepseek", Low),
        ("deepseek", "deepseek-r1", "deepseek", High),
        ("qwen-token-plan", "qwen3.6-max-mini", "qwen", Low),
        ("qwen-token-plan", "qwen3-120.5b", "qwen", High),
        ("moonshotai-cn", "kimi-k2-preview", "kimi", Low),
        ("kimi-coding", "kimi-k2-kimi-k2.5", "kimi", Medium),
        ("zai-coding-cn", "glm-5.2", "zai", High),
        ("zai", "glm-5.2-turbo", "zai", Medium),
        ("mistral", "codestral-small-large", "mistral", Low),
        ("mistral", "mixtral-large", "mistral", High),
        ("xai", "grok-5-non-reasoning", "xai", Low),
        ("xai", "grok-build", "xai", Medium),
        ("openrouter", "grok-5", "xai", High),
        ("minimax-cn", "minimax-m3-mini", "minimax", High),
        ("minimax", "minimax-m2-pro", "minimax", Medium),
        ("xiaomi-token-plan-ams", "mimo-flash-pro", "xiaomi", Low),
        ("amazon-bedrock", "nova-premier-small", "amazon", High),
        ("nvidia", "nemotron-ultra-nano", "nvidia", Low),
        ("nvidia", "llama-ultra-nano", "meta", Low),
        ("custom", "model-fable-mini", "custom", Low),
        ("custom", "model-32b-120b", "custom", Low),
        ("custom", "model-32b-and-120b", "custom", High),
        ("custom", "model-32.5b", "custom", Medium),
        ("custom", "model-３２b", "custom", Medium),
        ("custom", "org/o3-model", "openai", Medium),
        ("custom", "o3", "custom", Medium),
        ("custom", "model-pro\n", "custom", Medium),
    ] {
        let lower = id.to_lowercase();
        let normalized = normalized_id(&lower);
        assert_eq!(
            model_family(provider, normalized, ""),
            family,
            "{provider}/{id}"
        );
        assert_eq!(strength(family, normalized), tier, "{provider}/{id}");
    }
    assert_eq!(
        model_family("azure", "opaque", "Claude Opus 5"),
        "anthropic"
    );
}

#[test]
fn ranks_by_reference_provider_family_role_version_and_order() {
    for (tier, candidates, preferred, expected) in [
        (
            Low,
            &[
                ("opencode", "claude-haiku-99"),
                ("opencode", "gpt-5-luna"),
                ("openai", "gpt-7-luna"),
            ][..],
            Some(("OPENCODE", "GPT-4-SOL")),
            "gpt-5-luna",
        ),
        (
            Low,
            &[("openai", "gpt-7-luna"), ("opencode", "claude-haiku-4")],
            Some(("OPENCODE", "GPT-4-SOL")),
            "claude-haiku-4",
        ),
        (
            Low,
            &[("opencode", "claude-haiku-99"), ("openai", "gpt-7-nano")],
            Some(("openai-codex", "gpt-4-sol")),
            "gpt-7-nano",
        ),
        (
            Low,
            &[("opencode", "gpt-7-luna"), ("opencode", "gpt-4-nano")],
            Some(("OPENCODE", "GPT-4-NANO")),
            "gpt-4-nano",
        ),
        (
            Low,
            &[("opencode", "gpt-7-mini"), ("opencode", "gpt-4-nano")],
            None,
            "gpt-4-nano",
        ),
        (
            Medium,
            &[
                ("anthropic", "claude-sonnet-5-7"),
                ("anthropic", "claude-sonnet-5.6"),
                ("anthropic", "claude-sonnet-5-12"),
            ],
            None,
            "claude-sonnet-5.6",
        ),
        (
            Medium,
            &[("custom", "model-4-v2"), ("custom", "model-4-u2")],
            None,
            "model-4-v2",
        ),
    ] {
        let models = candidates
            .iter()
            .map(|(provider, id)| model(provider, id))
            .collect::<Vec<_>>();
        let preferred = preferred.map(|(provider, id)| model(provider, id));
        let selected = select_for_tier(tier, models.iter(), preferred.as_ref());
        assert_eq!(selected.map(|model| model.id.as_str()), Some(expected));
    }
}

#[cfg(unix)]
mod runtime {
    use super::*;
    use async_trait::async_trait;
    use felan_extension::Runner;
    use felan_models::ModelRegistry;
    use felan_runtime::{
        Classifier, ClassifierEvaluation, Error, HostAgentRuntime, HostAgentRuntimeOptions,
        LogRecord, LoggerLevel, LoggerOptions, create_logger,
    };
    use std::{
        path::Path,
        sync::{Arc, Mutex},
    };

    struct Probe {
        reply: Option<ClassifierEvaluation>,
        cancelled: bool,
        calls: Arc<Mutex<Vec<(Value, Value)>>>,
    }

    #[async_trait]
    impl Classifier for Probe {
        async fn classify(
            &self,
            state: &Value,
            questions: &ClassifierQuestions,
            signal: Option<&CancellationToken>,
        ) -> felan_runtime::Result<ClassifierEvaluation> {
            self.calls
                .lock()
                .unwrap()
                .push((state.clone(), json!(questions)));
            let signal = signal.expect("tool cancellation token");
            if self.cancelled {
                signal.cancel();
            }
            self.reply.clone().ok_or_else(|| Error::System {
                code: "busy".into(),
                message: "classifier unavailable".into(),
            })
        }
    }

    fn root() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("felan-selection-")
            .tempdir_in("/tmp")
            .unwrap()
    }

    fn context(root: &Path) -> ExtensionContext {
        let config = json!({"providers":{
            "openai":{"api":"openai-completions","baseUrl":"http://example.invalid","models":[{"id":"gpt-9-luna"}]},
            "anthropic":{"api":"openai-completions","baseUrl":"http://example.invalid","apiKey":"test","models":[{"id":"claude-opus-5"},{"id":"claude-haiku-5"}]}
        }});
        std::fs::write(root.join("models.json"), felan_json::to_string(&config)).unwrap();
        let registry = Arc::new(ModelRegistry::load(root));
        assert!(
            registry.diagnostics().is_empty(),
            "{:?}",
            registry.diagnostics()
        );
        assert!(registry.find("openai", "gpt-9-luna").is_some());
        ExtensionContext {
            model: registry.find("anthropic", "claude-opus-5").cloned(),
            model_registry: Some(Arc::new(Runner::new(|_| {}).model_registry(registry))),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn explicit_selectors_and_authenticated_inventory() {
        let root = root();
        let dir = root.path();
        let runtime = HostAgentRuntime::new(dir, HostAgentRuntimeOptions::new(dir, dir)).unwrap();
        let mut ctx = context(dir);
        ctx.model = Some(model("openai", "gpt-9-sol"));
        let signal = CancellationToken::new();
        let mut descriptor =
            json!({"id":"general", "description":"Agent description", "model":"inherit"});
        let mut input = json!({"subagent_type":"general", "prompt":"Read a file", "description":"Lookup", "model":"\u{feff} vendor / family/model \t"});
        assert_eq!(
            select(&runtime, &ctx, &descriptor, &input, &signal)
                .await
                .unwrap(),
            Some(ModelReference {
                provider: "openai".into(),
                id: "gpt-9-sol".into()
            })
        );
        descriptor.as_object_mut().unwrap().remove("model");
        assert_eq!(
            select(&runtime, &ctx, &descriptor, &input, &signal)
                .await
                .unwrap(),
            Some(ModelReference {
                provider: "vendor".into(),
                id: "family/model".into()
            })
        );
        input["model"] = "low".into();
        assert_eq!(
            select(&runtime, &ctx, &descriptor, &input, &signal)
                .await
                .unwrap(),
            Some(ModelReference {
                provider: "anthropic".into(),
                id: "claude-haiku-5".into()
            })
        );
        ctx.model = None;
        for (requested, error) in [
            ("inherit", "parent has no model to inherit"),
            (
                "xhigh",
                "no authenticated model is available for the xhigh tier",
            ),
            ("HIGH", INVALID_SELECTOR),
            (" \u{feff} ", INVALID_SELECTOR),
        ] {
            input["model"] = requested.into();
            assert_eq!(
                select(&runtime, &ctx, &descriptor, &input, &signal)
                    .await
                    .unwrap_err(),
                error
            );
        }
        input.as_object_mut().unwrap().remove("model");
        assert_eq!(
            select(&runtime, &ctx, &descriptor, &input, &signal)
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn classifier_requests_fallbacks_logs_and_cancellation() {
        let root = root();
        let dir = root.path();
        let ctx = context(dir);
        let descriptor = json!({"id":"general", "description":"Agent description"});
        let input =
            json!({"subagent_type":"general", "prompt":"Read a file", "description":"Lookup"});
        for (reply, cancelled_before, cancelled_during, expected, outcomes) in [
            (
                Some(
                    json!({"answers":{"model_tier":{"type":"choice","choice":"low"}},"metadata":{"provider":"test-provider"}}),
                ),
                false,
                false,
                "claude-haiku-5",
                &["classified"][..],
            ),
            (
                Some(json!({"answers":{"model_tier":{"type":"choice","choice":"xhigh"}}})),
                false,
                false,
                "claude-opus-5",
                &["classified", "unavailable_tier"],
            ),
            (
                Some(json!({"answers":{"model_tier":{"type":"bool","probability":1}}})),
                false,
                false,
                "claude-opus-5",
                &["invalid_choice"],
            ),
            (
                Some(json!({"answers":{"model_tier":{"type":"choice","choice":"urgent"}}})),
                false,
                false,
                "claude-opus-5",
                &["invalid_choice"],
            ),
            (None, false, false, "claude-opus-5", &["failed"]),
            (
                Some(json!({"answers":{"model_tier":{"type":"choice","choice":"low"}}})),
                true,
                false,
                "claude-opus-5",
                &[],
            ),
            (None, false, true, "claude-opus-5", &[]),
        ] {
            let calls = Arc::new(Mutex::new(Vec::new()));
            let logs = Arc::new(Mutex::new(Vec::<LogRecord>::new()));
            let mut options = HostAgentRuntimeOptions::new(dir, dir);
            options.classifier = Some(Arc::new(Probe {
                reply: reply.map(|value| serde_json::from_value(value).unwrap()),
                cancelled: cancelled_during,
                calls: calls.clone(),
            }));
            let records = logs.clone();
            options.logger = Some(create_logger(LoggerOptions {
                level: LoggerLevel::Debug,
                destination: Some(Arc::new(move |record| {
                    records.lock().unwrap().push(record);
                    Ok(())
                })),
                ..Default::default()
            }));
            let runtime = HostAgentRuntime::new(dir, options).unwrap();
            let signal = CancellationToken::new();
            if cancelled_before {
                signal.cancel();
            }
            let selected = select(&runtime, &ctx, &descriptor, &input, &signal)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(selected.id, expected);
            let calls = calls.lock().unwrap();
            assert_eq!(calls.len(), if cancelled_before { 0 } else { 1 });
            if let Some((state, questions)) = calls.first() {
                assert_eq!(
                    *state,
                    json!({"subagent_type":"general","prompt":"Read a file","description":"Lookup","agent_description":"Agent description"})
                );
                assert_eq!(questions[QUESTION]["type"], "choice");
                assert_eq!(
                    questions[QUESTION]["criteria"]["xhigh"],
                    "Unusually complex architecture, design, planning, or high-stakes review."
                );
            }
            let logs = logs.lock().unwrap();
            assert_eq!(logs.len(), outcomes.len());
            for (record, outcome) in logs.iter().zip(outcomes) {
                assert_eq!(record.fields["component"], "subagent-model");
                assert_eq!(record.fields["outcome"], *outcome);
                assert_eq!(record.fields["type"], "general");
                assert_eq!(
                    record.level,
                    if *outcome == "classified" {
                        LoggerLevel::Debug
                    } else {
                        LoggerLevel::Warn
                    }
                );
                if *outcome == "classified" && selected.id == "claude-haiku-5" {
                    assert_eq!(record.fields["classifier"]["provider"], "test-provider");
                }
                if *outcome == "failed" {
                    assert_eq!(
                        record.fields["error"],
                        json!({"name":"Error","message":"classifier unavailable","code":"busy"})
                    );
                }
            }
        }
    }
}
