import pathlib
import sys

root = pathlib.Path(sys.argv[1]).resolve()
if root.parents[1] != pathlib.Path('/tmp').resolve() or not root.parent.name.startswith('pf4.'):
    raise SystemExit('Pass a git archive extracted into the source directory of a fresh /tmp/pf4.XXXXXX directory.')
if root.name != 'source' or (root / '.git').exists():
    raise SystemExit('Refusing to edit a checkout.')


def replace(file, before, after):
    path = root / 'crates' / file
    text = path.read_text()
    if text.count(before) != 1:
        raise SystemExit(f'Expected exactly one match in {file}: {before}')
    path.write_text(text.replace(before, after))


replace('felan-engine/src/lib.rs', '        options.context.messages = history.messages;', '''        if std::env::var("FELAN_MEMORY_VARIANT").as_deref() != Ok("omit-agent-history") {
            options.context.messages = history.messages;
        }''')
replace('felan-engine/src/run.rs', '''        self.agent
            .set_messages(self.read_transcript(|t| t.build_session_context().messages));
        self.emit(json!({"type":"message_start","message":m}));''', '''        let mut messages = self.read_transcript(|t| t.build_session_context().messages);
        if std::env::var("FELAN_MEMORY_VARIANT").as_deref() == Ok("omit-agent-history") {
            messages = messages.pop().into_iter().collect();
        }
        self.agent.set_messages(messages);
        self.emit(json!({"type":"message_start","message":m}));''')
replace('felan-daemon/src/registry.rs', '    pub entries: Mutex<IndexMap<String, Arc<Entry>>>,', '''    pub entries: Mutex<IndexMap<String, Arc<Entry>>>,
    pub catalog_intern: Arc<Mutex<IndexMap<String, std::sync::Weak<Value>>>>,''')
replace('felan-daemon/src/registry.rs', '            entries: Default::default(),', '''            entries: Default::default(),
            catalog_intern: Default::default(),''')
replace('felan-daemon/src/registry.rs', '        if self.attachments.detach(id) {', '''        if self.attachments.detach(id) {
            if std::env::var("FELAN_MEMORY_VARIANT").as_deref() == Ok("clear-page-cache") {
                self.projection.clear_message_cache();
            }''')
replace('felan-daemon/src/projection/live.rs', '    pub fn with_state<T>(', '''    pub(crate) fn clear_message_cache(&self) {
        let mut state = self.bound.state.lock().unwrap();
        state.cache = IndexMap::new();
        state.cache_bytes = 0;
    }

    pub fn with_state<T>(''')
replace('felan-daemon/src/session_lifecycle.rs', '            let live_models = catalog_models.clone();', '''            let live_models = catalog_models.clone();
            let catalog_intern = (std::env::var("FELAN_MEMORY_VARIANT").as_deref() == Ok("share-catalog"))
                .then(|| self.catalog_intern.clone());''')
replace('felan-daemon/src/session_lifecycle.rs', '                    *cache = Some((names, generation, models.clone(), Arc::new(value)));', '''                    let value = if let Some(intern) = &catalog_intern {
                        let key = felan_json::to_string(&value);
                        let mut intern = intern.lock().unwrap();
                        intern.retain(|_, v| v.strong_count() > 0);
                        if let Some(cached) = intern.get(&key).and_then(Weak::upgrade) {
                            cached
                        } else {
                            let value = Arc::new(value);
                            intern.insert(key, Arc::downgrade(&value));
                            value
                        }
                    } else {
                        Arc::new(value)
                    };
                    *cache = Some((names, generation, models.clone(), value));''')
