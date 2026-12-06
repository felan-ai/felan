use crate::contracts::MCP_TOOL_PREFIX;
use felan_extension::Result;
use felan_models::Tool;
use felan_runtime::{AgentRuntime, FileWriteOptions, RuntimeFiles};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path};
use uuid::Uuid;

const TOOL_POLICY: &str = "# Felan tool policy

You are running inside Felan. Felan owns every tool in this session.

- Use only the tools whose names start with `mcp_felan_`.
- Never call a built-in Antigravity tool, such as a file, shell, browser, web, resource, task or subagent tool. Those calls are denied.
- The current directory is an empty scratch directory. Reach the user's project only through the `mcp_felan_` tools, with the paths Felan gives you.
- The instructions below come from Felan. Where they name a tool, such as `bash` or `read`, call it as `mcp_felan_<name>`.";
const TEXT_ONLY_POLICY: &str = "# Felan request

Felan sent you one request to answer with text. You have no tools for it, so do not call any tool. Follow the instructions below and reply with the requested text only.";
const AGENT: &str = "---\nname: felan\ndescription: Felan tool bridge agent.\ntools: []\nmainAgent: true\nsubagent: false\n---\n";
const DENY: [&str; 6] = [
    "command(*)",
    "write_file(*)",
    "read_file(*)",
    "read_url(*)",
    "execute_url(*)",
    "download_url(*)",
];
const MCP_SHIM: &str = include_str!("../helper/mcp-shim.mjs");
const TOOL_HOOK: &str = include_str!("../helper/tool-hook.mjs");

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToolSpec {
    pub name: String,
    pub mcp_name: String,
    pub description: String,
    pub input_schema: Value,
}

pub(crate) fn session_name(id: &str) -> String {
    if (1..=120).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        id.into()
    } else {
        format!("~{}", hex::encode(Sha256::digest(id)))
    }
}

pub(crate) fn catalog(tools: Vec<Tool>) -> Result<Vec<ToolSpec>> {
    let mut names = HashSet::new();
    tools
        .into_iter()
        .map(|tool| {
            let base: String = tool
                .name
                .chars()
                .take(48)
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let mut mcp_name = base.clone();
            for index in 2u64.. {
                if names.insert(mcp_name.clone()) {
                    break;
                }
                let suffix = format!("_{index}");
                mcp_name = format!("{}{suffix}", &base[..base.len().min(48 - suffix.len())]);
            }
            if tool.parameters["type"] != "object" {
                return Err(format!(
                    "Tool {} must have a JSON object schema.",
                    tool.name
                ));
            }
            let mut input_schema = tool.parameters;
            felan_json::order_keys(&mut input_schema);
            Ok(ToolSpec {
                name: tool.name,
                mcp_name,
                description: tool.description,
                input_schema,
            })
        })
        .collect()
}

pub(crate) fn tools_hash(tools: &[ToolSpec]) -> String {
    let data = tools
        .iter()
        .map(|t| (&t.name, &t.mcp_name, &t.description, &t.input_schema))
        .collect::<Vec<_>>();
    let json = felan_json::serialize(&data).expect("tool schema consists of JSON values");
    hex::encode(Sha256::digest(json))
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| "Antigravity paths must be UTF-8.".into())
}
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

async fn write_private(
    rt: &dyn AgentRuntime,
    fs: &dyn RuntimeFiles,
    path: &Path,
    contents: &str,
) -> Result<()> {
    let temp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    rt.write_file(
        &temp,
        contents.as_bytes(),
        &FileWriteOptions {
            exclusive: true,
            no_follow: true,
            ..Default::default()
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    if let Err(error) = fs.move_file(&temp, path).await {
        let _ = rt.remove(&temp, false).await;
        return Err(error.to_string());
    }
    Ok(())
}

pub(crate) async fn write(
    rt: &dyn AgentRuntime,
    dir: &Path,
    socket: &Path,
    tools: &[ToolSpec],
    system: &str,
    text_only: bool,
) -> Result<String> {
    let path = rt.get_environment_variable("PATH").ok().flatten();
    let node =
        crate::cli::find_command("node", None, path.as_deref(), &crate::cli::host_cwd(rt)).await;
    write_with_node(
        rt,
        dir,
        node.as_deref().unwrap_or("node"),
        socket,
        tools,
        system,
        text_only,
    )
    .await
}

async fn write_with_node(
    rt: &dyn AgentRuntime,
    dir: &Path,
    node: &str,
    socket: &Path,
    tools: &[ToolSpec],
    system: &str,
    text_only: bool,
) -> Result<String> {
    let fs = rt
        .files()
        .ok_or("Antigravity requires runtime file support.")?;
    let config_dir = dir.join(".agents");
    let agents_dir = config_dir.join("agents");
    let agent_dir = agents_dir.join("felan");
    for path in [dir, &config_dir, &agents_dir, &agent_dir] {
        fs.ensure_private_directory(path, true)
            .await
            .map_err(|e| e.to_string())?;
    }
    let shim = dir.join("mcp-shim.mjs");
    let hook = dir.join("tool-hook.mjs");
    let policy = if text_only {
        TEXT_ONLY_POLICY
    } else {
        TOOL_POLICY
    };
    let agent = format!("{AGENT}{policy}\n\n{system}");
    let tool_settings = tools
        .iter()
        .map(|t| (t.mcp_name.clone(), json!({"eager": true})))
        .collect::<serde_json::Map<_, _>>();
    let mut mcp = json!({"mcpServers": {"felan": {
        "command": node, "args": [path_text(&shim)?, path_text(socket)?], "timeoutSeconds": -1, "tools": tool_settings,
    }}});
    felan_json::order_keys(&mut mcp);
    let mcp = felan_json::to_string(&mcp);
    let hooks = felan_json::to_string(
        &json!({"felan-tool-policy": {"PreToolUse": [{"matcher": "*", "hooks": [{
            "type": "command", "command": format!("{} {}", shell_quote(node), shell_quote(path_text(&hook)?)), "timeout": 10,
        }]}]}}),
    );
    let names = tools
        .iter()
        .map(|t| format!("{MCP_TOOL_PREFIX}{}", t.mcp_name))
        .collect::<Vec<_>>();
    let allowed = felan_json::to_string(&json!(names));
    let deny = felan_json::to_string(
        &json!({"decision":"deny", "reason":format!("Built-in Antigravity tools are disabled in this session. Use the {MCP_TOOL_PREFIX} tools.")}),
    );
    let hook_contents =
        format!("const allowed = new Set({allowed});\nlet result = {deny};\n{TOOL_HOOK}");
    for (path, contents) in [
        (agent_dir.join("agent.md"), agent.as_str()),
        (config_dir.join("mcp_config.json"), &mcp),
        (config_dir.join("hooks.json"), &hooks),
        (shim, MCP_SHIM),
        (hook, &hook_contents),
    ] {
        write_private(rt, fs, &path, contents).await?;
    }
    Ok(felan_json::to_string(
        &json!({"permissions": {"deny": DENY, "allow":["mcp(felan/*)"]}}),
    ))
}

pub(crate) async fn remove(rt: &dyn AgentRuntime, dir: &Path) -> Result<()> {
    match rt.remove(dir, true).await {
        Err(error) if error.code().as_deref() == Some("ENOENT") => Ok(()),
        result => result.map_err(|error| error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    fn tools(input: &Value) -> Vec<Tool> {
        input
            .as_array()
            .unwrap()
            .iter()
            .map(|t| Tool {
                name: t["name"].as_str().unwrap().into(),
                description: t["description"].as_str().unwrap_or_default().into(),
                parameters: t
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(|| json!({"type":"object", "properties":{}})),
                constrained_sampling: None,
            })
            .collect()
    }

    #[tokio::test]
    async fn original_session_files() {
        let root = temp();
        let rt = runtime(root.path());
        for row in cases(include_str!("../cases/session-files.json")) {
            let name = row["name"].as_str().unwrap();
            let specs = catalog(tools(&row["tools"]));
            match &specs {
                Ok(specs) => byte_eq(&json!({"value":specs}), &row["catalog"], name),
                Err(error) => byte_eq(&json!({"error":error}), &row["catalog"], name),
            }
            let Ok(specs) = specs else { continue };
            assert_eq!(tools_hash(&specs), row["hash"], "{name}");
            let dir = root.path().join(format!("files-{name}'"));
            let socket = root.path().join("fake.sock");
            let input = &row["input"];
            let settings = write_with_node(
                rt.as_ref(),
                &dir,
                input["nodePath"].as_str().unwrap(),
                &socket,
                &specs,
                input["systemPrompt"].as_str().unwrap(),
                input["textOnly"].as_bool().unwrap(),
            )
            .await
            .unwrap();
            assert_eq!(settings, row["settings"]);
            let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            let modes = [".", ".agents", ".agents/agents", ".agents/agents/felan"]
                .map(|d| mode(dir.join(d)));
            assert_eq!(json!(modes), row["modes"]);
            for file in row["files"].as_array().unwrap() {
                let filename = file["file"].as_str().unwrap();
                let path = dir.join(filename);
                assert_eq!(mode(path.clone()), file["mode"]);
                let original_path = dir.to_str().unwrap();
                let contents = fs::read_to_string(path)
                    .unwrap()
                    .replace(original_path, "$SESSION")
                    .replace(&original_path.replace('\'', "'\\''"), "$SESSION")
                    .replace(socket.to_str().unwrap(), "$SOCKET");
                assert_eq!(contents, file["contents"], "{name}/{filename}");
            }
            remove(rt.as_ref(), &dir).await.unwrap();
            assert_eq!(!dir.exists(), row["removed"]);
            remove(rt.as_ref(), &dir).await.unwrap();
        }
    }

    #[tokio::test]
    #[cfg_attr(
        not(feature = "migration"),
        ignore = "needs Node.js to run the generated agy hook"
    )]
    async fn original_hook_decisions() {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        let root = temp();
        let rt = runtime(root.path());
        for row in cases(include_str!("../cases/session-files.json"))
            .into_iter()
            .filter(|row| row.get("hook").is_some())
        {
            let dir = root.path().join(row["name"].as_str().unwrap());
            let specs = catalog(tools(&row["tools"])).unwrap();
            let node = crate::cli::find_command(
                "node",
                None,
                rt.get_environment_variable("PATH").unwrap().as_deref(),
                rt.cwd(),
            )
            .await
            .unwrap();
            write_with_node(
                rt.as_ref(),
                &dir,
                &node,
                &root.path().join("fake.sock"),
                &specs,
                "",
                false,
            )
            .await
            .unwrap();
            for case in row["hook"].as_array().unwrap() {
                let mut proc = Command::new(&node)
                    .arg(dir.join("tool-hook.mjs"))
                    .env_clear()
                    .env("HOME", root.path())
                    .env("TMPDIR", root.path())
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                proc.stdin
                    .take()
                    .unwrap()
                    .write_all(case["input"].as_str().unwrap().as_bytes())
                    .unwrap();
                let output = proc.wait_with_output().unwrap();
                assert!(output.status.success());
                byte_eq(
                    &felan_json::parse(std::str::from_utf8(&output.stdout).unwrap()).unwrap(),
                    &case["expected"],
                    case["input"].as_str().unwrap(),
                );
            }
        }
    }
}
