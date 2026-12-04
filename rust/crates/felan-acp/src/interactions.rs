use std::sync::{Arc, Mutex};

use felan_client::{
    Error, Result,
    ui::{Choice, GenericUiDriver, present_ui_element, present_ui_form, ui_text},
};
use felan_protocol::wire;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{
    rpc::{Frame, items, text},
    updates::{text_update, tool_content},
};

#[derive(Clone)]
pub(crate) struct Editor {
    out: mpsc::UnboundedSender<Frame>,
    pending: Arc<Mutex<Requests>>,
}

#[derive(Default)]
struct Requests {
    next_id: u64,
    replies: IndexMap<u64, PendingReply>,
}

struct PendingReply {
    send: oneshot::Sender<Value>,
    cancel: CancellationToken,
}

struct Outgoing<'a> {
    editor: &'a Editor,
    id: u64,
}

impl Drop for Outgoing<'_> {
    fn drop(&mut self) {
        let reply = self
            .editor
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replies
            .shift_remove(&self.id);
        if reply.is_some() {
            self.editor.send_cancel(self.id);
        }
    }
}

impl Editor {
    pub(crate) fn new(out: mpsc::UnboundedSender<Frame>) -> Self {
        Self {
            out,
            pending: Arc::default(),
        }
    }

    pub(crate) fn send(&self, frame: Frame) {
        let _ = self.out.send(frame);
    }

    pub(crate) fn update(&self, session: &str, update: Value) {
        self.send(Frame::update(
            "session/update",
            Value::Object(Map::from_iter([
                ("sessionId".into(), session.into()),
                ("update".into(), update),
            ])),
        ));
    }

    pub(crate) fn reply(&self, id: u64, message: Value) {
        let send = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replies
            .shift_remove(&id);
        if let Some(send) = send {
            let _ = send.send.send(message);
        }
    }

    pub(crate) fn cancel_ready(&self) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (id, _) in pending
            .replies
            .extract_if(.., |_, reply| reply.cancel.is_cancelled())
        {
            self.send_cancel(id);
        }
    }

    fn send_cancel(&self, id: u64) {
        self.send(Frame::update("$/cancel_request", json!({"requestId": id})));
    }

    async fn request(
        &self,
        method: &'static str,
        params: Value,
        cancel: &CancellationToken,
    ) -> Option<Value> {
        if cancel.is_cancelled() {
            return None;
        }
        let (send, receive) = oneshot::channel();
        let id = {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let id = pending.next_id;
            pending.next_id += 1;
            pending.replies.insert(
                id,
                PendingReply {
                    send,
                    cancel: cancel.clone(),
                },
            );
            id
        };
        let _pending = Outgoing { editor: self, id };
        self.send(Frame::request(id, method, params));
        tokio::select! {
            biased;
            reply = receive => reply.ok(),
            () = cancel.cancelled() => None,
        }
    }
}

pub(crate) struct Driver {
    pub(crate) editor: Editor,
    pub(crate) session: String,
}

impl Driver {
    async fn elicit(
        &self,
        message: &str,
        schema: Value,
        signal: &CancellationToken,
    ) -> Result<Option<Option<Value>>> {
        let response = self.editor.request("elicitation/create", json!({"mode": "form", "sessionId": self.session, "message": message, "requestedSchema": schema}), signal).await;
        Ok(result(response)?.map(|mut value| {
            if value["action"] == "accept" {
                Some(value["content"].take())
            } else {
                None
            }
        }))
    }

    pub(crate) async fn answer(
        &self,
        interaction: &Value,
        tool_id: Option<&str>,
        forms: bool,
        signal: &CancellationToken,
    ) -> Result<Option<Value>> {
        let request = &interaction["request"];
        let cancelled = || json!({"cancelled": true, "reason": "user"});
        let answer = match text(&request["kind"]) {
            "tool_approval" => {
                let options: Vec<_> = items(&request["options"]).iter().map(|option| {
                    let id = text(&option["id"]);
                    json!({"optionId": id, "name": option["title"], "kind": if id.starts_with("allow") || id.starts_with("approve") { "allow_once" } else { "reject_once" }})
                }).collect();
                let response = self.editor.request("session/request_permission", json!({"sessionId": self.session, "toolCall": {
                    "toolCallId": tool_id, "title": request["toolName"], "kind": "other", "status": "pending", "content": tool_content(text(&request["summary"]))
                }, "options": options}), signal).await;
                match result(response)?.map(|value| value["outcome"].clone()) {
                    Some(outcome) if outcome["outcome"] == "selected" => {
                        Some(json!({"kind": "tool_approval", "optionId": outcome["optionId"]}))
                    }
                    Some(outcome) if outcome["outcome"] == "cancelled" => Some(cancelled()),
                    _ => None,
                }
            }
            "form" if forms => present_ui_form(&request["form"], self, signal)
                .await?
                .or_else(|| (!signal.is_cancelled()).then(cancelled)),
            kind @ ("select" | "confirm" | "dependency" | "input" | "editor") if forms => {
                let (message, property) = match kind {
                    "select" => {
                        let choices: Vec<_> = items(&request["choices"])
                            .iter()
                            .map(|choice| &choice["id"])
                            .collect();
                        (
                            text(&request["title"]).into(),
                            if request["multiple"] == true {
                                json!({"type": "array", "items": {"type": "string", "enum": choices}})
                            } else {
                                json!({"type": "string", "enum": choices})
                            },
                        )
                    }
                    "confirm" | "dependency" => (
                        format!(
                            "{}\n\n{}",
                            text(
                                &request[if kind == "confirm" {
                                    "title"
                                } else {
                                    "dependency"
                                }]
                            ),
                            text(&request["message"])
                        ),
                        json!({"type": "boolean"}),
                    ),
                    _ => {
                        let mut property = json!({"type": "string", "maxLength": 32768});
                        if let Some(initial) = request.get("initialValue") {
                            property["default"] = initial.clone();
                        }
                        if kind == "input" && !text(&request["placeholder"]).is_empty() {
                            property["description"] = request["placeholder"].clone();
                        }
                        (text(&request["title"]).into(), property)
                    }
                };
                match self
                    .elicit(
                        &message,
                        schema(json!({"value": property}), json!(["value"])),
                        signal,
                    )
                    .await?
                {
                    None => None,
                    Some(None) => Some(cancelled()),
                    Some(Some(mut value)) => {
                        let value = value["value"].take();
                        Some(match kind {
                            "select" => {
                                json!({"kind": kind, "choices": if value.is_array() { value } else { json!([value]) }})
                            }
                            "confirm" => json!({"kind": kind, "confirmed": value}),
                            "dependency" => json!({"kind": kind, "approved": value}),
                            _ => json!({"kind": kind, "text": value}),
                        })
                    }
                }
            }
            _ => None,
        };
        if signal.is_cancelled() {
            return Ok(None);
        }
        if let Some(answer) = &answer
            && answer.get("cancelled").is_none()
        {
            wire::validate_interaction_answer(interaction, answer)?;
        }
        Ok(answer)
    }

    pub(crate) async fn presentation(
        &self,
        value: &Value,
        interactive: bool,
        signal: &CancellationToken,
    ) -> Result<Option<Value>> {
        present_ui_element(value, self, signal, interactive, None).await
    }
}

impl GenericUiDriver for Driver {
    async fn choose(
        &self,
        message: &str,
        options: &[Choice],
        cancellation: &CancellationToken,
    ) -> Result<Option<String>> {
        let options_schema: Vec<_> = options
            .iter()
            .map(|option| json!({"const": option.id, "title": option.label}))
            .collect();
        let Some(Some(value)) = self
            .elicit(
                message,
                schema(
                    json!({"choice": {"type": "string", "oneOf": options_schema}}),
                    json!(["choice"]),
                ),
                cancellation,
            )
            .await?
        else {
            return Ok(None);
        };
        let choice = text(&value["choice"]);
        if options.iter().any(|option| option.id == choice) {
            Ok(Some(choice.into()))
        } else {
            Err(Error::new("invalid_request", "Invalid generic UI choice."))
        }
    }

    async fn fields(
        &self,
        message: &str,
        input: &Value,
        cancellation: &CancellationToken,
    ) -> Result<Option<Value>> {
        if items(&input["fields"]).is_empty() {
            return Ok(Some(json!({})));
        }
        Ok(self
            .elicit(message, field_schema(input), cancellation)
            .await?
            .flatten())
    }

    async fn display(&self, message: &str, _: &CancellationToken) -> Result<()> {
        self.editor.update(
            &self.session,
            text_update("agent_message_chunk", &format!("{message}\n")),
        );
        Ok(())
    }
}

fn result(response: Option<Value>) -> Result<Option<Value>> {
    let Some(mut response) = response else {
        return Ok(None);
    };
    if let Some(error) = response.get("error") {
        return Err(Error::new("editor_error", text(&error["message"])));
    }
    Ok(Some(response["result"].take()))
}

fn field_schema(input: &Value) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for field in items(&input["fields"]) {
        let id = text(&field["id"]);
        if field["required"] == true {
            required.push(id);
        }
        let mut property = json!({"title": ui_text(text(&field["label"]))});
        if let Some(default) = input["defaults"].get(id) {
            property["default"] = default.clone();
        }
        let kind = text(&field["kind"]);
        property["type"] = json!(match kind {
            "enum" => "string",
            "multi_select" => "array",
            _ => kind,
        });
        match kind {
            "string" => {
                if let Some(length) = field.get("maxLength") { property["maxLength"] = length.clone(); }
                if !text(&field["placeholder"]).is_empty() { property["description"] = json!(ui_text(text(&field["placeholder"]))); }
            }
            "number" => {
                for name in ["minimum", "maximum"] {
                    if let Some(bound) = field.get(name) { property[name] = bound.clone(); }
                }
            }
            "enum" => property["oneOf"] = json!(items(&field["options"]).iter().map(|option| json!({"const": option["id"], "title": ui_text(text(&option["label"]))})).collect::<Vec<_>>()),
            "multi_select" => {
                property["items"] = json!({"type": "string", "enum": items(&field["options"]).iter().map(|option| &option["id"]).collect::<Vec<_>>()});
                if let Some(max) = field.get("maxSelections") { property["maxItems"] = max.clone(); }
                property["uniqueItems"] = true.into();
            }
            _ => {}
        }
        properties.insert(id.into(), property);
    }
    let mut result = schema(Value::Object(properties), json!(required));
    felan_json::order_keys(&mut result);
    result
}

fn schema(properties: Value, required: Value) -> Value {
    json!({"type": "object", "properties": properties, "required": required})
}
