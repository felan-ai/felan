use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use felan_protocol::{Operation, VOICE_LANGUAGES, VoiceModel};
use felan_tui_dialogs::dialogs::DialogOptions;
use felan_tui_dialogs::keybindings::parse_client_keybindings;
use felan_voice_protocol::{
    PENDING_UPDATES_NOTICE, Subscription, VoiceCallPhase, VoiceCommand, VoiceConfigValue,
    VoiceEngineHandle, VoiceMode, VoiceStatus, default_voice_key, voice_key_label,
    voice_settings_from_config,
};
use felan_voice_runtime::{
    connect_control,
    control::{Launcher, RemoteVoiceEngine},
    endpoint::ControlTarget,
    ensure_engine,
    settings::resolve_voice_settings,
};
use serde_json::json;
use tokio::sync::{Mutex, mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::{
    controller::TuiSessionController,
    interactions::{LocalDialogs, choice},
};

type ConfigRead = watch::Receiver<Option<Option<VoiceConfigValue>>>;

pub struct TerminalVoice {
    controller: Rc<TuiSessionController>,
    target: ControlTarget,
    launcher: Arc<dyn Launcher>,
    request_render: Rc<dyn Fn()>,
    weak: Weak<Self>,
    engine: RefCell<Option<Arc<RemoteVoiceEngine>>>,
    connection: Mutex<()>,
    reading_config: RefCell<Option<ConfigRead>>,
    focused_session: RefCell<Option<String>>,
    subscription: RefCell<Option<Subscription>>,
    status_error: RefCell<Option<String>>,
    segment: RefCell<String>,
    closed: Cell<bool>,
    cancel: CancellationToken,
}

impl TerminalVoice {
    pub fn new(
        controller: Rc<TuiSessionController>,
        target: ControlTarget,
        launcher: Arc<dyn Launcher>,
        request_render: Rc<dyn Fn()>,
    ) -> Rc<Self> {
        let voice = Rc::new_cyclic(|weak| Self {
            controller,
            target,
            launcher,
            request_render,
            weak: weak.clone(),
            engine: RefCell::default(),
            connection: Mutex::new(()),
            reading_config: RefCell::default(),
            focused_session: RefCell::default(),
            subscription: RefCell::default(),
            status_error: RefCell::default(),
            segment: RefCell::default(),
            closed: Cell::new(false),
            cancel: CancellationToken::new(),
        });
        let mut changes = voice.controller.subscribe();
        let weak = Rc::downgrade(&voice);
        let cancel = voice.cancel.clone();
        tokio::task::spawn_local(async move {
            loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    result = changes.changed() => {
                        if result.is_err() { break; }
                        let Some(voice) = weak.upgrade() else { break; };
                        voice.focus_session(false);
                    }
                }
            }
        });
        voice
    }

    pub fn status_text(&self) -> String {
        self.segment.borrow().clone()
    }

    pub async fn submit(&self, dialogs: LocalDialogs, argument: &str) -> bool {
        if argument == "stop" {
            let engine = self.connect(false).await;
            if self.closed.get() {
                return false;
            }
            let Some(engine) = engine.filter(|engine| {
                let status = engine.status();
                status.phase != VoiceCallPhase::Off || status.mode != VoiceMode::Idle
            }) else {
                self.controller.set_notice("No voice call is running.");
                return false;
            };
            engine.dispatch(VoiceCommand::CallEnd);
            return true;
        }
        if !argument.is_empty() && argument != "setup" {
            self.controller.set_notice("Usage: /voice [setup|stop]");
            return false;
        }
        if !self.controller.supports(Operation::HostVoiceModels) {
            self.controller
                .set_notice("This Felan daemon has no voice support. Update Felan.");
            return false;
        }
        if argument == "setup" {
            return self.setup(&dialogs).await;
        }
        let Some(config) = self.read_config().await else {
            return false;
        };
        if self.closed.get() || !self.usable(&config).await {
            return false;
        }
        if self.controller.session_id().is_none() {
            self.controller
                .set_notice("No session is attached. Use /new or /sessions.");
            return false;
        }
        let Some(engine) = self.connect(true).await else {
            return false;
        };
        if self.closed.get() {
            return false;
        }
        self.focus_session(true);
        engine.dispatch(VoiceCommand::CallStart);
        true
    }

    pub async fn close(&self) {
        self.closed.set(true);
        self.cancel.cancel();
        self.subscription.borrow_mut().take();
        self.segment.borrow_mut().clear();
        let engine = self.engine.borrow_mut().take();
        if let Some(engine) = engine {
            let _ = engine.close().await;
        }
    }

    async fn models(&self) -> Option<Vec<VoiceModel>> {
        let response = self
            .controller
            .perform(Operation::HostVoiceModels, json!({}), None)
            .await
            .ok()?;
        serde_json::from_value(response.get("result")?.get("models")?.clone()).ok()
    }

    async fn usable(&self, config: &VoiceConfigValue) -> bool {
        if voice_settings_from_config(Some(config)).is_some() {
            return true;
        }
        let Some(models) = self.models().await else {
            return false;
        };
        if self.closed.get() {
            return false;
        }
        match resolve_voice_settings(Some(config), &models) {
            Ok(_) => true,
            Err(error) => {
                self.controller.set_notice(error.0);
                false
            }
        }
    }

    async fn read_config(&self) -> Option<VoiceConfigValue> {
        let existing = self.reading_config.borrow().clone();
        let mut read = if let Some(read) = existing {
            read
        } else {
            let (send, read) = watch::channel(None);
            *self.reading_config.borrow_mut() = Some(read.clone());
            let controller = self.controller.clone();
            let weak = self.weak.clone();
            tokio::task::spawn_local(async move {
                let config = match controller
                    .perform(Operation::ConfigGet, json!({"scope":"global"}), None)
                    .await
                {
                    Ok(response) => serde_json::from_value(
                        response
                            .pointer("/result/values/voice")
                            .cloned()
                            .unwrap_or(json!({})),
                    )
                    .ok(),
                    Err(_) => None,
                };
                if let Some(voice) = weak.upgrade() {
                    voice.reading_config.borrow_mut().take();
                }
                send.send_replace(Some(config));
            });
            read
        };
        loop {
            if let Some(config) = read.borrow().clone() {
                return config;
            }
            if read.changed().await.is_err() {
                return None;
            }
        }
    }

    async fn connect(&self, ensure: bool) -> Option<Arc<RemoteVoiceEngine>> {
        if self.closed.get() {
            return None;
        }
        let _serial = self.connection.lock().await;
        if self.closed.get() {
            return None;
        }
        if let Some(engine) = self.engine.borrow().clone() {
            return Some(engine);
        }
        let result = if ensure {
            ensure_engine(&self.target, self.launcher.as_ref())
                .await
                .map(Some)
        } else {
            let mut target = self.target.clone();
            target.handshake_timeout = Duration::from_millis(200);
            connect_control(&target).await
        };
        let engine = match result {
            Ok(engine) => engine?,
            Err(error) => {
                self.controller.set_notice(error.0);
                return None;
            }
        };
        if self.closed.get() {
            let _ = engine.close().await;
            return None;
        }
        *self.focused_session.borrow_mut() = self.controller.session_id();
        *self.engine.borrow_mut() = Some(engine.clone());
        let (send, mut receive) = mpsc::unbounded_channel();
        *self.subscription.borrow_mut() = Some(engine.on_status(Arc::new(move |status| {
            let _ = send.send(status);
        })));
        self.update_status(&engine.status());
        let weak = self.weak.clone();
        let connected = engine.clone();
        let cancel = self.cancel.clone();
        tokio::task::spawn_local(async move {
            loop {
                let status = tokio::select! {
                    biased;
                    () = cancel.cancelled() => return,
                    () = connected.lost.cancelled() => None,
                    status = receive.recv() => status,
                };
                let Some(voice) = weak.upgrade() else {
                    return;
                };
                if let Some(status) = status {
                    voice.update_status(&status);
                    continue;
                }
                while let Ok(status) = receive.try_recv() {
                    voice.update_status(&status);
                }
                voice.update_status(&connected.status());
                let current = voice
                    .engine
                    .borrow()
                    .as_ref()
                    .is_some_and(|engine| Arc::ptr_eq(engine, &connected));
                if current {
                    voice.subscription.borrow_mut().take();
                    voice.engine.borrow_mut().take();
                    voice.focused_session.borrow_mut().take();
                    let rendered = !voice.segment.borrow().is_empty();
                    voice.segment.borrow_mut().clear();
                    if rendered {
                        (voice.request_render)();
                    }
                }
                return;
            }
        });
        Some(engine)
    }

    fn update_status(&self, status: &VoiceStatus) {
        let segment = status_segment(status);
        if *self.segment.borrow() != segment {
            *self.segment.borrow_mut() = segment;
            (self.request_render)();
        }
        let previous = self.status_error.replace(status.error.clone());
        if let Some(error) = &status.error
            && previous.as_ref() != Some(error)
        {
            self.controller.set_notice(error);
        }
    }

    fn focus_session(&self, force: bool) {
        let session = self.controller.session_id();
        let engine = self.engine.borrow().clone();
        let Some(engine) = engine else {
            return;
        };
        if !force && *self.focused_session.borrow() == session {
            return;
        }
        *self.focused_session.borrow_mut() = session.clone();
        if session.is_some() {
            engine.dispatch(VoiceCommand::Focus { session });
        }
    }

    async fn setup(&self, dialogs: &LocalDialogs) -> bool {
        match self.setup_result(dialogs).await {
            Ok(result) => result,
            Err(error) => {
                self.controller.set_notice(error.message);
                false
            }
        }
    }

    async fn setup_result(&self, dialogs: &LocalDialogs) -> crate::controller::Result<bool> {
        let Some(models) = self.models().await else {
            return Ok(false);
        };
        if models.is_empty() {
            self.controller.set_notice("No voice models are available.");
            return Ok(false);
        }
        let Some(current) = self.read_config().await else {
            return Ok(false);
        };
        if self.closed.get() {
            return Ok(false);
        }
        let choices: Vec<_> = models
            .iter()
            .map(|model| {
                choice(
                    &model_ref(model),
                    &format!(
                        "{} · {} — {} · {} · {}",
                        model.label,
                        model.id,
                        model.login,
                        if model.available {
                            "signed in"
                        } else {
                            "not signed in"
                        },
                        if model.billing == felan_protocol::VoiceBilling::Plan {
                            "plan usage"
                        } else {
                            "API billing"
                        }
                    ),
                    model.reason.as_deref(),
                )
            })
            .collect();
        let mut selected = current.model.clone();
        let model = loop {
            if self.closed.get() {
                return Ok(false);
            }
            selected = dialogs
                .select(
                    "Voice setup",
                    &choices,
                    initial(selected.as_deref()),
                    &self.cancel,
                )
                .await?;
            let Some(model) = models
                .iter()
                .find(|model| Some(model_ref(model)) == selected)
            else {
                return Ok(false);
            };
            if model.available {
                break model;
            }
            self.controller.set_notice(
                model
                    .reason
                    .as_deref()
                    .unwrap_or("This voice model is unavailable. Check /login."),
            );
        };
        let mut voices = vec![choice("", "Provider default", None)];
        voices.extend(model.voices.iter().map(|voice| choice(voice, voice, None)));
        let Some(voice) = dialogs
            .select(
                "Voice",
                &voices,
                initial(Some(if selected == current.model {
                    current.voice.as_deref().unwrap_or("")
                } else {
                    ""
                })),
                &self.cancel,
            )
            .await?
        else {
            return Ok(false);
        };
        let mut languages = vec![choice("", "Auto (match the language I speak)", None)];
        languages.extend(
            VOICE_LANGUAGES
                .iter()
                .map(|language| choice(language.id.as_str(), language.label, None)),
        );
        let current_language = current
            .language
            .and_then(|language| serde_json::to_value(language).ok())
            .and_then(|value| value.as_str().map(str::to_owned));
        let Some(language) = dialogs
            .select(
                "Language",
                &languages,
                initial(Some(current_language.as_deref().unwrap_or(""))),
                &self.cancel,
            )
            .await?
        else {
            return Ok(false);
        };
        let initial_key = parse_voice_key(current.key.as_deref().unwrap_or(""))
            .unwrap_or_else(|| default_voice_key().into());
        let mut keys = vec!["f8", "f9", "f10", "f12"];
        if cfg!(target_os = "macos") {
            keys.insert(0, "right-option");
        }
        let mut key_choices: Vec<_> = keys
            .iter()
            .map(|key| {
                choice(
                    key,
                    &if *key == "right-option" {
                        "Right Option (⌥)".into()
                    } else {
                        format!(
                            "{}{}",
                            voice_key_label(key),
                            if *key == default_voice_key() {
                                " (default)"
                            } else {
                                ""
                            }
                        )
                    },
                    None,
                )
            })
            .collect();
        key_choices.push(choice("custom", "Custom…", None));
        let mut key = dialogs
            .select(
                "Voice key (felan voice)",
                &key_choices,
                initial(Some(if keys.contains(&initial_key.as_str()) {
                    &initial_key
                } else {
                    "custom"
                })),
                &self.cancel,
            )
            .await?;
        if key.as_deref() == Some("custom") {
            let mut value = if keys.contains(&initial_key.as_str()) {
                String::new()
            } else {
                initial_key
            };
            let mut title = "Voice shortcut (felan voice)";
            loop {
                let Some(input) = dialogs
                    .input(
                        title,
                        &value,
                        DialogOptions {
                            placeholder: Some("Example: ctrl+f8".into()),
                            ..Default::default()
                        },
                        &self.cancel,
                    )
                    .await?
                else {
                    return Ok(false);
                };
                key = parse_voice_key(&input);
                if key.is_some() {
                    break;
                }
                value = input;
                title = "Choose a valid shortcut that is not a typing key, Enter, or Esc.";
            }
        }
        let Some(key) = key.filter(|_| !self.closed.get()) else {
            return Ok(false);
        };
        let updates = dialogs
            .select(
                "Session updates",
                &[
                    choice("immediate", "Speak right away (default)", None),
                    choice("after-you-speak", "Wait until I next speak", None),
                ],
                initial(Some(
                    if current.updates
                        == Some(felan_voice_protocol::VoiceUpdateDelivery::AfterYouSpeak)
                    {
                        "after-you-speak"
                    } else {
                        "immediate"
                    },
                )),
                &self.cancel,
            )
            .await?;
        let Some(updates) =
            updates.filter(|value| value == "immediate" || value == "after-you-speak")
        else {
            return Ok(false);
        };
        if self.closed.get() {
            return Ok(false);
        }
        let language = VOICE_LANGUAGES
            .iter()
            .find(|candidate| candidate.id.as_str() == language)
            .map(|candidate| candidate.id.as_str());
        let voice = (!voice.is_empty()).then_some(voice);
        let changed = current.model != selected
            || current.voice != voice
            || current_language.as_deref() != language;
        let engine = if changed {
            self.connect(false).await
        } else {
            None
        };
        let next_call = engine.is_some_and(|engine| engine.status().mode == VoiceMode::Call);
        if next_call
            && !dialogs
                .confirm(
                    "Save voice settings?",
                    "Changes apply to the next call.",
                    DialogOptions::default(),
                    &self.cancel,
                )
                .await?
        {
            return Ok(false);
        }
        if self.closed.get() {
            return Ok(false);
        }
        let mut config = json!({"model":selected});
        if let Some(voice) = voice {
            config["voice"] = json!(voice);
        }
        if let Some(language) = language {
            config["language"] = json!(language);
        }
        config["key"] = json!(key);
        config["updates"] = json!(updates);
        if self
            .controller
            .perform(
                Operation::ConfigSet,
                json!({"scope":"global","values":{"voice":config}}),
                None,
            )
            .await
            .is_err()
        {
            return Ok(false);
        }
        self.controller.set_notice(if next_call {
            "Voice settings saved for the next call."
        } else {
            "Voice settings saved."
        });
        Ok(true)
    }
}

impl Drop for TerminalVoice {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn model_ref(model: &VoiceModel) -> String {
    format!("{}/{}", model.provider, model.id)
}
fn initial(value: Option<&str>) -> DialogOptions {
    DialogOptions {
        initial_value: value.map(str::to_owned),
        ..Default::default()
    }
}

pub fn status_segment(status: &VoiceStatus) -> String {
    if let Some(notice) = status
        .notice
        .as_deref()
        .filter(|notice| !notice.is_empty() && *notice != PENDING_UPDATES_NOTICE)
    {
        return notice.into();
    }
    let phase = match status.phase {
        VoiceCallPhase::Off => return String::new(),
        VoiceCallPhase::Connecting => "connecting",
        VoiceCallPhase::Listening if status.mode == VoiceMode::PushToTalk => "push to talk",
        VoiceCallPhase::Listening => "listening",
        VoiceCallPhase::Speaking => "speaking",
    };
    format!("voice · {phase}")
}

pub fn parse_voice_key(value: &str) -> Option<String> {
    parse_voice_key_for(value, std::env::consts::OS)
}

pub fn parse_voice_key_for(value: &str, platform: &str) -> Option<String> {
    let key = value.trim().to_lowercase();
    if key == "right-option" {
        return matches!(platform, "macos" | "darwin").then_some(key);
    }
    let typing = key.strip_prefix("shift+").unwrap_or(&key);
    if typing.chars().count() == 1
        || typing == "space"
        || ["enter", "return", "escape", "esc", "ctrl+m", "ctrl+["].contains(&key.as_str())
    {
        return None;
    }
    parse_client_keybindings(&json!({"voice":key}))
        .is_ok()
        .then_some(key)
}
