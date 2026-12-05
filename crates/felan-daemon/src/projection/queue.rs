use super::*;
pub(super) struct Queue {
    items: IndexMap<String, (Value, Value)>,
    held: VecDeque<Value>,
    manual: bool,
    observed: bool,
    lost: bool,
    notice: bool,
    key: String,
    pub(super) published: Value,
}
impl Queue {
    pub(super) fn new(view: &SessionView) -> Self {
        Self {
            items: IndexMap::new(),
            held: VecDeque::new(),
            manual: false,
            observed: view.queue_observable,
            lost: view.queue_observable && view.pending_count > 0,
            notice: false,
            key: digest(&json!([])),
            published: json!([]),
        }
    }
    fn list(&self) -> Vec<Value> {
        self.items
            .values()
            .map(|(_, i)| i.clone())
            .chain(self.held.iter().map(preview))
            .collect()
    }
}
fn resource(p: &Value) -> String {
    let mut t = format!(
        "{}: {}",
        p["name"].as_str().unwrap_or("Resource"),
        s(&p["uri"])
    );
    if !s(&p["description"]).is_empty() {
        t.push('\n');
        t.push_str(s(&p["description"]))
    }
    t
}
pub fn prompt_input(p: &Value) -> Value {
    let mut text = vec![s(&p["text"]).to_owned()];
    let mut images = vec![];
    for a in arr(&p["attachments"]) {
        match s(&a["type"]) {
            "image" => {
                images.push(json!({"type":"image","data":a["data"],"mimeType":a["mimeType"]}))
            }
            "text" => text.push(s(&a["text"]).to_owned()),
            _ => text.push(resource(a)),
        }
    }
    json!({"text":text.join("\n"),"images":images})
}
fn clip(text: String) -> String {
    let preview = bounded_text(&text, limits::STATUS_TEXT_BYTES);
    if preview.len() == text.len() {
        text
    } else {
        format!("{preview}…")
    }
}
fn preview(item: &Value) -> Value {
    let mut item = item.clone();
    let p = &item["prompt"];
    if size(p) > limits::STATUS_TEXT_BYTES {
        let text = std::iter::once(s(&p["text"]).to_owned())
            .chain(arr(&p["attachments"]).iter().map(|a| match s(&a["type"]) {
                "text" => s(&a["text"]).into(),
                "image" => "[image omitted]".into(),
                _ => resource(a),
            }))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        item["prompt"] = json!({"text":clip(text)});
    }
    item
}
fn queued_prompt(m: &Value) -> Value {
    let c = &m["content"];
    if matches!(s(&m["role"]), "user" | "custom") {
        let p = if c.is_string() {
            json!({"text":c})
        } else {
            json!({"text":"","attachments":arr(c).iter().map(|a|if a["type"]=="text"{json!({"type":"text","text":a["text"]})}else{json!({"type":"image","mimeType":a["mimeType"],"data":a["data"]})}).collect::<Vec<_>>()})
        };
        if let Ok(p) = wire::parse_named("PromptSchema", &p)
            && wire::validate_prompt(&p).is_ok()
            && size(&p) <= limits::STATUS_TEXT_BYTES
        {
            return p;
        }
    }
    let text = c.as_str().map(str::to_owned).unwrap_or_else(|| {
        arr(c)
            .iter()
            .map(|a| {
                if a["type"] == "text" {
                    s(&a["text"])
                } else if a["type"] == "image" {
                    "[image omitted]"
                } else {
                    ""
                }
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    });
    json!({"text":if text.is_empty(){format!("[{} message]",s(&m["role"]))}else{clip(text)}})
}
impl SessionProjection {
    pub fn lose_queue_observation(&mut self) {
        self.queue.lost = true;
        self.queue.items.clear();
        self.schedule()
    }
    pub(super) fn check_native_queue(&mut self, event: &Value) {
        let count = arr(&event["steering"]).len() + arr(&event["followUp"]).len();
        if self.can_observe_queue() && count > self.queue.items.len() {
            self.lose_queue_observation()
        }
    }
    pub fn can_observe_queue(&self) -> bool {
        self.queue.observed && !self.queue.lost
    }
    pub fn held_input(&self) -> Option<Vec<Value>> {
        (self.can_observe_queue() && self.queue.held.is_empty()).then(|| {
            self.queue.items.values().filter(|(m,_)|m["role"]=="user").map(|(message,item)| {
                let content=if message["content"].is_string(){message["content"].clone()}else{
                    Value::Array(arr(&message["content"]).iter().map(|p|if p["type"]=="text" {
                        json!({"type":"text","text":p["text"]})
                    }else{json!({"type":"image","data":p["data"],"mimeType":p["mimeType"]})}).collect())
                };
                json!({"kind":item["kind"],"origin":item["origin"],"message":{"role":"user","timestamp":message["timestamp"],"content":content}})
            }).collect()
        })
    }
    pub fn clear_interrupted_queue(&mut self, store: &mut ControlStore) -> Result<()> {
        if self.presentation.contains_key("interrupted-queue") {
            self.set_presentation(store, &json!({"id":"interrupted-queue","remove":true}))?
        }
        Ok(())
    }
    pub fn set_manual_compaction(&mut self, v: bool) {
        self.queue.manual = v
    }
    pub fn holds_compaction_input(&self) -> bool {
        self.queue.manual
    }
    pub fn compaction_inputs(&self) -> &VecDeque<Value> {
        &self.queue.held
    }
    pub fn prepare_compaction_input(
        &self,
        kind: &str,
        prompt: &Value,
        origin: &Value,
        request_id: &str,
        native: &Value,
    ) -> Result<Value> {
        let p = wire::parse_named("PromptSchema", prompt)?;
        wire::validate_prompt(&p)?;
        let i = json!({"id":uuid(),"kind":kind,"prompt":p,"origin":origin});
        let mut next = self.queue.list();
        next.push(preview(&i));
        if next.len() > limits::PAGE_ENTRIES
            || size(&json!(next)) > limits::PAGE_BYTES / 2
            || self
                .queue_restore_result(request_id, native, Some(&i))
                .is_err()
        {
            return Err(Error::new("busy", "Compaction input queue is full."));
        }
        Ok(i)
    }
    pub fn enqueue_prepared(
        &mut self,
        item: Value,
        v: &SessionView,
        store: &mut ControlStore,
    ) -> Result<String> {
        let id = s(&item["id"]).to_owned();
        self.queue.held.push_back(item);
        self.refresh(v, store)?;
        Ok(id)
    }
    pub fn queue_restore_result(
        &self,
        request_id: &str,
        native: &Value,
        additional: Option<&Value>,
    ) -> Result<Value> {
        let mut a = arr(&native["steering"]).to_vec();
        let mut b = arr(&native["followUp"]).to_vec();
        for i in self.queue.held.iter().chain(additional) {
            let dest = if i["kind"] == "steer" { &mut a } else { &mut b };
            dest.push(prompt_input(&i["prompt"])["text"].clone());
        }
        if a.len() + b.len() > limits::PAGE_ENTRIES {
            return Err(invalid("Too many queued messages."));
        }
        let result =
            wire::parse_operation_result("queue.clear", &json!({"steering":a,"followUp":b}))?;
        if size(&json!({"v":1,"re":request_id,"outcome":"accepted","result":result}))
            > limits::PAGE_BYTES / 2
        {
            return Err(invalid("Queued input exceeds the response byte limit."));
        }
        Ok(result)
    }
    pub fn take_compaction_input(
        &mut self,
        v: &SessionView,
        store: &mut ControlStore,
    ) -> Result<Option<Value>> {
        let i = self.queue.held.pop_front();
        self.refresh(v, store)?;
        Ok(i)
    }
    pub fn discard_compaction_input(
        &mut self,
        v: &SessionView,
        store: &mut ControlStore,
    ) -> Result<usize> {
        let n = self.queue.held.len();
        self.queue.held.clear();
        self.refresh(v, store)?;
        Ok(n)
    }
    pub fn observe_enqueue(
        &mut self,
        message: &Value,
        kind: &str,
        origin: Option<&Value>,
    ) -> Option<String> {
        if self.disposed
            || !self.can_observe_queue()
            || message["role"] == "custom" && message["display"] != true
        {
            return None;
        }
        let id = uuid();
        let q = &mut self.queue;
        let item = json!({"id":id,"kind":kind,"prompt":queued_prompt(message),"origin":origin.cloned().unwrap_or_else(||json!({"kind":"automation","source":"runtime"}))});
        q.items.insert(id.clone(), (message.clone(), item));
        if q.items.len() + q.held.len() > limits::PAGE_ENTRIES
            || size(&json!(q.list())) > limits::PAGE_BYTES / 2
        {
            q.lost = true;
            q.items.clear();
            self.schedule();
            return None;
        }
        self.schedule();
        Some(id)
    }
    pub fn observe_clear(&mut self, kind: Option<&str>) {
        self.queue
            .items
            .retain(|_, (_, i)| kind.is_some_and(|k| i["kind"] != k));
        self.schedule()
    }
    pub(super) fn start_queued(
        &mut self,
        m: &Value,
        view: &SessionView,
        store: &mut ControlStore,
    ) -> Result<()> {
        if let Some((id, (_, i))) = self.queue.items.iter().find(|(_, (msg, _))| msg == m) {
            let id = id.clone();
            let origin = i["origin"].clone();
            self.refresh(view, store)?;
            self.queue.items.shift_remove(&id);
            self.set_origin(origin.clone());
            let mut run = store.session_metadata(&self.id)?["run"].clone();
            run["turnId"] = json!(uuid());
            run["origin"] = origin;
            self.publish(
                store,
                json!({"type":"run.updated","run":run}),
                Some(json!({"run":run})),
            )?
        }
        Ok(())
    }
    pub(super) fn refresh_queue(
        &mut self,
        v: &SessionView,
        store: &mut ControlStore,
    ) -> Result<()> {
        let q = &mut self.queue;
        if q.observed && v.idle && v.pending_count == 0 {
            q.items.clear();
            q.lost = false
        }
        let next = json!(q.list());
        let key = digest(&next);
        if key != q.key {
            let input: Vec<_> = q
                .items
                .values()
                .filter(|(m, _)| m["role"] == "user")
                .map(|(_, i)| i.clone())
                .chain(q.held.iter().map(preview))
                .collect();
            let ids: Vec<_> = input.iter().map(|i| &i["id"]).collect();
            let value = json!(&input);
            let c=store.project(&self.id,&[json!({"type":"queue","ids":ids,"identity":{"sha256":digest(&value),"bytes":size(&value)}})],false)?;
            q.published = next.clone();
            q.key = key;
            self.emit(
                &c.value["revision"],
                json!({"type":"queue.updated","queue":next}),
            );
        }
        if self.queue.lost != self.queue.notice {
            self.set_presentation(store,&if self.queue.lost{json!({"id":"queue-observation","kind":"notification","level":"warning","text":"Native queue observation is incomplete. Queued input remains under runtime control; targeted editing is unavailable."})}else{json!({"id":"queue-observation","remove":true})})?;
            self.queue.notice = self.queue.lost;
        }
        Ok(())
    }
}
