use super::*;
use async_trait::async_trait;
use felan_extension::ui::{CancelReason, Dialog, DialogAnswer, PresentationChange, UiFormAnswer};
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

type ClientListener = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Fake {
    capable: AtomicBool,
    detach: AtomicBool,
    choices: Mutex<VecDeque<&'static str>>,
    forms: Mutex<Vec<serde_json::Value>>,
    listener: Arc<Mutex<Option<ClientListener>>>,
}

#[async_trait]
impl ContextUi for Fake {
    fn present(&self, _: PresentationChange<'_>) -> Result<(), String> {
        panic!("expected a form")
    }
    fn tools_expanded(&self) -> Result<bool, String> {
        panic!("expected a form")
    }
    fn can_request_form(&self, _: &UiForm, audience: Audience) -> bool {
        assert!(matches!(audience, Audience::Owner));
        self.capable.load(Ordering::Acquire)
    }
    fn subscribe_clients(
        &self,
        listener: Arc<dyn Fn() + Send + Sync>,
    ) -> felan_extension::automation::Release {
        assert!(self.listener.lock().unwrap().replace(listener).is_none());
        let listener = self.listener.clone();
        Box::new(move || {
            assert!(listener.lock().unwrap().take().is_some());
        })
    }
    async fn request_form(
        &self,
        form: UiForm,
        options: RequestOptions,
    ) -> Result<UiRequestResult, String> {
        assert!(matches!(options.audience, Some(Audience::Owner)));
        assert!(self.listener.lock().unwrap().is_some());
        self.forms
            .lock()
            .unwrap()
            .push(json!({"audience":"owner","kind":"form","form":form}));
        let signal = options.signal.unwrap();
        if self.detach.load(Ordering::Acquire) {
            self.capable.store(false, Ordering::Release);
            self.listener.lock().unwrap().as_ref().unwrap()();
        }
        if signal.is_cancelled() {
            return Ok(UiRequestResult::Cancelled {
                reason: CancelReason::Abort,
            });
        }
        let action_id = self.choices.lock().unwrap().pop_front().unwrap();
        let outcome = if matches!(action_id, "deny" | "cancel") {
            "cancel"
        } else {
            "submit"
        };
        let answer: UiFormAnswer = serde_json::from_value(
            json!({"kind":"form","actionId":action_id,"outcome":outcome,"values":{}}),
        )
        .unwrap();
        Ok(UiRequestResult::Answered { answer })
    }
    async fn dialog(&self, _: Dialog, _: RequestOptions) -> Result<Option<DialogAnswer>, String> {
        panic!("expected a form")
    }
}

fn choice(consent: Option<Consent>) -> Option<&'static str> {
    match consent {
        Some(Consent::Once) => Some("once"),
        Some(Consent::Always) => Some("always"),
        None => None,
    }
}

#[tokio::test]
async fn consent_setup_ready_forms_match_reference_and_target_owner() {
    let fake = Arc::new(Fake {
        capable: AtomicBool::new(true),
        choices: Mutex::new(["once", "always", "deny", "open", "continue", "cancel"].into()),
        ..Default::default()
    });
    let ui: Arc<dyn ContextUi> = fake.clone();
    let ui = Some(&ui);
    let origin = "https://example.com";
    let reason = "Read the account report.";
    let signal = CancellationToken::new();
    let answers = json!([
        choice(consent(ui, origin, reason, &signal).await.unwrap()),
        choice(consent(ui, origin, "", &signal).await.unwrap()),
        choice(consent(ui, origin, reason, &signal).await.unwrap()),
        open_setup(ui, &signal).await.unwrap(),
        ready(ui, &signal).await.unwrap(),
        ready(ui, &signal).await.unwrap(),
    ]);
    let source = felan_json::parse(include_str!("../reference.json")).unwrap();
    assert_eq!(answers, source["presentation"]["choices"]);
    let actual = json!(*fake.forms.lock().unwrap());
    let expected = &source["presentation"]["forms"];
    assert_eq!(
        felan_json::to_string(&actual),
        felan_json::to_string(expected)
    );
    assert!(fake.listener.lock().unwrap().is_none());
}

#[tokio::test]
async fn cannot_present_or_loses_owner_and_releases_subscription() {
    let fake = Arc::new(Fake::default());
    let ui: Arc<dyn ContextUi> = fake.clone();
    let signal = CancellationToken::new();
    assert!(
        consent(Some(&ui), "https://example.com", "", &signal)
            .await
            .unwrap()
            .is_none()
    );
    fake.capable.store(true, Ordering::Release);
    fake.detach.store(true, Ordering::Release);
    assert!(
        consent(Some(&ui), "https://example.com", "", &signal)
            .await
            .unwrap()
            .is_none()
    );
    assert!(!signal.is_cancelled());
    assert!(fake.listener.lock().unwrap().is_none());
}
