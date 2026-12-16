use crate::{Error, Result, admission::Command, commands::reject, registry::Registry};
use serde_json::{Value, json};
use std::sync::Arc;

impl Registry {
    async fn config_call(&self, method: &str, params: Value) -> Result<Value> {
        self.host
            .get()
            .ok_or_else(|| reject("unavailable"))?
            .configuration
            .call(method, params, Default::default())
            .await
    }
    pub(crate) async fn configuration(&self, req: &Value) -> Result<Value> {
        let mut params = req["params"].clone();
        let session = req["session"].as_str();
        if params["scope"] != "session" {
            if let Some(id) = session {
                params["model"] =
                    self.input.store.lock().unwrap().session_metadata(id)?["model"].clone();
            }
            return self.config_call("get", params).await;
        }
        let mut result = self.config_call("get", json!({"scope":"global"})).await?;
        let row = self
            .input
            .store
            .lock()
            .unwrap()
            .session_metadata(session.ok_or_else(|| reject("invalid_request"))?)?;
        let overrides = row["profile"]["extensionConfigOverrides"].as_array();
        let mut values = result["values"].take();
        if let Some(extensions) = result["extensions"].as_array() {
            for extension in extensions {
                let Some(id) = extension["id"].as_str() else {
                    continue;
                };
                let Some(group) = overrides
                    .into_iter()
                    .flatten()
                    .find(|row| row["extensionId"] == id)
                else {
                    continue;
                };
                for field in extension["fields"].as_array().into_iter().flatten() {
                    if field["sensitive"] != true
                        && let Some(key) = field["id"].as_str()
                        && let Some(value) = group["values"].get(key)
                    {
                        values["extensionConfig"][id][key] = value.clone();
                    }
                }
            }
        }
        result["values"] = values;
        result["writable"] = true.into();
        Ok(result)
    }
    pub(crate) async fn session_overrides(
        &self,
        values: &Value,
        mut overrides: Vec<Value>,
    ) -> Result<Vec<Value>> {
        if values.get("voice").is_some() {
            return Err(Error::new(
                "unavailable",
                "Voice uses global configuration.",
            ));
        }
        self.config_call("prepare", json!({"scope":"global","values":values}))
            .await?;
        if let Some(groups) = values["extensionConfig"].as_object() {
            for (id, fields) in groups {
                if let Some(row) = overrides.iter_mut().find(|r| r["extensionId"] == *id) {
                    for (key, v) in fields.as_object().unwrap() {
                        row["values"][key] = v.clone();
                    }
                } else {
                    overrides.push(json!({"extensionId":id,"source":"CLI","values":fields}));
                }
            }
        }
        Ok(overrides)
    }
    pub(crate) async fn configure(self: &Arc<Self>, cmd: &Command) -> Result<()> {
        let req = &cmd.request;
        let params = &req["params"];
        if params["scope"] != "session" {
            let current = self
                .config_call("get", json!({"scope":params["scope"]}))
                .await?;
            if current["writable"] != true {
                return Err(Error::new(
                    "unavailable",
                    "This configuration scope is read-only.",
                ));
            }
            self.config_call("prepare", params.clone()).await?;
            cmd.dispatch(|| ())?;
            self.config_call("set", params.clone()).await?;
            return Ok(());
        }
        let sid = req["session"]
            .as_str()
            .ok_or_else(|| reject("invalid_request"))?;
        let e = self.entry(sid)?;
        let row = self.input.store.lock().unwrap().session_metadata(sid)?;
        let previous = row["profile"]["extensionConfigOverrides"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let overrides = self.session_overrides(&params["values"], previous).await?;
        cmd.assert_dispatch()?;
        let busy = self.with_revision_store(sid, |store, _| {
            let stored = store.configure_session(
                req["id"].as_str().unwrap(),
                params["values"].clone(),
                json!(overrides),
            )?.value;
            let busy = e.busy.load(std::sync::atomic::Ordering::Acquire);
            if busy {
                self.publish_revisioned(&e, json!({"v":1,"session":sid,"rev":stored["revision"],"change":{"type":"run.updated","run":stored["run"]}}))?;
            }
            Ok(busy)
        })?;
        if !busy {
            let clients = e.attachments.take();
            self.close_for_reload(sid).await?;
            for (out, _) in clients.values() {
                out.closed.cancel();
            }
            self.restore(sid).await?;
        }
        Ok(())
    }
}

pub(crate) fn read_engine_settings(path: &std::path::Path) -> Result<Value> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(felan_json::parse(&contents)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn session_config_writer(
    registry: std::sync::Weak<Registry>,
    entry: Arc<std::sync::OnceLock<std::sync::Weak<crate::registry::Entry>>>,
    provider: Arc<dyn crate::provider::SessionRuntimeProvider>,
    packages: Vec<String>,
    session_overrides: Vec<Value>,
) -> crate::provider::SessionConfigWriter {
    let binding = Arc::new((registry, entry, provider, packages, session_overrides));
    Arc::new(move |package, patch| {
        let binding = binding.clone();
        let package = package.to_owned();
        Box::pin(async move {
            let (registry, entry, provider, packages, overrides) = &*binding;
            let inactive =
                || Error::new("unavailable", "Session configuration binding is inactive.");
            let entry = entry
                .get()
                .and_then(std::sync::Weak::upgrade)
                .ok_or_else(inactive)?;
            let registry = registry.upgrade().ok_or_else(inactive)?;
            let assert_current = || {
                if entry.closing.load(std::sync::atomic::Ordering::Acquire) {
                    return Err(inactive());
                }
                registry.check()
            };
            assert_current()?;
            // The original checks ownership with file I/O here, so the reply to the request that
            // let the caller continue, such as an interaction answer, is written first. That reply
            // needs two scheduler passes: the handler finishes, then its connection writes.
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            let unavailable = || {
                Error::new(
                    "unavailable",
                    "Extension configuration is unavailable for this package.",
                )
            };
            if !packages.contains(&package) {
                return Err(unavailable());
            }
            let definitions = provider.configuration(&[package])?;
            let [definition] = definitions.as_slice() else {
                return Err(unavailable());
            };
            let id = definition["id"].as_str().ok_or_else(unavailable)?;
            for field in patch.keys() {
                if overrides
                    .iter()
                    .any(|row| row["extensionId"] == id && row["values"].get(field).is_some())
                {
                    return Err(Error::new(
                        "forbidden",
                        "Session-overridden configuration cannot be persisted.",
                    ));
                }
            }
            if patch.is_empty() {
                return Ok(());
            }
            let current = registry
                .config_call("get", json!({"scope":"global"}))
                .await?;
            if current["writable"] != true {
                return Err(Error::new(
                    "forbidden",
                    "Global configuration is read-only.",
                ));
            }
            assert_current()?;
            let values = json!({"scope":"global", "values":{"extensionConfig":{id:patch}}});
            registry.config_call("prepare", values.clone()).await?;
            assert_current()?;
            registry.config_call("set", values).await?;
            assert_current()?;
            let owner = &registry.input.owner;
            let path = owner.assert_owns_path(&owner.target().agent_dir().join("settings.json"))?;
            entry.engine.replace_settings(read_engine_settings(&path)?);
            Ok(())
        })
    })
}
