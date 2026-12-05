use std::{collections::HashMap, rc::Rc};

use felan_protocol::parse_named;
use serde_json::Value;

use crate::transcript::string;

pub struct UiHintRenderers<R> {
    renderers: HashMap<String, HashMap<String, Rc<R>>>,
}
impl<R> Default for UiHintRenderers<R> {
    fn default() -> Self {
        Self {
            renderers: HashMap::new(),
        }
    }
}

pub struct HintRegistration<R> {
    key: (String, String),
    renderer: Rc<R>,
}

impl<R> UiHintRenderers<R> {
    pub fn register(&mut self, hint: &Value, renderer: R) -> Result<HintRegistration<R>, String> {
        let hint = parse_named("UiHintSchema", hint).map_err(|error| error.to_string())?;
        let key = (
            string(&hint["id"]).to_owned(),
            string(&hint["version"]).to_owned(),
        );
        if self
            .renderers
            .get(&key.0)
            .is_some_and(|versions| versions.contains_key(&key.1))
        {
            return Err("Hint renderer is already registered.".into());
        }
        let renderer = Rc::new(renderer);
        self.renderers
            .entry(key.0.clone())
            .or_default()
            .insert(key.1.clone(), renderer.clone());
        Ok(HintRegistration { key, renderer })
    }

    pub fn unregister(&mut self, registration: &HintRegistration<R>) {
        let Some(versions) = self.renderers.get_mut(&registration.key.0) else {
            return;
        };
        if versions
            .get(&registration.key.1)
            .is_some_and(|renderer| Rc::ptr_eq(renderer, &registration.renderer))
        {
            versions.remove(&registration.key.1);
        }
        if versions.is_empty() {
            self.renderers.remove(&registration.key.0);
        }
    }

    pub fn get(&self, hint: &Value) -> Option<&R> {
        let id = hint["id"].as_str()?;
        let version = hint["version"].as_str()?;
        self.renderers.get(id)?.get(version).map(Rc::as_ref)
    }

    pub fn update(
        &self,
        active: &mut ActivePresentation,
        element: Rc<Value>,
        aborted: bool,
        update: impl FnOnce(&R, &Value) -> bool,
    ) -> bool {
        if aborted
            || !self
                .get(&element["hint"])
                .is_some_and(|renderer| update(renderer, &element))
        {
            return false;
        }
        active.updated = Some(element);
        true
    }
}

#[derive(Default)]
pub struct ActivePresentation {
    updated: Option<Rc<Value>>,
}
impl ActivePresentation {
    pub fn current<'a>(&'a self, original: &'a Value) -> &'a Value {
        self.updated.as_deref().unwrap_or(original)
    }
}
