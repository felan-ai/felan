use super::*;

strings!(VoiceBilling { Plan="plan",Api="api" });
strings!(VoiceRole { User="user",Assistant="assistant" });
strings!(VoiceUpdates { Immediate="immediate",AfterYouSpeak="after-you-speak" });
strings!(VoiceLanguage { Ar="ar",Bg="bg",Zh="zh",Nl="nl",En="en",Fr="fr",De="de",Hi="hi",It="it",Ja="ja",Ko="ko",Pl="pl",Pt="pt",Ru="ru",Es="es",Tr="tr",Uk="uk" });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VoiceLanguageOption {
    pub id: VoiceLanguage,
    pub label: &'static str,
}

pub const VOICE_LANGUAGES: &[VoiceLanguageOption] = &[
    VoiceLanguageOption {
        id: VoiceLanguage::Ar,
        label: "Arabic",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Bg,
        label: "Bulgarian",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Zh,
        label: "Chinese (Mandarin)",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Nl,
        label: "Dutch",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::En,
        label: "English",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Fr,
        label: "French",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::De,
        label: "German",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Hi,
        label: "Hindi",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::It,
        label: "Italian",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Ja,
        label: "Japanese",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Ko,
        label: "Korean",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Pl,
        label: "Polish",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Pt,
        label: "Portuguese",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Ru,
        label: "Russian",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Es,
        label: "Spanish",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Tr,
        label: "Turkish",
    },
    VoiceLanguageOption {
        id: VoiceLanguage::Uk,
        label: "Ukrainian",
    },
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceModel {
    pub provider: String,
    pub id: String,
    pub label: String,
    pub login: String,
    pub billing: VoiceBilling,
    pub available: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
    pub voices: Vec<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_voice: Option<String>,
}

pub type HostVoiceModelsParams = EmptyObject;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostVoiceModelsResult {
    pub models: Vec<VoiceModel>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceTool {
    pub r#type: literal::Function,
    pub name: String,
    pub description: String,
    pub parameters: indexmap::IndexMap<String, crate::JsonValue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceInitialItem {
    pub role: VoiceRole,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostVoiceConnectParams {
    pub provider: String,
    pub model: String,
    pub offer: String,
    pub instructions: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub voice: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub initial_items: Option<Vec<VoiceInitialItem>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostVoiceConnectResult {
    pub answer: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum VoiceRouterItem {
    Message {
        text: String,
        role: VoiceRole,
    },
    FunctionCall {
        call_id: String,
        name: String,
        arguments: String,
    },
    FunctionCallOutput {
        call_id: String,
        output: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostVoiceRouteParams {
    pub provider: String,
    pub instructions: String,
    pub tools: Vec<VoiceTool>,
    pub input: Vec<VoiceRouterItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum VoiceRouterOutputItem {
    Message {
        text: String,
    },
    FunctionCall {
        call_id: String,
        name: String,
        arguments: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostVoiceRouteResult {
    pub output: Vec<VoiceRouterOutputItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoiceConfig {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub voice: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub key: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub updates: Option<VoiceUpdates>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub language: Option<VoiceLanguage>,
}
