use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::LazyLock,
};

use indexmap::IndexMap;
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};

use super::LocalToolDisplayMode;
use crate::text::{trim, whitespace};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolActivityStatus {
    Pending,
    Running,
    Completed,
    Error,
}

impl ToolActivityStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectedToolState {
    Running,
    Completed,
    Failed,
    Interrupted,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolActivityCall {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    pub status: ToolActivityStatus,
    pub is_partial: bool,
    pub is_error: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<ToolActivityResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related_command: Option<String>,
    #[serde(skip)]
    revision: u64,
}

impl ToolActivityCall {
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Debug, Serialize)]
pub struct ToolActivityResult {
    pub content: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl ToolActivityResult {
    fn normalize(value: &Value) -> Self {
        Self {
            content: value["content"].as_array().cloned().unwrap_or_default(),
            details: value.get("details").cloned(),
        }
    }

    fn text(text: String) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": text})],
            details: None,
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolActivityGroup {
    pub id: String,
    pub call_ids: Vec<String>,
    pub standalone: bool,
    #[serde(skip)]
    revision: u64,
}

impl ToolActivityGroup {
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolActivityPlacement<'a> {
    pub group_id: &'a str,
    pub anchor: bool,
}

#[derive(Debug)]
enum Segment {
    Assistant { visible: bool, calls: Vec<String> },
    Boundary,
}

pub struct SnapshotLive<'a> {
    pub streaming: Option<&'a Value>,
    pub trailing_messages: &'a [Value],
    pub pending_tool_calls: &'a HashSet<String>,
}

pub struct ToolActivityState {
    mode: LocalToolDisplayMode,
    inspector_hint_enabled: bool,
    cwd: String,
    revision: u64,
    calls: IndexMap<String, ToolActivityCall>,
    exec_commands: HashMap<String, Rc<str>>,
    session_commands: HashMap<String, Rc<str>>,
    related_commands: HashMap<String, Rc<str>>,
    segments: Vec<Segment>,
    groups: Vec<ToolActivityGroup>,
    groups_by_id: HashMap<String, usize>,
    placements: HashMap<String, (usize, bool)>,
    active_assistant: Option<usize>,
    snapshot_tail_start: Option<usize>,
}

impl ToolActivityState {
    pub fn new(mode: LocalToolDisplayMode, inspector_hint_enabled: bool) -> Self {
        Self {
            mode,
            inspector_hint_enabled,
            cwd: String::new(),
            revision: 0,
            calls: IndexMap::new(),
            exec_commands: HashMap::new(),
            session_commands: HashMap::new(),
            related_commands: HashMap::new(),
            segments: Vec::new(),
            groups: Vec::new(),
            groups_by_id: HashMap::new(),
            placements: HashMap::new(),
            active_assistant: None,
            snapshot_tail_start: None,
        }
    }

    pub fn mode(&self) -> LocalToolDisplayMode {
        self.mode
    }
    pub fn inspector_hint_enabled(&self) -> bool {
        self.inspector_hint_enabled
    }
    pub fn cwd(&self) -> &str {
        &self.cwd
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn set_mode(&mut self, mode: LocalToolDisplayMode) {
        if mode == self.mode {
            return;
        }
        self.mode = mode;
        let revision = self.bump();
        for group in &mut self.groups {
            group.revision = revision;
        }
    }

    pub fn calls(&self) -> Vec<&ToolActivityCall> {
        let mut ordered = Vec::with_capacity(self.calls.len());
        let mut seen = HashSet::new();
        for segment in &self.segments {
            if let Segment::Assistant { calls, .. } = segment {
                for id in calls {
                    if seen.insert(id.as_str())
                        && let Some(call) = self.calls.get(id)
                    {
                        ordered.push(call);
                    }
                }
            }
        }
        ordered.extend(
            self.calls
                .iter()
                .filter(|(id, _)| !seen.contains(id.as_str()))
                .map(|(_, call)| call),
        );
        ordered
    }

    pub fn groups(&self) -> &[ToolActivityGroup] {
        &self.groups
    }
    pub fn group(&self, id: &str) -> Option<&ToolActivityGroup> {
        self.groups_by_id.get(id).map(|&index| &self.groups[index])
    }
    pub fn call(&self, id: &str) -> Option<&ToolActivityCall> {
        self.calls.get(id)
    }
    pub fn placement(&self, id: &str) -> Option<ToolActivityPlacement<'_>> {
        self.placements
            .get(id)
            .map(|&(index, anchor)| ToolActivityPlacement {
                group_id: &self.groups[index].id,
                anchor,
            })
    }

    pub fn show_snapshot(
        &mut self,
        messages: &[Value],
        cwd: &str,
        live: Option<SnapshotLive<'_>>,
        now: f64,
    ) {
        self.show_snapshot_iter(messages.iter(), cwd, live, now);
    }

    pub(crate) fn show_snapshot_iter<'a>(
        &mut self,
        messages: impl IntoIterator<Item = &'a Value>,
        cwd: &str,
        live: Option<SnapshotLive<'_>>,
        now: f64,
    ) {
        self.reset(cwd);
        for message in messages {
            self.replay_message(message, now);
        }
        self.finish_snapshot(live, now);
    }

    pub fn rebuild_branch(
        &mut self,
        branch: &[Value],
        context: &[Value],
        cwd: &str,
        live: SnapshotLive<'_>,
        now: f64,
    ) {
        self.reset(cwd);
        self.rebuild_command_links(branch);
        for message in context {
            self.replay_message(message, now);
        }
        self.finish_snapshot(Some(live), now);
        self.snapshot_tail_start = None;
    }

    pub fn extend_snapshot(
        &mut self,
        messages: &[Value],
        live: SnapshotLive<'_>,
        now: f64,
    ) -> bool {
        self.extend_snapshot_iter(messages.iter(), live, now)
    }

    pub(crate) fn extend_snapshot_iter<'a>(
        &mut self,
        messages: impl IntoIterator<Item = &'a Value>,
        live: SnapshotLive<'_>,
        now: f64,
    ) -> bool {
        let Some(start) = self.snapshot_tail_start else {
            return false;
        };
        if let Some(active) = self.active_assistant
            && (active + 1 != self.segments.len()
                || matches!(&self.segments[active], Segment::Assistant { calls, .. } if !calls.is_empty()))
        {
            return false;
        }
        self.segments.truncate(start);
        self.active_assistant = None;
        for call in self.calls.values_mut() {
            if call.status == ToolActivityStatus::Running && call.result.is_none() {
                call.status = ToolActivityStatus::Pending;
            }
        }
        for message in messages {
            self.replay_message(message, now);
        }
        let revision = self.bump();
        for group in &mut self.groups {
            group.revision = revision;
        }
        self.finish_snapshot(Some(live), now);
        true
    }

    pub fn project_tool(&mut self, id: &str, state: ProjectedToolState, output: String) {
        let Some(call) = self.calls.get_mut(id) else {
            return;
        };
        call.status = match state {
            ProjectedToolState::Running => ToolActivityStatus::Running,
            ProjectedToolState::Completed => ToolActivityStatus::Completed,
            ProjectedToolState::Failed | ProjectedToolState::Interrupted => {
                ToolActivityStatus::Error
            }
        };
        call.is_partial = state == ProjectedToolState::Running;
        call.is_error = matches!(
            state,
            ProjectedToolState::Failed | ProjectedToolState::Interrupted
        );
        call.result = Some(ToolActivityResult::text(output));
        self.rebuild_groups();
        self.invalidate_call(id);
    }

    pub fn observe_renderer_call(&mut self, id: &str, name: &str, args: Option<&Value>, now: f64) {
        let new = !self.calls.contains_key(id);
        self.update_call(id, name, args, Some(now), false);
        if new {
            self.add_active_call(id);
            self.rebuild_groups();
        }
        self.invalidate_call(id);
    }

    pub fn apply_event(&mut self, event: &Value, now: f64) {
        let message = &event["message"];
        let role = message["role"].as_str().unwrap_or_default();
        match event["type"].as_str().unwrap_or_default() {
            "message_start" if role == "assistant" => {
                self.active_assistant = Some(self.append_assistant(message));
                self.rebuild_groups();
            }
            "message_start" if role != "toolResult" => {
                self.active_assistant = None;
                self.append_boundary();
                self.rebuild_groups();
            }
            "message_update" | "message_end" if role == "assistant" => {
                self.update_assistant(message);
                if event["type"] == "message_end" {
                    self.mark_assistant_failure(message, now);
                    self.active_assistant = None;
                }
            }
            "message_end" if role == "toolResult" => self.apply_tool_result(message, now),
            "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
                let (Some(id), Some(name)) =
                    (event["toolCallId"].as_str(), event["toolName"].as_str())
                else {
                    return;
                };
                let kind = event["type"].as_str().unwrap_or_default();
                self.ensure_live_call(id, name, event.get("args"), now);
                let call = self.calls.get_mut(id).expect("live tool call");
                if kind == "tool_execution_end" {
                    call.is_error = event["isError"] == true;
                    call.status = if call.is_error {
                        ToolActivityStatus::Error
                    } else {
                        ToolActivityStatus::Completed
                    };
                    call.is_partial = false;
                    call.completed_at = Some(now);
                    call.result = Some(ToolActivityResult::normalize(&event["result"]));
                    self.remember_session_command(id);
                    self.rebuild_groups();
                } else {
                    call.status = ToolActivityStatus::Running;
                    call.started_at.get_or_insert(now);
                    call.is_partial = true;
                    if kind == "tool_execution_update" {
                        call.is_error = false;
                        call.result = Some(ToolActivityResult::normalize(&event["partialResult"]));
                        self.remember_session_command(id);
                    }
                }
                self.invalidate_call(id);
            }
            "entry_appended" if event["entry"]["type"] == "custom" => {
                self.append_boundary();
                self.rebuild_groups();
            }
            "agent_end" | "auto_retry_start" => {
                self.active_assistant = None;
                self.append_boundary();
                self.rebuild_groups();
            }
            _ => (),
        }
    }

    fn reset(&mut self, cwd: &str) {
        self.cwd.clear();
        self.cwd.push_str(cwd);
        self.calls.clear();
        self.exec_commands.clear();
        self.session_commands.clear();
        self.related_commands.clear();
        self.segments.clear();
        self.groups.clear();
        self.groups_by_id.clear();
        self.placements.clear();
        self.active_assistant = None;
        self.snapshot_tail_start = None;
    }

    fn finish_snapshot(&mut self, live: Option<SnapshotLive<'_>>, now: f64) {
        self.snapshot_tail_start = Some(self.segments.len());
        if let Some(live) = &live {
            for message in live.trailing_messages {
                self.replay_message(message, now);
            }
            if let Some(stream) = live
                .streaming
                .filter(|message| message["role"] == "assistant")
            {
                self.active_assistant = Some(self.append_assistant(stream));
            }
        }
        for call in self
            .calls
            .values_mut()
            .filter(|call| call.status == ToolActivityStatus::Pending)
        {
            match &live {
                Some(live) if live.pending_tool_calls.contains(&call.id) => {
                    call.status = ToolActivityStatus::Running
                }
                Some(_) => (),
                None => fail(
                    call,
                    "No retained tool result.",
                    call.started_at.unwrap_or(now),
                ),
            }
        }
        self.rebuild_groups();
    }

    fn replay_message(&mut self, message: &Value, now: f64) {
        match message["role"].as_str().unwrap_or_default() {
            "assistant" => {
                self.append_assistant(message);
                self.mark_assistant_failure(message, now);
            }
            "toolResult" => self.apply_tool_result(message, now),
            _ => self.append_boundary(),
        }
    }

    fn append_assistant(&mut self, message: &Value) -> usize {
        let timestamp = timestamp(&message["timestamp"]);
        let mut ids = Vec::new();
        for (id, name, args) in calls_in(message) {
            self.update_call(id, name, args, timestamp, false);
            ids.push(id.into());
        }
        let index = self.segments.len();
        self.segments.push(Segment::Assistant {
            visible: visible(message),
            calls: ids,
        });
        index
    }

    fn add_active_call(&mut self, id: &str) {
        let segment = self.active_assistant.unwrap_or_else(|| {
            let index = self.segments.len();
            self.segments.push(Segment::Assistant {
                visible: false,
                calls: Vec::new(),
            });
            self.active_assistant = Some(index);
            index
        });
        if let Segment::Assistant { calls, .. } = &mut self.segments[segment]
            && !calls.iter().any(|value| value == id)
        {
            calls.push(id.into());
        }
    }

    fn append_boundary(&mut self) {
        if !matches!(self.segments.last(), Some(Segment::Boundary)) {
            self.segments.push(Segment::Boundary);
        }
    }

    fn update_assistant(&mut self, message: &Value) {
        let index = self
            .active_assistant
            .unwrap_or_else(|| self.append_assistant(message));
        let timestamp = timestamp(&message["timestamp"]);
        for (id, name, args) in calls_in(message) {
            self.update_call(id, name, args, timestamp, false);
            self.invalidate_call(id);
        }
        let Segment::Assistant {
            visible: previous,
            calls,
        } = &mut self.segments[index]
        else {
            return;
        };
        let next_visible = visible(message);
        let same = calls
            .iter()
            .map(String::as_str)
            .eq(calls_in(message).map(|(id, _, _)| id));
        if *previous == next_visible && same {
            return;
        }
        *previous = next_visible;
        if !same {
            *calls = calls_in(message).map(|(id, _, _)| id.into()).collect();
        }
        self.rebuild_groups();
    }

    fn mark_assistant_failure(&mut self, message: &Value, now: f64) {
        let error = match message["stopReason"].as_str() {
            Some("aborted") => "Interrupted",
            Some("error") => message["errorMessage"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Error"),
            _ => return,
        };
        let at = timestamp(&message["timestamp"]).unwrap_or(now);
        for (id, _, _) in calls_in(message) {
            if let Some(call) = self.calls.get_mut(id)
                && call.result.is_none()
            {
                fail(call, error, at);
                self.invalidate_call(id);
            }
        }
    }

    fn apply_tool_result(&mut self, message: &Value, now: f64) {
        let (Some(id), Some(name)) = (message["toolCallId"].as_str(), message["toolName"].as_str())
        else {
            return;
        };
        let at = timestamp(&message["timestamp"]);
        let call = self.ensure_call(id, name, None, at);
        call.name.clone_into_if_changed(name);
        call.is_error = message["isError"] == true;
        call.status = if call.is_error {
            ToolActivityStatus::Error
        } else {
            ToolActivityStatus::Completed
        };
        call.is_partial = false;
        call.completed_at = Some(at.unwrap_or(now));
        call.result = Some(ToolActivityResult::normalize(message));
        self.remember_session_command(id);
        self.invalidate_call(id);
    }

    fn ensure_call(
        &mut self,
        id: &str,
        name: &str,
        args: Option<&Value>,
        timestamp: Option<f64>,
    ) -> &mut ToolActivityCall {
        let index = if let Some(index) = self.calls.get_index_of(id) {
            index
        } else {
            self.calls
                .insert_full(
                    id.into(),
                    ToolActivityCall {
                        id: id.into(),
                        name: name.into(),
                        args: args.cloned(),
                        status: ToolActivityStatus::Pending,
                        is_partial: true,
                        is_error: false,
                        started_at: timestamp,
                        completed_at: None,
                        result: None,
                        related_command: None,
                        revision: self.revision,
                    },
                )
                .0
        };
        self.calls
            .get_index_mut(index)
            .expect("retained tool call")
            .1
    }

    fn update_call(
        &mut self,
        id: &str,
        name: &str,
        args: Option<&Value>,
        stamp: Option<f64>,
        keep_args: bool,
    ) {
        let call = self.ensure_call(id, name, args, stamp);
        call.name.clone_into_if_changed(name);
        if (!keep_args || args.is_some()) && call.args.as_ref() != args {
            call.args = args.cloned();
        }
        self.link_command(id);
    }

    fn ensure_live_call(&mut self, id: &str, name: &str, args: Option<&Value>, now: f64) {
        self.update_call(id, name, args, Some(now), true);
        if !self.placements.contains_key(id) {
            self.add_active_call(id);
            self.rebuild_groups();
        }
    }

    fn rebuild_command_links(&mut self, branch: &[Value]) {
        for message in branch {
            if message["role"] == "assistant" {
                for (id, name, args) in calls_in(message) {
                    let name = name.to_lowercase();
                    let args = args.unwrap_or(&Value::Null);
                    if is_command_start(&name) {
                        if let Some(command) = command_from_args(args) {
                            self.exec_commands.insert(id.into(), command.into());
                        }
                    } else if (is_write_stdin(&name) || is_background_tool(&name))
                        && let Some(command) = session_key_from_args(args, &name)
                            .and_then(|key| self.session_commands.get(&key))
                    {
                        self.related_commands.insert(id.into(), command.clone());
                    }
                }
            } else if message["role"] == "toolResult" {
                let name = message["toolName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase();
                let result = ToolActivityResult::normalize(message);
                remember_background_metadata(&mut self.session_commands, &name, &result);
                if is_command_start(&name) {
                    let command = message["toolCallId"]
                        .as_str()
                        .and_then(|id| self.exec_commands.get(id).cloned())
                        .or_else(|| {
                            result
                                .details
                                .as_ref()
                                .and_then(command_from_args)
                                .map(Rc::from)
                        });
                    if let (Some(command), Some(key)) =
                        (command, session_key_from_result(&result, &name))
                    {
                        self.session_commands.insert(key, command);
                    }
                }
            }
        }
    }

    fn link_command(&mut self, id: &str) {
        let call = self.calls.get_mut(id).expect("retained tool call");
        let name = call.name.to_lowercase();
        let args = call.args.as_ref().unwrap_or(&Value::Null);
        if is_command_start(&name) {
            if let Some(command) = command_from_args(args)
                && !self
                    .exec_commands
                    .get(id)
                    .is_some_and(|value| value.as_ref() == command)
            {
                self.exec_commands.insert(id.into(), command.into());
            }
            self.remember_session_command(id);
        } else if is_write_stdin(&name) || is_background_tool(&name) {
            let command = self.related_commands.get(id).or_else(|| {
                session_key_from_args(args, &name).and_then(|key| self.session_commands.get(&key))
            });
            if let Some(command) = command {
                if call.related_command.as_deref() != Some(command) {
                    call.related_command = Some(command.to_string());
                }
                if !self.related_commands.contains_key(id) {
                    self.related_commands.insert(id.into(), command.clone());
                }
            } else {
                call.related_command = None;
            }
        }
    }

    fn remember_session_command(&mut self, id: &str) {
        let call = &self.calls[id];
        let Some(result) = &call.result else {
            return;
        };
        let name = call.name.to_lowercase();
        if is_background_tool(&name) {
            remember_background_metadata(&mut self.session_commands, &name, result);
            self.link_command(id);
        } else if is_command_start(&name)
            && let Some(key) = session_key_from_result(result, &name)
        {
            let command = call
                .args
                .as_ref()
                .and_then(command_from_args)
                .map(Rc::from)
                .or_else(|| self.exec_commands.get(id).cloned())
                .or_else(|| {
                    result
                        .details
                        .as_ref()
                        .and_then(command_from_args)
                        .map(Rc::from)
                });
            if let Some(command) = command {
                self.session_commands.insert(key, command);
            }
        }
    }

    fn rebuild_groups(&mut self) {
        let revision = self.bump();
        let mut groups = Vec::new();
        let mut pending = Vec::new();
        let mut pending_set = HashSet::new();
        let flush = |pending: &mut Vec<String>,
                     pending_set: &mut HashSet<&str>,
                     standalone,
                     groups: &mut Vec<ToolActivityGroup>| {
            if let Some(id) = pending.first() {
                let id = id.clone();
                let call_ids = std::mem::take(pending);
                let revision = self
                    .group(&id)
                    .filter(|previous| previous.call_ids == call_ids)
                    .map_or(revision, |group| group.revision);
                groups.push(ToolActivityGroup {
                    id,
                    call_ids,
                    standalone,
                    revision,
                });
            }
            pending_set.clear();
        };
        for entry in &self.segments {
            let Segment::Assistant { visible, calls } = entry else {
                flush(&mut pending, &mut pending_set, false, &mut groups);
                continue;
            };
            if *visible {
                flush(&mut pending, &mut pending_set, false, &mut groups);
            }
            for id in calls {
                let Some(call) = self.calls.get(id) else {
                    continue;
                };
                if is_standalone(call) {
                    flush(&mut pending, &mut pending_set, false, &mut groups);
                    pending.push(id.clone());
                    flush(&mut pending, &mut pending_set, true, &mut groups);
                } else if pending_set.insert(id) {
                    pending.push(id.clone());
                }
            }
        }
        flush(&mut pending, &mut pending_set, false, &mut groups);
        self.groups = groups;
        self.groups_by_id.clear();
        self.placements.clear();
        for (index, group) in self.groups.iter().enumerate() {
            self.groups_by_id.insert(group.id.clone(), index);
            for (position, id) in group.call_ids.iter().enumerate() {
                self.placements.insert(id.clone(), (index, position == 0));
            }
        }
    }

    fn bump(&mut self) -> u64 {
        self.revision = self.revision.wrapping_add(1);
        self.revision
    }

    fn invalidate_call(&mut self, id: &str) {
        let revision = self.bump();
        if let Some(call) = self.calls.get_mut(id) {
            call.revision = revision;
        }
        if let Some(&(index, _)) = self.placements.get(id) {
            self.groups[index].revision = revision;
        }
    }
}

trait UpdateString {
    fn clone_into_if_changed(&mut self, value: &str);
}
impl UpdateString for String {
    fn clone_into_if_changed(&mut self, value: &str) {
        if *self != value {
            value.clone_into(self);
        }
    }
}

fn calls_in(message: &Value) -> impl Iterator<Item = (&str, &str, Option<&Value>)> {
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| {
            (part["type"] == "toolCall").then(|| {
                Some((
                    part["id"].as_str()?,
                    part["name"].as_str()?,
                    part.get("arguments"),
                ))
            })?
        })
}

fn visible(message: &Value) -> bool {
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|part| match part["type"].as_str() {
            Some("text") => part["text"].as_str().is_some_and(|s| !trim(s).is_empty()),
            Some("thinking") => part["thinking"]
                .as_str()
                .is_some_and(|s| !trim(s).is_empty()),
            _ => false,
        })
}

fn fail(call: &mut ToolActivityCall, error: &str, at: f64) {
    call.status = ToolActivityStatus::Error;
    call.is_error = true;
    call.is_partial = false;
    call.completed_at = Some(at);
    call.result = Some(ToolActivityResult::text(error.into()));
}

pub(super) fn is_command_start(name: &str) -> bool {
    name == "bash" || name.contains("exec_command")
}
pub(super) fn is_write_stdin(name: &str) -> bool {
    name.contains("write_stdin")
}
pub(super) fn is_background_tool(name: &str) -> bool {
    matches!(
        name,
        "list_background_bash"
            | "read_background_bash"
            | "wait_background_bash"
            | "stop_background_bash"
            | "write_background_bash"
    )
}

fn command_from_args(args: &Value) -> Option<&str> {
    ["cmd", "command"]
        .into_iter()
        .find_map(|key| args[key].as_str().map(trim).filter(|s| !s.is_empty()))
}

fn session_key_from_args(args: &Value, name: &str) -> Option<String> {
    if is_background_tool(name) {
        background_process_key(&args["id"])
    } else {
        session_key(&args["session_id"])
    }
}

fn background_process_key(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(trim)
        .filter(|s| !s.is_empty())
        .map(|id| format!("background:{id}"))
}

fn session_key(value: &Value) -> Option<String> {
    if let Some(n) = value
        .as_f64()
        .filter(|n| n.trunc() == *n && (0.0..=9_007_199_254_740_991.0).contains(n))
    {
        return Some((n as u64).to_string());
    }
    value
        .as_str()
        .map(trim)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_owned)
}

fn session_key_from_result(result: &ToolActivityResult, name: &str) -> Option<String> {
    let details = result.details.as_ref().unwrap_or(&Value::Null);
    if name == "bash" {
        return background_process_key(&details["id"]);
    }
    if let Some(id) = session_key(&details["session_id"]) {
        return Some(id);
    }
    static ABORTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)\bexec_command aborted; process continues as session ([0-9]+)\b")
            .expect("valid session ID pattern")
    });
    for part in &result.content {
        if part["type"] != "text" {
            continue;
        }
        let Some(text) = part["text"].as_str() else {
            continue;
        };
        let metadata = text
            .split_once("\nOutput:\n")
            .map_or(text, |(before, _)| before);
        let running = metadata
            .split(['\n', '\r', '\u{2028}', '\u{2029}'])
            .find_map(|line| {
                let id = line
                    .strip_prefix("Process running with session ID ")?
                    .trim_end_matches(whitespace);
                (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
            });
        if let Some(id) = running.or_else(|| {
            ABORTED
                .captures(metadata)
                .and_then(|m| m.get(1))
                .map(|m| m.as_str())
        }) {
            return Some(id.into());
        }
    }
    None
}

fn remember_background_metadata(
    commands: &mut HashMap<String, Rc<str>>,
    name: &str,
    result: &ToolActivityResult,
) {
    if !is_background_tool(name) {
        return;
    }
    let Some(details) = &result.details else {
        return;
    };
    let jobs = if name == "list_background_bash" {
        details["jobs"].as_array().map(Vec::as_slice)
    } else {
        None
    };
    for job in jobs.unwrap_or_else(|| std::slice::from_ref(&details["job"])) {
        let meta = &job["meta"];
        if let (Some(key), Some(command)) = (
            background_process_key(&meta["id"]),
            meta["command"].as_str().map(trim).filter(|s| !s.is_empty()),
        ) {
            commands.insert(key, command.into());
        }
    }
}

fn is_standalone(call: &ToolActivityCall) -> bool {
    matches!(call.name.as_str(), "ask_user" | "view_image")
        || call
            .result
            .as_ref()
            .is_some_and(|result| result.content.iter().any(|part| part["type"] == "image"))
}

pub(crate) fn timestamp(value: &Value) -> Option<f64> {
    if let Some(value) = value.as_f64().filter(|n| n.is_finite()) {
        return Some(value);
    }
    let value = value.as_str()?;
    let parsed =
        time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).ok()?;
    Some((parsed.unix_timestamp_nanos().div_euclid(1_000_000)) as f64)
}
