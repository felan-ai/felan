use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;

pub(crate) const NO_MUTATION: &str =
    "Prewalk requires an active mutation tool (edit, write, or apply_patch).";
pub(crate) fn mutation(name: &str) -> bool {
    matches!(name, "write" | "edit" | "apply_patch")
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Run {
    mutation_call_ids: Vec<String>,
    task_create_call_ids: Vec<String>,
    task_claim_call_ids: Vec<String>,
    task_create_succeeded: bool,
    task_claim_succeeded: bool,
    pub task_gate_required: bool,
    pub task_graph_ready: bool,
    pub continuation_count: u8,
    continuation_armed: bool,
    pub handoff_armed: bool,
    pub review_required: bool,
    pub review_approved: bool,
}
impl Run {
    pub fn new(armed: bool, tasks: bool, review: bool) -> Self {
        Self {
            handoff_armed: armed,
            task_gate_required: tasks,
            task_graph_ready: !tasks,
            review_required: review,
            continuation_armed: true,
            ..Default::default()
        }
    }
    pub fn begin(&mut self, armed: bool) {
        self.mutation_call_ids.clear();
        self.task_create_call_ids.clear();
        self.task_claim_call_ids.clear();
        self.handoff_armed = armed;
    }
    pub fn call(&mut self, id: &str, name: &str, status: Option<&str>) {
        let ids = match name {
            n if mutation(n) => &mut self.mutation_call_ids,
            "TaskCreate" => &mut self.task_create_call_ids,
            "TaskUpdate" if status == Some("in_progress") => &mut self.task_claim_call_ids,
            _ => return,
        };
        ids.push(id.into());
    }
    pub fn reduce(&mut self, results: &[Value], allow: bool) -> (bool, bool) {
        let ok: HashSet<_> = results
            .iter()
            .filter(|v| v["isError"] != true)
            .filter_map(|v| v["toolCallId"].as_str())
            .collect();
        let succeeded = |ids: &[String]| ids.iter().any(|id| ok.contains(id.as_str()));
        self.task_create_succeeded |= succeeded(&self.task_create_call_ids);
        self.task_claim_succeeded |= succeeded(&self.task_claim_call_ids);
        self.task_graph_ready =
            !self.task_gate_required || (self.task_create_succeeded && self.task_claim_succeeded);
        let handoff = self.handoff_armed
            && self.task_graph_ready
            && (!self.review_required || self.review_approved)
            && succeeded(&self.mutation_call_ids);
        self.continuation_armed |= results.iter().any(|v| v["isError"] != true);
        let next = !handoff
            && allow
            && results.is_empty()
            && self.continuation_armed
            && self.continuation_count < 3;
        if next {
            self.continuation_armed = false;
            self.continuation_count += 1;
        }
        self.begin(self.handoff_armed);
        (handoff, next)
    }
}
