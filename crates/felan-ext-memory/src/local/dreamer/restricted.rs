use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use felan_agent::{AgentTool, AgentToolResult, ToolUpdate};
use felan_extension::{RegisteredTool, ToolMetadata};
use felan_models::Tool;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, CancellationToken, Error, ExecOptions, ExecResult, FileKind,
    FileReadOptions, FileWriteOptions, ListFilesOptions, Logger, Result, RuntimeKind, ShellOptions,
    StorageScope,
};
use serde_json::{Value, json};

use crate::{
    local::lock::{files, inspect, resolve},
    validation::is_safe_memory_path,
};

pub(super) struct MemoryRuntime {
    base: Arc<dyn AgentRuntime>,
    cwd: PathBuf,
}

impl MemoryRuntime {
    pub(super) fn new(base: Arc<dyn AgentRuntime>, cwd: PathBuf) -> Self {
        Self { base, cwd }
    }

    async fn allowed(&self, path: &Path, write: bool) -> Result<PathBuf> {
        if path.as_os_str().as_encoded_bytes().contains(&0) {
            return Err(Error::message("Memory dream path contains a NUL byte"));
        }
        let absolute = resolve(&self.cwd, path);
        let relative = absolute
            .strip_prefix(&self.cwd)
            .ok()
            .filter(|path| !path.as_os_str().is_empty())
            .ok_or_else(|| Error::message("Memory dream path escapes the staging directory"))?;
        if !(relative.starts_with(".memory") || !write && relative.starts_with(".dreaming/input")) {
            return Err(Error::message(
                "Memory dream path is outside the staged memory inputs",
            ));
        }
        let fs = files(self.base.as_ref())?;
        let mut current = self.cwd.clone();
        for part in relative {
            current.push(part);
            let Some(info) = inspect(fs, &current).await? else {
                break;
            };
            if info.kind == FileKind::Symlink {
                return Err(Error::message("Memory dream paths cannot include symlinks"));
            }
        }
        Ok(absolute)
    }
}

#[async_trait]
impl AgentRuntime for MemoryRuntime {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        &self.cwd
    }
    fn logger(&self) -> &dyn Logger {
        self.base.logger()
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        self.base.storage(scope)
    }

    async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> Result<ExecResult> {
        let blocked = || {
            Error::message("Memory dream runtime does not permit process execution outside grep")
        };
        let marker = args
            .iter()
            .position(|arg| arg == "--")
            .ok_or_else(blocked)?;
        if command != "rg"
            || options.cwd.is_some()
            || marker < 3
            || marker + 3 != args.len()
            || args[..3] != ["--line-number", "--color=never", "--hidden"]
        {
            return Err(blocked());
        }
        let mut flags = args[3..marker].iter();
        while let Some(flag) = flags.next() {
            match flag.as_str() {
                "--ignore-case" | "--fixed-strings" => (),
                "--glob" if flags.next().is_some() => (),
                "--context"
                    if flags.next().is_some_and(|count| {
                        !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit())
                    }) => {}
                _ => return Err(blocked()),
            }
        }
        let target = &args[marker + 2];
        let mut args = args[..marker + 2].to_vec();
        if target == "." {
            for path in [Path::new(".memory"), Path::new(".dreaming/input")] {
                self.allowed(path, false).await?;
                args.push(path.to_string_lossy().into_owned());
            }
        } else {
            args.push(
                self.allowed(Path::new(target), false)
                    .await?
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        self.base
            .exec(
                command,
                &args,
                &ExecOptions {
                    cwd: Some(self.cwd.clone()),
                    ..options.clone()
                },
            )
            .await
    }

    async fn shell(&self, _: &str, _: &ShellOptions) -> Result<ExecResult> {
        Err(Error::message(
            "Memory dream runtime does not permit shell execution",
        ))
    }

    async fn read_file(&self, path: &Path, options: &FileReadOptions) -> Result<Vec<u8>> {
        self.base
            .read_file(&self.allowed(path, false).await?, options)
            .await
    }

    async fn write_file(
        &self,
        path: &Path,
        content: &[u8],
        options: &FileWriteOptions,
    ) -> Result<()> {
        let path = self.allowed(path, true).await?;
        if path.extension().is_none_or(|ext| ext != "md") {
            return Err(Error::message("Memory dream output must be Markdown"));
        }
        self.base
            .write_file(
                &path,
                content,
                &FileWriteOptions {
                    no_follow: true,
                    ..options.clone()
                },
            )
            .await
    }

    async fn list_files(&self, path: &Path, options: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        if path == Path::new(".") {
            return Ok(vec![".memory".into(), ".dreaming/input".into()]);
        }
        self.base
            .list_files(&self.allowed(path, false).await?, options)
            .await
    }

    async fn mkdir(&self, path: &Path, recursive: bool) -> Result<()> {
        self.base
            .mkdir(&self.allowed(path, true).await?, recursive)
            .await
    }

    async fn remove(&self, path: &Path, recursive: bool) -> Result<()> {
        self.base
            .remove(&self.allowed(path, true).await?, recursive)
            .await
    }

    async fn read_agent_file(&self, _: &Path) -> Result<Vec<u8>> {
        Err(Error::message(
            "Memory dream runtime does not permit agent file access",
        ))
    }
    fn get_environment_variable(&self, _: &str) -> Result<Option<String>> {
        Ok(None)
    }
}

struct RemoveMemoryPage {
    runtime: Arc<dyn AgentRuntime>,
    definition: Tool,
}

#[async_trait]
impl AgentTool for RemoveMemoryPage {
    fn declaration(&self) -> &Tool {
        &self.definition
    }
    fn label(&self) -> &str {
        "Remove Memory Page"
    }
    async fn execute(
        &self,
        _: &str,
        args: Value,
        _: &CancellationToken,
        _: &ToolUpdate<'_>,
    ) -> std::result::Result<AgentToolResult, String> {
        let blocked = || {
            "remove_memory_page only removes individual Markdown content pages under .memory/pages"
                .to_owned()
        };
        let raw = args["path"].as_str().ok_or_else(blocked)?;
        if raw.contains('\0') {
            return Err("Memory page path contains a NUL byte".into());
        }
        let path = resolve(self.runtime.cwd(), Path::new(raw));
        let path = path
            .strip_prefix(self.runtime.cwd())
            .map_err(|_| blocked())?;
        let memory = path
            .strip_prefix(".memory")
            .ok()
            .and_then(Path::to_str)
            .ok_or_else(blocked)?;
        if !memory.starts_with("pages/")
            || memory.to_ascii_lowercase().ends_with("/index.md")
            || !is_safe_memory_path(memory)
        {
            return Err(blocked());
        }
        self.runtime
            .read_file(
                path,
                &FileReadOptions {
                    max_bytes: Some(256 * 1024),
                },
            )
            .await
            .map_err(|error| error.to_string())?;
        self.runtime
            .remove(path, false)
            .await
            .map_err(|error| error.to_string())?;
        Ok(serde_json::Map::from_iter([
            (
                "content".into(),
                json!([{"type":"text","text":format!("Removed {}", path.display())}]),
            ),
            ("details".into(), json!({"path":path})),
        ]))
    }
}

pub(super) fn remove_tool(runtime: Arc<dyn AgentRuntime>) -> RegisteredTool {
    RegisteredTool {
        source: "@felan-ai/ext-memory".into(),
        tool: Arc::new(RemoveMemoryPage { runtime, definition: Tool {
            name: "remove_memory_page".into(),
            constrained_sampling: None,
            description: "Delete one staged Markdown content page under .memory/pages. Root files, area indexes, directories, and files outside staged memory cannot be removed.".into(),
            parameters: json!({"type":"object","required":["path"],"properties":{"path":{"type":"string","minLength":1,"maxLength":4096,"description":"Path to an individual Markdown page under .memory/pages"}},"additionalProperties":false}),
        }}),
        metadata: ToolMetadata { prompt_snippet: Some("Delete an obsolete staged memory content page".into()), ..Default::default() },
    }
}
