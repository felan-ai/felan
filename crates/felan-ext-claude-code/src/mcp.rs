use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex};
use tokio::sync::oneshot;

pub(crate) const NAME: &str = "custom-tools";
pub(crate) const TIMEOUT_MS: u64 = 604_800_000;

#[derive(Default)]
pub(crate) struct Mailbox(Mutex<MailState>);
#[derive(Default)]
struct MailState {
    calls: HashMap<String, (String, oneshot::Sender<Value>)>,
    delivered: HashMap<String, Value>,
    parked: bool,
    discarded: bool,
}

impl Mailbox {
    fn take(&self, id: &str, name: &str) -> oneshot::Receiver<Value> {
        let mut state = self.0.lock().unwrap();
        let (send, receive) = oneshot::channel();
        if let Some(result) = state.delivered.remove(id) {
            let _ = send.send(result);
        } else if !state.discarded {
            state.calls.insert(id.into(), (name.into(), send));
        }
        receive
    }

    pub(crate) fn deliver(&self, result: &Value) {
        let Some(id) = result["toolCallId"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        let mut state = self.0.lock().unwrap();
        let mut reply = json!({"content":result["content"]});
        if let Some(is_error) = result.get("isError") {
            reply["isError"] = is_error.clone();
        }
        if let Some((_, call)) = state.calls.remove(id) {
            let _ = call.send(reply);
        } else {
            state.delivered.insert(id.into(), reply);
        }
    }

    pub(crate) fn parked(&self, parked: bool) -> bool {
        let mut state = self.0.lock().unwrap();
        state.parked = parked;
        state.discarded
    }

    pub(crate) fn was_discarded(&self) -> bool {
        self.0.lock().unwrap().discarded
    }

    pub(crate) fn answered(&self, message: &Value) -> Vec<String> {
        if message["type"] != "user" {
            return Vec::new();
        }
        let Some(content) = message["message"]["content"].as_array() else {
            return Vec::new();
        };
        let mut state = self.0.lock().unwrap();
        let mut names = Vec::new();
        for block in content.iter().filter(|b| b["type"] == "tool_result") {
            let Some(id) = block["tool_use_id"].as_str() else {
                continue;
            };
            if let Some((name, _)) = state.calls.remove(id) {
                names.push(name);
            }
        }
        if !names.is_empty() && state.parked {
            state.discarded = true;
            release(
                &mut state,
                "Claude Code stopped waiting for a tool call; this query was discarded.",
            );
            names
        } else {
            Vec::new()
        }
    }

    pub(crate) fn release(&self, message: &str) {
        release(&mut self.0.lock().unwrap(), message);
    }
}

fn release(state: &mut MailState, text: &str) {
    for (_, (_, call)) in state.calls.drain() {
        let _ = call.send(json!({"content":[{"type":"text","text":text}]}));
    }
    state.delivered.clear();
}

fn catalog(tools: &[Value]) -> Result<Value, String> {
    let mut list = Vec::with_capacity(tools.len());
    for tool in tools {
        let name = tool["name"].as_str().unwrap_or_default();
        let schema = &tool["parameters"];
        if schema["type"] != "object" {
            let rendered = tool
                .get("parameters")
                .map_or_else(|| "undefined".into(), felan_json::to_string);
            return Err(format!(
                "{name}: MCP tool parameters must be an object schema, got {rendered}"
            ));
        }
        let (schema, note) = flatten(schema);
        let description = [note.as_deref(), tool["description"].as_str()]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        list.push(json!({"name":name,"description":description,"inputSchema":schema}));
    }
    Ok(json!({"tools":list}))
}

fn flatten(schema: &Value) -> (Value, Option<String>) {
    let keys: Vec<_> = ["anyOf", "oneOf", "allOf"]
        .into_iter()
        .filter(|k| schema.get(k).is_some())
        .collect();
    if keys.is_empty() {
        return (schema.clone(), None);
    }
    let branches = |key| {
        schema[key].as_array().into_iter().flatten().map(|branch| {
            branch["$ref"]
                .as_str()
                .and_then(|path| {
                    let (kind, name) = path.strip_prefix("#/")?.split_once('/')?;
                    if !matches!(kind, "$defs" | "definitions")
                        || name.is_empty()
                        || name.contains('/')
                    {
                        return None;
                    }
                    schema[kind].get(name).filter(|v| v.is_object())
                })
                .unwrap_or(branch)
        })
    };
    let mut properties = serde_json::Map::new();
    for source in std::iter::once(schema).chain(keys.iter().flat_map(|key| branches(*key))) {
        for (k, v) in source["properties"].as_object().into_iter().flatten() {
            properties.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    let mut required = indexmap::IndexSet::new();
    for source in std::iter::once(schema).chain(branches("allOf")) {
        required.extend(
            source["required"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        );
    }
    let mut flat = schema.as_object().cloned().unwrap_or_default();
    for key in &keys {
        flat.shift_remove(*key);
    }
    flat.insert("type".into(), "object".into());
    flat.insert("properties".into(), Value::Object(properties));
    if required.is_empty() {
        flat.shift_remove("required");
    } else {
        flat.insert(
            "required".into(),
            json!(required.into_iter().collect::<Vec<_>>()),
        );
    }
    let note = if keys.contains(&"oneOf") || keys.contains(&"anyOf") {
        let (key, rule) = if keys.contains(&"oneOf") {
            ("oneOf", "exactly one")
        } else {
            ("anyOf", "at least one")
        };
        let groups: indexmap::IndexSet<_> = branches(key)
            .filter_map(|b| {
                if let Some(required) = b["required"]
                    .as_array()
                    .filter(|v| !v.is_empty() && v.iter().all(Value::is_string))
                {
                    return Some(
                        required
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
                b["properties"]
                    .as_object()
                    .filter(|v| !v.is_empty())
                    .map(|v| v.keys().map(String::as_str).collect::<Vec<_>>().join(", "))
            })
            .collect();
        if groups.is_empty() {
            format!(
                "Input constraint: Provide parameters for {rule} of the documented parameter groups (flattened from a JSON Schema {key})."
            )
        } else {
            format!(
                "Input constraint: Provide parameters for {rule} of: {}.",
                groups
                    .iter()
                    .map(|x| format!("({x})"))
                    .collect::<Vec<_>>()
                    .join(" or ")
            )
        }
    } else {
        "Input constraint: all listed parameters apply together (flattened from a JSON Schema allOf).".into()
    };
    (Value::Object(flat), Some(note))
}

#[cfg(unix)]
mod unix {
    use super::*;
    use crate::lines::Lines;
    use std::{
        io,
        path::{Path, PathBuf},
        sync::Arc,
    };
    use tokio::{
        io::{AsyncWrite, AsyncWriteExt},
        net::{UnixListener, UnixStream},
        task::{JoinHandle, JoinSet},
    };

    const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
    const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
    pub(crate) struct Bridge {
        pub(crate) config: Value,
        task: JoinHandle<()>,
        _directory: tempfile::TempDir,
    }

    impl Bridge {
        pub(crate) fn start(tools: &[Value], mailbox: Arc<Mailbox>) -> Result<Self, String> {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            Self::for_exe(tools, mailbox, &exe)
        }

        pub(super) fn for_exe(
            tools: &[Value],
            mailbox: Arc<Mailbox>,
            exe: &Path,
        ) -> Result<Self, String> {
            // Both shipped programs serve the bridge themselves. A test binary cannot, and uses the helper.
            if exe
                .file_name()
                .is_some_and(|name| name == "felan" || name == "felan-daemon")
            {
                return Self::with_shim(
                    tools,
                    mailbox,
                    exe,
                    Some(crate::CLAUDE_CODE_MCP_ENTRY_ARG),
                );
            }
            let path = exe.with_file_name("felan-claude-mcp");
            #[cfg(test)]
            let path = exe
                .ancestors()
                .find(|p| p.ends_with("debug") || p.ends_with("release"))
                .map_or(path, |dir| dir.join("felan-claude-mcp"));
            if !path.is_file() {
                return Err("The felan-claude-mcp executable must be installed beside Felan to use tools with Claude Code.".into());
            }
            Self::with_shim(tools, mailbox, &path, None)
        }

        pub(super) fn with_shim(
            tools: &[Value],
            mailbox: Arc<Mailbox>,
            program: &Path,
            mode: Option<&str>,
        ) -> Result<Self, String> {
            let tools = Arc::new(catalog(tools)?);
            let mut temp = std::env::temp_dir();
            if temp
                .join("felan-cc-mcp-XXXXXX/0.sock")
                .as_os_str()
                .as_encoded_bytes()
                .len()
                >= 100
            {
                temp = PathBuf::from("/tmp");
            }
            use std::os::unix::fs::PermissionsExt;
            let directory = tempfile::Builder::new()
                .prefix("felan-cc-mcp-")
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir_in(temp)
                .map_err(|e| e.to_string())?;
            let socket = directory.path().join("0.sock");
            let listener = UnixListener::bind(&socket).map_err(|e| e.to_string())?;
            let mut args = Vec::new();
            if let Some(mode) = mode {
                args.push(json!(mode));
            }
            args.push(json!(socket));
            let config = json!({"mcpServers":{NAME:{"type":"stdio","command":program,"args":args,"timeout":TIMEOUT_MS}}});
            let task = tokio::spawn(serve(listener, tools, mailbox));
            Ok(Self {
                config,
                task,
                _directory: directory,
            })
        }
    }

    impl Drop for Bridge {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn serve(listener: UnixListener, catalog: Arc<Value>, mailbox: Arc<Mailbox>) {
        let mut clients = JoinSet::new();
        loop {
            tokio::select! {
                client = listener.accept() => match client {
                    Ok((socket, _)) => { clients.spawn(serve_client(socket, catalog.clone(), mailbox.clone())); }
                    Err(_) => break,
                },
                _ = clients.join_next(), if !clients.is_empty() => {},
            }
        }
    }

    async fn send(
        writer: &mut (impl AsyncWrite + Unpin),
        id: &Value,
        key: &str,
        response: Value,
    ) -> io::Result<()> {
        let mut row = json!({"jsonrpc":"2.0","id":id});
        row[key] = response;
        let mut line = felan_json::to_string(&row);
        line.push('\n');
        writer.write_all(line.as_bytes()).await
    }

    async fn serve_client(
        socket: UnixStream,
        catalog: Arc<Value>,
        mailbox: Arc<Mailbox>,
    ) -> io::Result<()> {
        let (read, mut writer) = socket.into_split();
        let mut lines = Lines::new(read, MAX_LINE_BYTES);
        let mut calls = JoinSet::new();
        let mut pending = HashMap::<String, u64>::new();
        let mut serial = 0;
        let id_key =
            |id: &Value| (id.is_string() || id.is_number()).then(|| felan_json::to_string(id));
        loop {
            tokio::select! {
                row = lines.next() => {
                    let Some(row) = row? else { break };
                    let Ok(row) = felan_json::parse(&String::from_utf8_lossy(&row)) else { continue };
                    if row["jsonrpc"] != "2.0" { continue; }
                    let Some(method) = row["method"].as_str() else { continue };
                    let params = &row["params"];
                    let id = &row["id"];
                    if row.get("id").is_none() && method == "notifications/cancelled" {
                        if let Some(id) = id_key(&params["requestId"]) { pending.remove(&id); }
                        continue;
                    }
                    let Some(key) = id_key(id).filter(|key| !pending.contains_key(key)) else { continue };
                    let (kind, payload) = match method {
                        "initialize" => ("result", json!({"protocolVersion":params["protocolVersion"].as_str().filter(|v| VERSIONS.contains(v)).unwrap_or(VERSIONS[0]),"serverInfo":{"name":NAME,"version":"1.0.0"},"capabilities":{"tools":{}}})),
                        "ping" => ("result", json!({})),
                        "tools/list" => ("result", catalog.as_ref().clone()),
                        "tools/call" => {
                            let name = params["name"].as_str().unwrap_or_default();
                            if !catalog["tools"].as_array().iter().flat_map(|a| a.iter()).any(|t| t["name"] == name) {
                                ("error", json!({"code":-32602,"message":format!("Unknown tool: {name}")}))
                            } else if let Some(tool_id) = params["_meta"]["claudecode/toolUseId"].as_str() {
                                serial += 1;
                                pending.insert(key.clone(), serial);
                                let call = mailbox.take(tool_id, name);
                                let id = id.clone();
                                calls.spawn(async move { (key, serial, id, call.await.ok()) });
                                continue;
                            } else {
                                ("error", json!({"code":-32602,"message":format!("{name}: tools/call is missing _meta[\"claudecode/toolUseId\"] — cannot pair the result with its tool call")}))
                            }
                        }
                        _ => ("error", json!({"code":-32601,"message":"Method not found"})),
                    };
                    send(&mut writer, id, kind, payload).await?;
                }
                completed = calls.join_next(), if !calls.is_empty() => {
                    if let Some(Ok((key, serial, id, result))) = completed && pending.get(&key) == Some(&serial) {
                        pending.remove(&key);
                        if let Some(result) = result { send(&mut writer, &id, "result", result).await?; }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(crate) use unix::Bridge;

#[cfg(not(unix))]
pub(crate) struct Bridge {
    pub(crate) config: Value,
}
#[cfg(not(unix))]
impl Bridge {
    pub(crate) fn start(tools: &[Value], mailbox: std::sync::Arc<Mailbox>) -> Result<Self, String> {
        let _ = (catalog(tools), mailbox.take("", ""), NAME, TIMEOUT_MS);
        Err("Claude Code in Felan supports macOS and Linux only.".into())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{unix::Bridge, *};
    use crate::lines::Lines;
    use std::{
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        sync::Arc,
    };
    use tokio::{io::AsyncWriteExt, net::UnixStream};

    #[tokio::test]
    async fn original_mcp_socket_matrix() {
        let recorded = felan_json::parse(include_str!("../tests/cli-mcp.json")).unwrap();
        let mailbox = Arc::new(Mailbox::default());
        let bridge = Bridge::with_shim(
            recorded["tools"].as_array().unwrap(),
            mailbox.clone(),
            Path::new("unused"),
            None,
        )
        .unwrap();
        let config = &bridge.config["mcpServers"][NAME];
        assert_eq!(config["type"], recorded["type"]);
        assert_eq!(config["timeout"], recorded["timeout"]);
        let path = PathBuf::from(config["args"][0].as_str().unwrap());
        let directory = path.parent().unwrap();
        assert_eq!(
            std::fs::metadata(directory).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let (reader, mut writer) = UnixStream::connect(&path).await.unwrap().into_split();
        let mut lines = Lines::new(reader, 16 * 1024 * 1024);
        for step in recorded["cases"].as_array().unwrap() {
            if let Some(request) = step.get("request") {
                let mut wire = felan_json::to_string(request);
                wire.push('\n');
                writer.write_all(wire.as_bytes()).await.unwrap();
            } else if let Some(deliver) = step.get("deliver") {
                assert!(
                    mailbox
                        .0
                        .lock()
                        .unwrap()
                        .calls
                        .contains_key(deliver["toolCallId"].as_str().unwrap())
                );
                mailbox.deliver(deliver);
            } else if let Some(expected) = step.get("response") {
                let wire = lines.next().await.unwrap().unwrap();
                assert_eq!(
                    String::from_utf8(wire).unwrap(),
                    felan_json::to_string(expected)
                );
            }
        }
        drop(bridge);
        assert!(!directory.exists());
        assert!(lines.next().await.unwrap().is_none());
    }

    #[tokio::test]
    #[ignore = "requires a separately built felan binary via FELAN_MCP_TEST_BIN"]
    async fn felan_internal_mcp_lists_tools() {
        use std::{process::Stdio, time::Duration};
        use tokio::{io::AsyncReadExt, process::Command};

        let exe = PathBuf::from(std::env::var_os("FELAN_MCP_TEST_BIN").unwrap());
        assert!(exe.is_absolute());
        let recorded = felan_json::parse(include_str!("../tests/cli-mcp.json")).unwrap();
        let bridge = Bridge::for_exe(
            recorded["tools"].as_array().unwrap(),
            Arc::new(Mailbox::default()),
            &exe,
        )
        .unwrap();
        let config = &bridge.config["mcpServers"][NAME];
        assert_eq!(config["command"], json!(exe));
        let cases = recorded["cases"].as_array().unwrap();
        let index = cases
            .iter()
            .position(|step| step["request"]["method"] == "tools/list")
            .unwrap();
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let mut child = Command::new(&exe)
            .args(
                config["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|arg| arg.as_str().unwrap()),
            )
            .env_clear()
            .env("HOME", dir.path())
            .env("TMPDIR", dir.path())
            .env("FELAN_AGENT_DIR", dir.path())
            .env("FELAN_DEPENDENCY_INSTALLS", "deny")
            .current_dir(dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let wire = tokio::time::timeout(Duration::from_secs(30), async {
            let mut input = child.stdin.take().unwrap();
            let request = felan_json::to_string(&cases[index]["request"]);
            input
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
            drop(input);
            let mut wire = String::new();
            child
                .stdout
                .take()
                .unwrap()
                .read_to_string(&mut wire)
                .await
                .unwrap();
            assert!(child.wait().await.unwrap().success());
            wire
        })
        .await
        .unwrap();
        assert_eq!(
            wire.trim_end(),
            felan_json::to_string(&cases[index + 1]["response"])
        );
    }
}
