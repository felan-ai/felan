use async_trait::async_trait;
use felan_protocol::{HostVoiceModelsResult, JsonValue, VoiceModel, parse_named};
use felan_voice_engine::SettingsStore;
use felan_voice_protocol::{
    SettingsChange, VoiceChoices, VoiceConfigValue, VoiceError, VoiceLanguage, VoiceLanguageChoice,
    VoiceModelChoice, VoiceResult, VoiceSettings, VoiceSettingsUpdate, configured_voice_key_for,
    voice_settings_from_config_for,
};
use felan_voice_sessions::SessionIo;
use serde_json::json;
use std::sync::Arc;

const NO_MODEL: &str = "No voice model is available. Run /login and sign in to OpenAI Codex.";

pub fn resolve_voice_settings(
    config: Option<&VoiceConfigValue>,
    models: &[VoiceModel],
) -> VoiceResult<VoiceSettings> {
    resolve_voice_settings_for(config, models, std::env::consts::OS)
}

pub fn resolve_voice_settings_for(
    config: Option<&VoiceConfigValue>,
    models: &[VoiceModel],
    platform: &str,
) -> VoiceResult<VoiceSettings> {
    if let Some(saved) = voice_settings_from_config_for(config, platform) {
        return Ok(saved);
    }
    let model = models.iter().find(|model| model.available).ok_or_else(|| {
        VoiceError(
            models
                .iter()
                .filter_map(|model| model.reason.as_deref())
                .find(|reason| !reason.is_empty())
                .unwrap_or(NO_MODEL)
                .into(),
        )
    })?;
    Ok(VoiceSettings {
        provider: model.provider.clone(),
        model: model.id.clone(),
        voice: None,
        language: config.and_then(|config| config.language),
        key: configured_voice_key_for(config.and_then(|config| config.key.as_deref()), platform)
            .into(),
        updates: config.and_then(|config| config.updates).unwrap_or_default(),
    })
}

pub fn voice_choices(models: &[VoiceModel]) -> VoiceChoices {
    VoiceChoices {
        models: models
            .iter()
            .map(|model| VoiceModelChoice {
                model: format!("{}/{}", model.provider, model.id),
                label: model.label.clone(),
                available: model.available,
                reason: model.reason.clone().filter(|reason| !reason.is_empty()),
                voices: model.voices.clone(),
                default_voice: model
                    .default_voice
                    .clone()
                    .filter(|voice| !voice.is_empty()),
            })
            .collect(),
        languages: felan_protocol::VOICE_LANGUAGES
            .iter()
            .map(|language| VoiceLanguageChoice {
                id: local_language(language.id),
                label: language.label.into(),
            })
            .collect(),
    }
}

fn local_language(language: felan_protocol::VoiceLanguage) -> VoiceLanguage {
    use felan_protocol::VoiceLanguage as Wire;
    match language {
        Wire::Ar => VoiceLanguage::Ar,
        Wire::Bg => VoiceLanguage::Bg,
        Wire::Zh => VoiceLanguage::Zh,
        Wire::Nl => VoiceLanguage::Nl,
        Wire::En => VoiceLanguage::En,
        Wire::Fr => VoiceLanguage::Fr,
        Wire::De => VoiceLanguage::De,
        Wire::Hi => VoiceLanguage::Hi,
        Wire::It => VoiceLanguage::It,
        Wire::Ja => VoiceLanguage::Ja,
        Wire::Ko => VoiceLanguage::Ko,
        Wire::Pl => VoiceLanguage::Pl,
        Wire::Pt => VoiceLanguage::Pt,
        Wire::Ru => VoiceLanguage::Ru,
        Wire::Es => VoiceLanguage::Es,
        Wire::Tr => VoiceLanguage::Tr,
        Wire::Uk => VoiceLanguage::Uk,
    }
}

pub fn voice_language_label(id: Option<&str>) -> Option<&'static str> {
    let id = id?;
    felan_protocol::VOICE_LANGUAGES
        .iter()
        .find(|language| language.id.as_str() == id)
        .map(|language| language.label)
}

pub fn apply_voice_settings_update(
    config: Option<&VoiceConfigValue>,
    models: &[VoiceModel],
    update: &VoiceSettingsUpdate,
) -> VoiceResult<VoiceConfigValue> {
    let reference = update
        .model
        .as_deref()
        .or_else(|| config.and_then(|config| config.model.as_deref()));
    let model = if let Some(reference) = reference.filter(|reference| !reference.is_empty()) {
        models
            .iter()
            .find(|model| format!("{}/{}", model.provider, model.id) == reference)
    } else {
        models.iter().find(|model| model.available)
    };
    if update.model.is_some() && model.is_none() {
        return Err(VoiceError("Unknown voice model.".into()));
    }
    if update.model.is_some()
        && update.model.as_ref() != config.and_then(|config| config.model.as_ref())
        && let Some(model) = model.filter(|model| !model.available)
    {
        return Err(VoiceError(
            model
                .reason
                .as_deref()
                .unwrap_or("This voice model is unavailable. Check /login.")
                .into(),
        ));
    }
    let mut result = config.cloned().unwrap_or_default();
    let mut voice = match &update.voice {
        SettingsChange::Unchanged => result.voice.take(),
        SettingsChange::Clear => None,
        SettingsChange::Set(voice) => Some(voice.clone()),
    };
    if let Some(candidate) = &voice
        && !model.is_some_and(|model| model.voices.contains(candidate))
    {
        if matches!(&update.voice, SettingsChange::Set(voice) if !voice.is_empty()) {
            return Err(VoiceError("Unknown voice for this model.".into()));
        }
        voice = None;
    }
    result.model = reference.map(str::to_owned);
    result.voice = voice.filter(|voice| !voice.is_empty());
    result.language = match update.language {
        SettingsChange::Unchanged => result.language,
        SettingsChange::Clear => None,
        SettingsChange::Set(language) => Some(language),
    };
    if let Some(updates) = update.updates {
        result.updates = Some(updates);
    }
    Ok(result)
}

pub fn apply_voice_settings_update_value(
    config: Option<&VoiceConfigValue>,
    models: &[VoiceModel],
    update: &JsonValue,
) -> VoiceResult<VoiceConfigValue> {
    let mut fields = update.clone();
    let language = fields
        .as_object_mut()
        .and_then(|fields| fields.remove("language"));
    let updates = fields
        .as_object_mut()
        .and_then(|fields| fields.remove("updates"));
    let voice = fields
        .as_object_mut()
        .and_then(|fields| fields.remove("voice"));
    let mut update: VoiceSettingsUpdate =
        serde_json::from_value(fields).map_err(|error| VoiceError(error.to_string()))?;
    apply_voice_settings_update(config, models, &update)?;
    if let Some(voice) = voice {
        update.voice = if voice.is_null() {
            SettingsChange::Clear
        } else {
            SettingsChange::Set(
                serde_json::from_value(voice)
                    .map_err(|_| VoiceError("Unknown voice for this model.".into()))?,
            )
        };
    }
    let mut result = apply_voice_settings_update(config, models, &update)?;
    if let Some(language) = language {
        result.language = if language.is_null() {
            None
        } else {
            Some(
                serde_json::from_value(language)
                    .map_err(|_| VoiceError("Unknown voice language.".into()))?,
            )
        };
    }
    if let Some(updates) = updates.filter(|updates| !updates.is_null()) {
        result.updates =
            Some(serde_json::from_value(updates).map_err(|error| VoiceError(error.to_string()))?);
    }
    Ok(result)
}

pub struct DaemonSettingsStore {
    io: Arc<dyn SessionIo>,
    platform: String,
}

impl DaemonSettingsStore {
    pub fn new(io: Arc<dyn SessionIo>) -> Self {
        Self::new_for(io, std::env::consts::OS)
    }

    pub fn new_for(io: Arc<dyn SessionIo>, platform: impl Into<String>) -> Self {
        Self {
            io,
            platform: platform.into(),
        }
    }

    pub async fn save_value(&self, update: &JsonValue) -> VoiceResult<()> {
        let config = self.config().await?;
        let voice =
            apply_voice_settings_update_value(config.as_ref(), &self.models().await?, update)?;
        let params = parse_named(
            "OperationSchemas.config.set",
            &json!({"scope":"global","values":{"voice":voice}}),
        )
        .map_err(|error| VoiceError(error.message))?;
        let reply = self
            .io
            .request("config.set", params, None)
            .await
            .map_err(|error| VoiceError(error.message))?;
        crate::broker::accepted(&reply)?;
        Ok(())
    }

    async fn config(&self) -> VoiceResult<Option<VoiceConfigValue>> {
        let reply = self
            .io
            .request("config.get", json!({"scope":"global"}), None)
            .await
            .map_err(|error| VoiceError(error.message))?;
        let result = crate::broker::accepted(&reply)?;
        result["values"]
            .get("voice")
            .map(|voice| {
                let voice = parse_named("VoiceConfigSchema", voice)
                    .map_err(|error| VoiceError(error.message))?;
                serde_json::from_value(voice).map_err(|error| VoiceError(error.to_string()))
            })
            .transpose()
    }

    pub async fn models(&self) -> VoiceResult<Vec<VoiceModel>> {
        let reply = self
            .io
            .request("host.voice.models", json!({}), None)
            .await
            .map_err(|error| VoiceError(error.message))?;
        let result = parse_named("HostVoiceModelsSchema", crate::broker::accepted(&reply)?)
            .map_err(|error| VoiceError(error.message))?;
        let result: HostVoiceModelsResult =
            serde_json::from_value(result).map_err(|error| VoiceError(error.to_string()))?;
        Ok(result.models)
    }
}

#[async_trait]
impl SettingsStore for DaemonSettingsStore {
    async fn load(&self) -> VoiceResult<Option<VoiceSettings>> {
        let config = self.config().await?;
        if let Some(saved) = voice_settings_from_config_for(config.as_ref(), &self.platform) {
            return Ok(Some(saved));
        }
        resolve_voice_settings_for(config.as_ref(), &self.models().await?, &self.platform).map(Some)
    }

    async fn save(&self, update: VoiceSettingsUpdate) -> VoiceResult<()> {
        let update = serde_json::to_value(update).map_err(|error| VoiceError(error.to_string()))?;
        self.save_value(&update).await
    }

    async fn choices(&self) -> VoiceResult<Option<VoiceChoices>> {
        Ok(Some(voice_choices(&self.models().await?)))
    }
}
