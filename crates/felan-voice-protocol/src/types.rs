use felan_protocol::JsonValue;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SettingsChange<T> {
    #[default]
    Unchanged,
    Clear,
    Set(T),
}
impl<T> SettingsChange<T> {
    pub fn is_unchanged(&self) -> bool {
        matches!(self, Self::Unchanged)
    }
}
impl<T: Serialize> Serialize for SettingsChange<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Set(v) => v.serialize(s),
            _ => s.serialize_none(),
        }
    }
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for SettingsChange<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Option::<T>::deserialize(d)? {
            Some(v) => Self::Set(v),
            None => Self::Clear,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceLanguage {
    #[serde(rename = "ar")]
    Ar,
    #[serde(rename = "bg")]
    Bg,
    #[serde(rename = "zh")]
    Zh,
    #[serde(rename = "nl")]
    Nl,
    #[serde(rename = "en")]
    En,
    #[serde(rename = "fr")]
    Fr,
    #[serde(rename = "de")]
    De,
    #[serde(rename = "hi")]
    Hi,
    #[serde(rename = "it")]
    It,
    #[serde(rename = "ja")]
    Ja,
    #[serde(rename = "ko")]
    Ko,
    #[serde(rename = "pl")]
    Pl,
    #[serde(rename = "pt")]
    Pt,
    #[serde(rename = "ru")]
    Ru,
    #[serde(rename = "es")]
    Es,
    #[serde(rename = "tr")]
    Tr,
    #[serde(rename = "uk")]
    Uk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum VoiceUpdateDelivery {
    #[default]
    #[serde(rename = "immediate")]
    Immediate,
    #[serde(rename = "after-you-speak")]
    AfterYouSpeak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceSessionState {
    #[serde(rename = "idle")]
    Idle,
    #[serde(rename = "working")]
    Working,
    #[serde(rename = "waiting")]
    Waiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceAnnouncementKind {
    #[serde(rename = "finished")]
    Finished,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "question")]
    Question,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceSpeaker {
    #[serde(rename = "user")]
    User,
    #[serde(rename = "felan")]
    Felan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceCaptionSpeaker {
    #[serde(rename = "user")]
    User,
    #[serde(rename = "felan")]
    Felan,
    #[serde(rename = "action")]
    Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceRole {
    #[serde(rename = "user")]
    User,
    #[serde(rename = "assistant")]
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceCallPhase {
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "connecting")]
    Connecting,
    #[serde(rename = "listening")]
    Listening,
    #[serde(rename = "speaking")]
    Speaking,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceMode {
    #[serde(rename = "idle")]
    Idle,
    #[serde(rename = "push-to-talk")]
    PushToTalk,
    #[serde(rename = "call")]
    Call,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceKeyAction {
    #[serde(rename = "down")]
    Down,
    #[serde(rename = "up")]
    Up,
    #[serde(rename = "cancel")]
    Cancel,
    #[serde(rename = "tap")]
    Tap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioPeerState {
    #[serde(rename = "connecting")]
    Connecting,
    #[serde(rename = "connected")]
    Connected,
    #[serde(rename = "disconnected")]
    Disconnected,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "closed")]
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyUnavailableReason {
    #[serde(rename = "permission")]
    Permission,
    #[serde(rename = "unsupported")]
    Unsupported,
    #[serde(rename = "failed")]
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceToolDefinition {
    #[serde(rename = "type")]
    pub type_: VoiceToolType,
    pub name: String,
    pub description: String,
    pub parameters: JsonValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceToolType {
    #[serde(rename = "function")]
    Function,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceSessionSummary {
    pub session: String,
    pub title: String,
    pub state: VoiceSessionState,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceAnnouncement {
    pub id: String,
    pub session: String,
    pub title: String,
    pub kind: VoiceAnnouncementKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceProgress {
    pub id: String,
    pub session: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceFocusContext {
    pub session: String,
    pub title: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub ask: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub answer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceTranscriptLine {
    pub speaker: VoiceSpeaker,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceInitialItem {
    pub role: VoiceRole,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceConnectRequest {
    pub provider: String,
    pub model: String,
    pub offer: String,
    pub instructions: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub voice: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub initial_items: Option<Vec<VoiceInitialItem>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceConnectResult {
    pub answer: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceRouteRequest {
    pub provider: String,
    pub instructions: String,
    pub tools: Vec<VoiceToolDefinition>,
    pub input: Vec<VoiceRouterItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceRouteResult {
    pub output: Vec<VoiceRouterOutput>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceSettings {
    pub provider: String,
    pub model: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub voice: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub language: Option<VoiceLanguage>,
    pub key: String,
    #[serde(default)]
    pub updates: VoiceUpdateDelivery,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceSettingsUpdate {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "SettingsChange::is_unchanged")]
    pub voice: SettingsChange<String>,
    #[serde(default, skip_serializing_if = "SettingsChange::is_unchanged")]
    pub language: SettingsChange<VoiceLanguage>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub updates: Option<VoiceUpdateDelivery>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceModelChoice {
    pub model: String,
    pub label: String,
    pub available: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub reason: Option<String>,
    pub voices: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub default_voice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceLanguageChoice {
    pub id: VoiceLanguage,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceChoices {
    pub models: Vec<VoiceModelChoice>,
    pub languages: Vec<VoiceLanguageChoice>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceConfigValue {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub model: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub voice: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub key: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub updates: Option<VoiceUpdateDelivery>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub language: Option<VoiceLanguage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceCaption {
    pub id: String,
    pub speaker: VoiceCaptionSpeaker,
    pub text: String,
    #[serde(rename = "final")]
    pub final_: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceStatus {
    pub phase: VoiceCallPhase,
    pub mode: VoiceMode,
    pub mic_muted: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub settings: Option<VoiceSettings>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub choices: Option<VoiceChoices>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub focus: Option<String>,
    pub sessions: Vec<VoiceSessionSummary>,
    pub captions: Vec<VoiceCaption>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub notice: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum VoiceRouterItem {
    #[serde(rename = "message")]
    Message { role: VoiceRole, text: String },
    #[serde(rename = "function_call")]
    FunctionCall {
        #[serde(rename = "callId")]
        call_id: String,
        name: String,
        arguments: String,
    },
    #[serde(rename = "function_call_output")]
    FunctionCallOutput {
        #[serde(rename = "callId")]
        call_id: String,
        output: String,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum VoiceRouterOutput {
    #[serde(rename = "message")]
    Message { text: String },
    #[serde(rename = "function_call")]
    FunctionCall {
        #[serde(rename = "callId")]
        call_id: String,
        name: String,
        arguments: String,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum VoiceCommand {
    #[serde(rename = "key")]
    Key { action: VoiceKeyAction },
    #[serde(rename = "call.start")]
    CallStart,
    #[serde(rename = "call.end")]
    CallEnd,
    #[serde(rename = "focus")]
    Focus {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        session: Option<String>,
    },
    #[serde(rename = "window")]
    Window { focused: bool },
    #[serde(rename = "settings")]
    Settings { settings: VoiceSettingsUpdate },
    #[serde(rename = "shutdown")]
    Shutdown,
}
#[derive(Debug, Clone, PartialEq)]
pub enum AudioPeerEvent {
    Data(JsonValue),
    State(AudioPeerState),
    Playback(bool),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyMonitorStatus {
    Available,
    Unavailable {
        reason: KeyUnavailableReason,
        message: String,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyMonitorEvent {
    Key(VoiceKeyAction),
    Status(KeyMonitorStatus),
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioOfferOptions {
    pub input_muted: Option<bool>,
}

pub const PENDING_UPDATES_NOTICE: &str = "Session updates waiting. Start voice to hear them.";
pub fn default_voice_key() -> &'static str {
    default_voice_key_for(std::env::consts::OS)
}
pub fn default_voice_key_for(platform: &str) -> &'static str {
    if platform == "macos" || platform == "darwin" {
        "right-option"
    } else {
        "f8"
    }
}
pub fn configured_voice_key(key: Option<&str>) -> &str {
    configured_voice_key_for(key, std::env::consts::OS)
}
pub fn configured_voice_key_for<'a>(key: Option<&'a str>, platform: &str) -> &'a str {
    key.filter(|k| {
        !k.is_empty() && (*k != "right-option" || default_voice_key_for(platform) == "right-option")
    })
    .unwrap_or_else(|| default_voice_key_for(platform))
}
pub fn voice_key_label(key: &str) -> String {
    if key == "right-option" {
        "right ⌥".into()
    } else {
        key.to_uppercase()
    }
}
pub fn voice_settings_from_config(config: Option<&VoiceConfigValue>) -> Option<VoiceSettings> {
    voice_settings_from_config_for(config, std::env::consts::OS)
}
pub fn voice_settings_from_config_for(
    config: Option<&VoiceConfigValue>,
    platform: &str,
) -> Option<VoiceSettings> {
    let config = config?;
    let (provider, model) = config.model.as_deref()?.split_once('/')?;
    if provider.is_empty() || model.is_empty() {
        return None;
    }
    Some(VoiceSettings {
        provider: provider.into(),
        model: model.into(),
        voice: config.voice.clone().filter(|v| !v.is_empty()),
        language: config.language,
        key: configured_voice_key_for(config.key.as_deref(), platform).into(),
        updates: config.updates.unwrap_or_default(),
    })
}
