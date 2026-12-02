use super::*;
use felan_runtime::ClassifierEvaluation;
use tokio::sync::{Notify, watch};

struct Pending {
    ready: watch::Sender<Option<bool>>,
    entered: Notify,
}
#[async_trait]
impl TurnClassification for Pending {
    fn register(&self, c: Arc<dyn ClassificationContribution>) -> Result<()> {
        assert_eq!(c.id(), "subagents");
        Ok(())
    }
    async fn result(
        &self,
        id: &str,
        request: &ClassificationRequest,
        _: &ExtensionContext,
    ) -> Result<Option<ClassifierEvaluation>> {
        assert_eq!(id, "subagents");
        if request.prompt != "Match" || request.image_count != 0 {
            return Ok(None);
        }
        let mut rx = self.ready.subscribe();
        self.entered.notify_one();
        let available = *rx
            .wait_for(|v| v.is_some())
            .await
            .map_err(|e| e.to_string())?;
        Ok(available.filter(|v| *v).map(|_| {
            serde_json::from_value(
                json!({"answers":{"broad_discovery":{"type":"bool","probability":1.0}}}),
            )
            .unwrap()
        }))
    }
}
fn event(prompt: &str, images: usize) -> BeforeAgentStart {
    BeforeAgentStart::new(
        Trigger::User {
            prompt: prompt.into(),
            images: Some(
                (0..images)
                    .map(|_| felan_models::ContentBlock::Image {
                        data: "".into(),
                        mime_type: "image/png".into(),
                    })
                    .collect(),
            ),
        },
        Default::default(),
        Arc::new(|_| Ok(String::new())),
    )
}
#[tokio::test]
async fn shared_decision_pending_or_finished() {
    for available in [true, false] {
        let h = Host::new(&json!({"classified":"throw"}));
        let registry = Arc::new(Pending {
            ready: watch::channel(None).0,
            entered: Notify::new(),
        });
        let mut binding = Binding::new(h.clone(), h.clone());
        binding.agent_dir = "agent".into();
        binding.automation.turn_classification = Some(registry.clone());
        binding.services.set(&SESSIONS_SERVICE, h.clone()).unwrap();
        let mut r = Runner::new(|e| panic!("unexpected hook failure: {e:?}"));
        r.load(&SubagentsExtension, &[], binding).await.unwrap();
        let ctx = h.context();
        for (prompt, images) in [("Other", 0), ("Match", 1)] {
            let mut unmatched = event(prompt, images);
            r.before_agent_start(&mut unmatched, &ctx).await;
            assert!(unmatched.options().sections.is_empty());
        }
        let mut matching = event("Match", 0);
        let probe = matching.clone();
        let result = r.before_agent_start(&mut matching, &ctx);
        let complete = async {
            registry.entered.notified().await;
            assert!(probe.options().sections.is_empty());
            registry.ready.send_replace(Some(available));
        };
        let (messages, ()) = tokio::join!(result, complete);
        assert!(messages.is_empty());
        assert_eq!(
            matching.options().sections.contains_key("subagent_routing"),
            available
        );
        assert!(h.calls.lock().unwrap().is_empty());
    }
}
