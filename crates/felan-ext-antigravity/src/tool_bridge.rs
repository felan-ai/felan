use crate::{contracts::MCP_TOOL_PREFIX, session_files::ToolSpec};
use felan_extension::Result;
use felan_runtime::AgentRuntime;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use std::{
    future::pending,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::mpsc,
    task::{JoinHandle, JoinSet},
};
use uuid::Uuid;

const MAX_FRAME: usize = 8 * 1024 * 1024;
const MAX_PATH: usize = 100;

#[derive(Debug)]
pub(crate) struct Call {
    pub id: String,
    pub name: String,
    pub mcp_name: String,
    pub arguments: Map<String, Value>,
}
impl Call {
    pub(crate) fn prefixed_name(&self) -> String {
        format!("{MCP_TOOL_PREFIX}{}", self.mcp_name)
    }
}

struct Parked {
    connection: u64,
    request: Value,
    wire: mpsc::UnboundedSender<Value>,
}
#[derive(Default)]
struct State {
    serial: u64,
    tools: IndexMap<String, ToolSpec>,
    listed_tools: Arc<Value>,
    parked: IndexMap<String, Parked>,
    calls: Option<mpsc::UnboundedSender<Call>>,
}
struct Shared {
    id: Uuid,
    state: Mutex<State>,
}

pub(crate) struct Bridge {
    dir: PathBuf,
    socket: PathBuf,
    shared: Arc<Shared>,
    calls_tx: mpsc::UnboundedSender<Call>,
    calls_rx: mpsc::UnboundedReceiver<Call>,
    task: Option<JoinHandle<()>>,
}

impl Bridge {
    pub(crate) fn start(rt: &dyn AgentRuntime) -> Result<Self> {
        let root = crate::cli::temp_root(rt);
        let root = if root
            .join("felan-agy-XXXXXX/mcp.sock")
            .as_os_str()
            .as_bytes()
            .len()
            >= MAX_PATH
        {
            PathBuf::from("/tmp")
        } else {
            root
        };
        // Binding needs a local Unix filename. The private parent makes the socket inaccessible to other users.
        let dir = loop {
            let id = Uuid::new_v4().simple().to_string();
            let dir = root.join(format!("felan-agy-{}", &id[..6]));
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => break dir,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.to_string()),
            }
        };
        if let Err(error) = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)) {
            let _ = std::fs::remove_dir(&dir);
            return Err(error.to_string());
        }
        let socket = dir.join("mcp.sock");
        let listener = match UnixListener::bind(&socket) {
            Ok(listener) => listener,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(error.to_string());
            }
        };
        let shared = Arc::new(Shared {
            id: Uuid::new_v4(),
            state: Mutex::new(State {
                listed_tools: Arc::new(json!({"tools": []})),
                ..Default::default()
            }),
        });
        let task = tokio::spawn(accept(listener, shared.clone()));
        let (calls_tx, calls_rx) = mpsc::unbounded_channel();
        Ok(Self {
            dir,
            socket,
            shared,
            calls_tx,
            calls_rx,
            task: Some(task),
        })
    }
    pub(crate) fn socket(&self) -> &Path {
        &self.socket
    }
    pub(crate) fn set_tools(&self, tools: Vec<ToolSpec>) {
        let mut state = self.shared.state.lock().unwrap();
        state.listed_tools = Arc::new(json!({"tools": tools.iter().map(|t| json!({
            "name": t.mcp_name, "description": t.description, "inputSchema": t.input_schema,
        })).collect::<Vec<_>>()}));
        state.tools = tools.into_iter().map(|t| (t.mcp_name.clone(), t)).collect();
    }
    pub(crate) fn listen(&self) {
        self.shared.state.lock().unwrap().calls = Some(self.calls_tx.clone());
    }
    pub(crate) async fn next(&mut self) -> Call {
        loop {
            let Some(call) = self.calls_rx.recv().await else {
                return pending().await;
            };
            if self
                .shared
                .state
                .lock()
                .unwrap()
                .parked
                .contains_key(&call.id)
            {
                return call;
            }
        }
    }
    pub(crate) fn reply(&self, id: &str, text: &str, error: bool) -> bool {
        let call = self.shared.state.lock().unwrap().parked.shift_remove(id);
        call.is_some_and(|parked| {
            parked
                .wire
                .send(response(parked.request, "result", tool_result(text, error)))
                .is_ok()
        })
    }
    pub(crate) async fn close(mut self) -> Result<()> {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
        tokio::fs::remove_dir_all(&self.dir)
            .await
            .map_err(|e| e.to_string())
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn accept(listener: UnixListener, shared: Arc<Shared>) {
    let mut connections = JoinSet::new();
    let mut id = 0;
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((socket, _)) => {
                    id += 1;
                    connections.spawn(connection(socket, id, shared.clone()));
                }
                Err(_) => return,
            },
            _ = connections.join_next(), if !connections.is_empty() => {},
        }
    }
}
struct Connection {
    shared: Arc<Shared>,
    id: u64,
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.shared
            .state
            .lock()
            .unwrap()
            .parked
            .retain(|_, call| call.connection != self.id);
    }
}

async fn connection(mut socket: UnixStream, id: u64, shared: Arc<Shared>) {
    let guard = Connection { shared, id };
    let (read, mut write) = socket.split();
    let mut reader = BufReader::new(read);
    let (send, mut receive) = mpsc::unbounded_channel();
    let mut line = Vec::new();
    loop {
        tokio::select! {
            response = receive.recv() => {
                let Some(response) = response else { return; };
                let mut wire = felan_json::to_string(&response);
                wire.push('\n');
                if write.write_all(wire.as_bytes()).await.is_err() { return; }
            }
            input = reader.fill_buf() => {
                let Ok(input) = input else { return; };
                if input.is_empty() { return; }
                let newline = input.iter().position(|&b| b == b'\n');
                let len = newline.unwrap_or(input.len());
                if line.len() + len > MAX_FRAME { return; }
                line.extend_from_slice(&input[..len]);
                reader.consume(len + usize::from(newline.is_some()));
                if newline.is_some() {
                    if let Ok(request) = felan_json::parse(&String::from_utf8_lossy(&line))
                        && let Some(reply) = guard.receive(request, &send) {
                        let _ = send.send(reply);
                    }
                    line.clear();
                }
            }
        }
    }
}

fn response(id: Value, key: &str, value: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, (key): value})
}
fn tool_result(text: &str, error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": error})
}

impl Connection {
    fn receive(&self, mut request: Value, wire: &mpsc::UnboundedSender<Value>) -> Option<Value> {
        if request["jsonrpc"] != "2.0" {
            return None;
        }
        let id = request.as_object_mut()?.shift_remove("id");
        let method = request["method"].as_str()?;
        let params = &request["params"];
        if id.is_none() && method == "notifications/cancelled" {
            let target = params.get("requestId");
            self.shared.state.lock().unwrap().parked.retain(|_, call| {
                call.connection != self.id
                    || !target.is_some_and(|target| {
                        target == &call.request
                            || target
                                .as_f64()
                                .zip(call.request.as_f64())
                                .is_some_and(|(a, b)| a == b)
                    })
            });
            return None;
        }
        let id = id.filter(|id| id.is_string() || id.is_null() || id.is_number())?;
        let result = match method {
            "initialize" => {
                let mut result = Map::new();
                if let Some(version) = params.get("protocolVersion") {
                    result.insert("protocolVersion".into(), version.clone());
                }
                result.insert("capabilities".into(), json!({"tools":{}}));
                result.insert("serverInfo".into(), json!({"name":"felan", "version":"1"}));
                Value::Object(result)
            }
            "ping" => json!({}),
            "tools/list" => {
                let tools = self.shared.state.lock().unwrap().listed_tools.clone();
                (*tools).clone()
            }
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                let mut state = self.shared.state.lock().unwrap();
                if let Some(tool) = state.tools.get(name) {
                    if let Some(calls) = state.calls.clone() {
                        let tool_name = tool.name.clone();
                        let mcp_name = tool.mcp_name.clone();
                        state.serial += 1;
                        let call_id = format!("agy_{}_{}", self.shared.id, state.serial);
                        state.parked.insert(
                            call_id.clone(),
                            Parked {
                                connection: self.id,
                                request: id,
                                wire: wire.clone(),
                            },
                        );
                        if calls
                            .send(Call {
                                id: call_id.clone(),
                                name: tool_name,
                                mcp_name,
                                arguments: request
                                    .get_mut("params")
                                    .and_then(|params| params.get_mut("arguments"))
                                    .and_then(Value::as_object_mut)
                                    .map(std::mem::take)
                                    .unwrap_or_default(),
                            })
                            .is_err()
                        {
                            state.parked.shift_remove(&call_id);
                        }
                        return None;
                    }
                    tool_result("Felan is not accepting tool calls.", true)
                } else {
                    tool_result(&format!("Unknown tool: {name}"), true)
                }
            }
            _ => {
                return Some(response(
                    id,
                    "error",
                    json!({"code": -32601, "message": "Method not found"}),
                ));
            }
        };
        Some(response(id, "result", result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{session_files::catalog, test_support::*};
    use felan_models::Tool;

    async fn post(socket: &mut BufReader<UnixStream>, request: &Value) {
        let mut envelope = json!({"jsonrpc": "2.0"});
        envelope
            .as_object_mut()
            .unwrap()
            .extend(request.as_object().unwrap().clone());
        let line = felan_json::to_string(&envelope) + "\n";
        socket.get_mut().write_all(line.as_bytes()).await.unwrap();
    }
    async fn receive(socket: &mut BufReader<UnixStream>) -> Value {
        let mut line = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            socket.read_line(&mut line),
        )
        .await
        .unwrap()
        .unwrap();
        felan_json::parse(&line).unwrap()
    }

    #[tokio::test]
    async fn original_bridge_requests() {
        let root = temp();
        let rt = runtime(root.path());
        let mut server = Bridge::start(rt.as_ref()).unwrap();
        let socket = server.socket().to_owned();
        server.set_tools(
            catalog(vec![Tool {
                name: "some-tool".into(),
                description: "Fixture tool".into(),
                parameters: json!({"type":"object", "properties":{}}),
                constrained_sampling: None,
            }])
            .unwrap(),
        );
        let mut client = BufReader::new(UnixStream::connect(&socket).await.unwrap());
        for row in cases(include_str!("../cases/tool-bridge.json")) {
            let name = row["name"].as_str().unwrap();
            if name == "removed" {
                server.close().await.unwrap();
                assert_eq!(!socket.exists(), row["removed"]);
                return;
            }
            if name == "approved" {
                server.listen();
            }
            post(&mut client, &row["request"]).await;
            if row.get("pending").is_some() {
                let call = tokio::time::timeout(std::time::Duration::from_secs(5), server.next())
                    .await
                    .unwrap();
                if name == "cancelled" {
                    post(&mut client, &row["notification"]).await;
                    post(&mut client, &json!({"id":9,"method":"ping"})).await;
                    assert_eq!(receive(&mut client).await["id"], 9);
                } else {
                    byte_eq(&json!(call.arguments), &row["arguments"], name);
                    assert_eq!(call.name, "some-tool");
                }
                assert_eq!(
                    server
                        .shared
                        .state
                        .lock()
                        .unwrap()
                        .parked
                        .contains_key(&call.id),
                    row["pending"],
                    "{name}"
                );
                let text = row["reply"]["text"].as_str().unwrap_or("late");
                let is_error = row["reply"]["isError"].as_bool().unwrap_or(false);
                assert_eq!(
                    server.reply(&call.id, text, is_error),
                    row["replied"],
                    "{name}"
                );
                if row.get("repeated").is_some() {
                    assert_eq!(
                        server.reply(&call.id, text, is_error),
                        row["repeated"],
                        "{name}"
                    );
                }
            }
            if let Some(expected) = row.get("response") {
                byte_eq(&receive(&mut client).await, expected, name);
            }
        }
        panic!("the recorded bridge never closed");
    }
}
