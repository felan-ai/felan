use felan_extension::{
    ExtensionContext, HostActions, MessageOptions, Result, hooks::CustomMessage,
};
use felan_models::Model;
use felan_runtime::{AgentRuntime, HostAgentRuntime, HostAgentRuntimeOptions, Logger};
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) fn cases(contents: &str) -> Vec<Value> {
    felan_json::parse(contents)
        .unwrap()
        .as_array_mut()
        .map(std::mem::take)
        .unwrap()
}
pub(crate) fn runtime(root: &Path) -> Arc<dyn AgentRuntime> {
    runtime_with_logger(root, None)
}
pub(crate) fn runtime_with_logger(
    root: &Path,
    logger: Option<Arc<dyn Logger>>,
) -> Arc<dyn AgentRuntime> {
    let mut options =
        HostAgentRuntimeOptions::new(root.join("session-storage"), root.join("agent-storage"));
    options.path_access = felan_runtime::PathAccess::Host;
    options.logger = logger;
    Arc::new(HostAgentRuntime::new(root, options).unwrap())
}
pub(crate) fn temp() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("felan-x17-")
        .tempdir_in("/tmp")
        .unwrap()
}
pub(crate) fn fixture(root: &Path, preamble: &str) -> PathBuf {
    let body = include_str!("../cases/agy.sh").split_once('\n').unwrap().1;
    write_exe(root, &format!("#!/bin/sh\n{preamble}\n{body}"))
}
pub(crate) fn write_exe(root: &Path, content: &str) -> PathBuf {
    fs::create_dir_all(root).unwrap();
    let target = root.join("agy");
    fs::write(&target, content).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
    target
}
pub(crate) fn byte_eq(actual: &Value, expected: &Value, name: &str) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected),
        "{name}"
    );
}

pub(crate) struct Actions;
#[async_trait::async_trait]
impl HostActions for Actions {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    fn refresh_tools(&self) -> Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}

pub(crate) async fn node_fixture(rt: &dyn AgentRuntime, root: &Path, script: &str) -> PathBuf {
    let node = crate::cli::find_command(
        "node",
        None,
        rt.get_environment_variable("PATH").unwrap().as_deref(),
        rt.cwd(),
    )
    .await
    .unwrap();
    let path = root.join("fixture.mjs");
    fs::write(&path, script).unwrap();
    let quoted = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let tmp = quoted(root.to_str().unwrap());
    write_exe(
        root,
        &format!(
            "#!/bin/sh\nexec /usr/bin/env -i HOME={tmp} TMPDIR={tmp} {} {} \"$@\"\n",
            quoted(&node),
            quoted(path.to_str().unwrap())
        ),
    )
}
