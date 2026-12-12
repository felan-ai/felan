use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use felan_extension::{ExtensionContext, PendingNamespace, RegisteredTool};
use felan_models::Tool;
use futures::{FutureExt, future::join_all};

use crate::catalog::Catalog;

const WAIT: Duration = Duration::from_secs(60);
const MISSING_TOOL_LIST: usize = 10;

pub(crate) struct PendingCalls<'a> {
    entries: Vec<PendingNamespace>,
    cap: Duration,
    catalog: Mutex<Option<(usize, Arc<str>)>>,
    registered: &'a (dyn Fn() -> Vec<RegisteredTool> + Sync),
}

impl Default for PendingCalls<'_> {
    fn default() -> Self {
        Self::new(Vec::new(), &Vec::new)
    }
}

impl<'a> PendingCalls<'a> {
    pub(crate) fn new(
        entries: Vec<PendingNamespace>,
        registered: &'a (dyn Fn() -> Vec<RegisteredTool> + Sync),
    ) -> Self {
        Self {
            entries,
            cap: WAIT,
            catalog: Mutex::new(None),
            registered,
        }
    }

    #[cfg(test)]
    pub(crate) fn expire_immediately(&mut self) {
        self.cap = Duration::ZERO;
    }

    pub(crate) fn names(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.namespace.name.clone())
            .collect()
    }

    pub(crate) fn entry(&self, name: &str) -> Option<&PendingNamespace> {
        self.entries
            .iter()
            .filter(|entry| under(name, &entry.namespace.name))
            .max_by_key(|entry| entry.namespace.name.len())
    }

    pub(crate) async fn discovery(
        &self,
        ctx: &ExtensionContext,
        initial: &Catalog,
        wait_for: &[String],
    ) -> Result<Arc<str>, String> {
        if !wait_for.is_empty() {
            let entries = self
                .entries
                .iter()
                .filter(|entry| wait_for.contains(&entry.namespace.name));
            _ = tokio::time::timeout(self.cap, join_all(entries.map(PendingNamespace::ready)))
                .await;
        }
        let still_pending = self
            .entries
            .iter()
            .filter(|entry| entry.ready().now_or_never().is_none())
            .collect::<Vec<_>>();
        let mut snapshot = self.catalog.lock().unwrap();
        if let Some((count, data)) = &*snapshot
            && *count == still_pending.len()
        {
            return Ok(data.clone());
        }
        let live = ctx.callable_tools()?;
        let mut callable = initial.callable.clone();
        for entry in &self.entries {
            callable.extend(
                live.iter()
                    .filter(|tool| {
                        under(&tool.name, &entry.namespace.name) && !initial.contains(&tool.name)
                    })
                    .cloned(),
            );
        }
        let catalog = Catalog::new(callable, (self.registered)());
        let data =
            Arc::from(catalog.discovery_json(still_pending.iter().map(|entry| &entry.namespace)));
        *snapshot = Some((still_pending.len(), Arc::clone(&data)));
        Ok(data)
    }

    pub(crate) async fn resolve(
        &self,
        ctx: &ExtensionContext,
        entry: &PendingNamespace,
        name: &str,
    ) -> Result<(String, bool), String> {
        let ready = tokio::time::timeout(self.cap, entry.ready()).await;
        let namespace = &entry.namespace.name;
        let tools = ctx
            .callable_tools()?
            .into_iter()
            .filter(|tool| under(&tool.name, namespace))
            .collect::<Vec<_>>();
        if let Some(tool) = find_tool_named(&tools, name) {
            let structured = (self.registered)().iter().any(|entry| {
                entry.tool.declaration().name == tool.name && entry.tool.output_schema().is_some()
            });
            return Ok((tool.name.clone(), structured));
        }
        let why = match ready {
            Err(_) => format!("{namespace} is still connecting after a minute"),
            Ok(Err(reason)) => format!("{namespace} failed to connect: {reason}"),
            Ok(Ok(())) if tools.is_empty() => format!("{namespace} has no tools"),
            Ok(Ok(())) => {
                let names = tools
                    .iter()
                    .take(MISSING_TOOL_LIST)
                    .map(|tool| tool.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let rest = if tools.len() > MISSING_TOOL_LIST {
                    ", ..."
                } else {
                    ""
                };
                format!("{namespace} has no such tool. Its tools: {names}{rest}")
            }
        };
        Err(format!("Tool \"{name}\" is not available: {why}"))
    }
}

fn under(name: &str, namespace: &str) -> bool {
    name.strip_prefix(namespace)
        .is_some_and(|suffix| suffix.starts_with("__"))
}

fn comparable(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

fn find_tool_named<'a>(tools: &'a [Tool], name: &str) -> Option<&'a Tool> {
    if let Some(exact) = tools.iter().find(|tool| tool.name == name) {
        return Some(exact);
    }
    let name = comparable(name);
    let mut close = tools.iter().filter(|tool| comparable(&tool.name) == name);
    let first = close.next()?;
    close.next().is_none().then_some(first)
}
