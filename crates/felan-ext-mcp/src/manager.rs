use crate::{
    config::ServerConfig,
    oauth::OAuthSession,
    transport::{Connection, Wire},
};
use felan_agent::CancellationToken;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub(super) type Result<T> = std::result::Result<T, McpError>;

#[derive(Debug)]
pub(crate) struct McpError {
    message: String,
    category: &'static str,
    code: Option<&'static str>,
    pub(super) status: Option<u16>,
}
impl std::fmt::Display for McpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl From<String> for McpError {
    fn from(message: String) -> Self {
        Self::new("unknown", message)
    }
}
impl McpError {
    fn new(category: &'static str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            category,
            code: None,
            status: None,
        }
    }
    pub(crate) fn cancelled() -> Self {
        Self::new("cancelled", "MCP operation aborted")
    }
    pub(super) fn timeout() -> Self {
        Self::new("timeout", "MCP request timed out")
    }
    pub(super) fn http(status: u16, text: &str) -> Self {
        Self {
            message: format!("Error POSTing to endpoint: {text}"),
            category: "http",
            code: Some("CLIENT_HTTP_NOT_IMPLEMENTED"),
            status: Some(status),
        }
    }
    pub(super) fn network(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            Self::timeout()
        } else {
            Self::new("network", e.without_url().to_string())
        }
    }
    pub(crate) fn category(&self) -> &str {
        self.category
    }
    pub(crate) fn boundary(&self) -> crate::boundary::McpError<'_> {
        use crate::boundary::{McpError as BoundaryError, McpErrorKind};
        let kind = match self.category {
            "http" => McpErrorKind::Http,
            "oauth" => McpErrorKind::OAuth,
            "timeout" => McpErrorKind::Timeout,
            "cancelled" => McpErrorKind::Cancelled,
            _ => McpErrorKind::Generic,
        };
        BoundaryError {
            kind,
            message: &self.message,
            code: self.code,
            status: self.status,
            ..Default::default()
        }
    }
    pub(crate) fn is_unauthorized(&self) -> bool {
        self.status == Some(401)
    }
}

pub(crate) struct Status {
    pub(crate) server: String,
    pub(crate) status: &'static str,
    pub(crate) tool_count: usize,
}

#[derive(Default)]
struct Slot {
    data: Mutex<SlotData>,
    connect: tokio::sync::Mutex<()>,
}
impl Drop for Slot {
    fn drop(&mut self) {
        if let Ok(data) = self.data.get_mut()
            && let Some(signal) = &data.signal
        {
            signal.cancel();
        }
    }
}
struct SlotData {
    status: &'static str,
    connection: Option<Arc<Connection>>,
    generation: u64,
    signal: Option<CancellationToken>,
}
impl Default for SlotData {
    fn default() -> Self {
        Self {
            status: "disconnected",
            connection: None,
            generation: 0,
            signal: None,
        }
    }
}
impl Slot {
    fn disconnect(&self) -> u64 {
        let mut data = self.data.lock().unwrap();
        data.generation += 1;
        if let Some(signal) = data.signal.take() {
            signal.cancel();
        }
        data.connection.take();
        data.status = "disconnected";
        data.generation
    }
}
struct Attempt<'a> {
    slot: &'a Slot,
    generation: u64,
    status: &'static str,
}
impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        let mut data = self.slot.data.lock().unwrap();
        if data.generation == self.generation {
            data.status = self.status;
            if self.status != "connected"
                && let Some(signal) = data.signal.take()
            {
                signal.cancel();
            }
        }
    }
}

pub(crate) struct Manager {
    servers: Arc<IndexMap<String, ServerConfig>>,
    states: IndexMap<String, Slot>,
    session: CancellationToken,
    oauth: Arc<OAuthSession>,
    #[cfg(test)]
    pub(crate) retry_clock: Option<crate::transport::RetryClock>,
}

impl Manager {
    pub(crate) fn new(
        servers: Arc<IndexMap<String, ServerConfig>>,
        oauth: Arc<OAuthSession>,
        session: CancellationToken,
    ) -> Self {
        let states = servers
            .keys()
            .map(|name| (name.clone(), Slot::default()))
            .collect();
        Self {
            servers,
            states,
            session,
            oauth,
            #[cfg(test)]
            retry_clock: None,
        }
    }

    pub(crate) fn statuses(&self) -> Vec<Status> {
        self.states
            .iter()
            .map(|(name, slot)| {
                let data = slot.data.lock().unwrap();
                Status {
                    server: name.clone(),
                    status: data.status,
                    tool_count: data.connection.as_ref().map_or(0, |c| c.tools.len()),
                }
            })
            .collect()
    }

    pub(crate) fn server(&self, name: &str) -> Result<&ServerConfig> {
        self.servers
            .get(name)
            .ok_or_else(|| format!("Unknown MCP server: {name}").into())
    }

    pub(crate) async fn list_tools(
        &self,
        name: &str,
        caller: Option<&CancellationToken>,
    ) -> Result<Arc<[Value]>> {
        Ok(self.connection(name, caller).await?.tools.clone())
    }

    pub(crate) async fn call_tool(
        &self,
        name: &str,
        tool: &str,
        args: Value,
        caller: Option<&CancellationToken>,
    ) -> Result<Value> {
        let connection = self.connection(name, caller).await?;
        if !connection.tools.iter().any(|t| t["name"] == tool) {
            return Err(format!(
                "Unknown tool {} on MCP server {name}",
                felan_json::to_string(&json!(tool))
            )
            .into());
        }
        let result = interrupt(
            connection.signal(),
            caller,
            connection.call_tool(tool, args),
        )
        .await;
        let result = result.and_then(|v| {
            if !v["content"].is_array() {
                return Err("MCP tool result is invalid".to_owned().into());
            }
            Ok(v)
        });
        if let Err(error) = &result {
            let slot = &self.states[name];
            let mut data = slot.data.lock().unwrap();
            if data
                .connection
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &connection))
            {
                if let Some(signal) = data.signal.take() {
                    signal.cancel();
                }
                data.connection.take();
                data.generation += 1;
                data.status = if error.is_unauthorized() {
                    "needs-auth"
                } else {
                    "disconnected"
                };
            }
        }
        result
    }

    async fn connection(
        &self,
        name: &str,
        caller: Option<&CancellationToken>,
    ) -> Result<Arc<Connection>> {
        let server = self.server(name)?;
        let slot = &self.states[name];
        let _connect = interrupt(&self.session, caller, async {
            Ok(slot.connect.lock().await)
        })
        .await?;
        let generation;
        let signal = self.session.child_token();
        {
            let mut data = slot.data.lock().unwrap();
            if let Some(connection) = &data.connection {
                return Ok(connection.clone());
            }
            generation = data.generation;
            data.signal = Some(signal.clone());
            data.status = "connecting";
        }
        let mut attempt = Attempt {
            slot,
            generation,
            status: "disconnected",
        };
        let wire = Wire {
            name: name.to_owned(),
            server: server.clone(),
            client: self.oauth.http().await.map_err(McpError::network)?.clone(),
            oauth: self.oauth.clone(),
            signal: signal.clone(),
            #[cfg(test)]
            retry_clock: self.retry_clock.clone(),
        };
        match interrupt(&signal, caller, Connection::start(wire)).await {
            Ok(connection) => {
                let mut data = slot.data.lock().unwrap();
                if signal.is_cancelled() || data.generation != generation {
                    return Err(McpError::cancelled());
                }
                let connection = Arc::new(connection);
                data.connection = Some(connection.clone());
                attempt.status = "connected";
                Ok(connection)
            }
            Err(e) => {
                if e.is_unauthorized() {
                    attempt.status = "needs-auth";
                } else if e.category() != "cancelled" {
                    attempt.status = "failed";
                }
                Err(e)
            }
        }
    }

    pub(crate) async fn close_server(&self, name: &str) -> Result<()> {
        let Some(slot) = self.states.get(name) else {
            return Ok(());
        };
        let generation = slot.disconnect();
        let _connect = slot.connect.lock().await;
        let mut data = slot.data.lock().unwrap();
        if data.generation == generation && data.status == "connecting" {
            if let Some(signal) = data.signal.take() {
                signal.cancel();
            }
            data.status = "disconnected";
        }
        Ok(())
    }

    pub(crate) async fn close(&self) -> Result<()> {
        self.session.cancel();
        for slot in self.states.values() {
            slot.disconnect();
        }
        for slot in self.states.values() {
            drop(slot.connect.lock().await);
        }
        Ok(())
    }
}

pub(super) async fn interrupt<T>(
    session: &CancellationToken,
    caller: Option<&CancellationToken>,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        biased;
        _ = session.cancelled() => Err(McpError::cancelled()),
        _ = async { if let Some(caller) = caller { caller.cancelled().await; } else { std::future::pending::<()>().await; } } => Err(McpError::cancelled()),
        result = work => result,
    }
}
