use async_trait::async_trait;
use felan_protocol::{JsonValue, parse_named, wire::parse_operation_result};
use felan_voice_protocol::{
    Cancellation, VoiceBroker, VoiceConnectRequest, VoiceConnectResult, VoiceError, VoiceResult,
    VoiceRouteRequest, VoiceRouteResult,
};
use felan_voice_sessions::SessionIo;
use serde::{Serialize, de::DeserializeOwned};
use std::sync::Arc;

pub struct DaemonVoiceBroker {
    io: Arc<dyn SessionIo>,
}

impl DaemonVoiceBroker {
    pub fn new(io: Arc<dyn SessionIo>) -> Self {
        Self { io }
    }

    async fn request<T: Serialize + Sync, R: DeserializeOwned>(
        &self,
        op: &'static str,
        request: T,
        cancel: Cancellation,
    ) -> VoiceResult<R> {
        if cancel.is_cancelled() {
            return Err(VoiceError(cancel.reason().unwrap().to_string()));
        }
        let params =
            serde_json::to_value(request).map_err(|error| VoiceError(error.to_string()))?;
        let params = parse_named(&format!("OperationSchemas.{op}"), &params)
            .map_err(|error| VoiceError(error.message))?;
        let io = self.io.clone();
        // Aborting the wait does not cancel the daemon request in the original client.
        let pending = tokio::spawn(async move { io.request(op, params, None).await });
        let reply = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(VoiceError(cancel.reason().unwrap().to_string())),
            result = pending => result
                .map_err(|error| VoiceError(error.to_string()))?
                .map_err(|error| VoiceError(error.message))?,
        };
        let result = parse_operation_result(op, accepted(&reply)?)
            .map_err(|error| VoiceError(error.message))?;
        serde_json::from_value(result).map_err(|error| VoiceError(error.to_string()))
    }
}

pub fn create_voice_broker(io: Arc<dyn SessionIo>) -> DaemonVoiceBroker {
    DaemonVoiceBroker::new(io)
}

#[async_trait]
impl VoiceBroker for DaemonVoiceBroker {
    async fn connect(
        &self,
        request: VoiceConnectRequest,
        cancel: Cancellation,
    ) -> VoiceResult<VoiceConnectResult> {
        self.request("host.voice.connect", request, cancel).await
    }

    async fn route(
        &self,
        request: VoiceRouteRequest,
        cancel: Cancellation,
    ) -> VoiceResult<VoiceRouteResult> {
        self.request("host.voice.route", request, cancel).await
    }
}

pub(crate) fn accepted(reply: &JsonValue) -> VoiceResult<&JsonValue> {
    if reply["outcome"] == "accepted" {
        Ok(&reply["result"])
    } else {
        Err(VoiceError(
            reply["error"]["message"]
                .as_str()
                .unwrap_or("Daemon request failed.")
                .into(),
        ))
    }
}
