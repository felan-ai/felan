use crate::{
    files::{self, FileResult, absolute, contained, resolve},
    process, shell, terminal, *,
};
use async_trait::async_trait;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{fs, io::AsyncWriteExt, sync::OnceCell};

pub struct LocalRuntimeStorage {
    root: PathBuf,
}
pub fn create_local_runtime_storage(root: impl Into<PathBuf>) -> LocalRuntimeStorage {
    LocalRuntimeStorage { root: root.into() }
}
#[async_trait]
impl AgentRuntimeStorage for LocalRuntimeStorage {
    fn root(&self) -> &Path {
        &self.root
    }
    async fn read_file(&self, p: &Path, o: &FileReadOptions) -> Result<Vec<u8>> {
        files::read(&contained(&self.root, p, true, None).await?, o).await
    }
    async fn write_file(&self, p: &Path, c: &[u8]) -> Result<()> {
        files::write(
            &contained(&self.root, p, true, None).await?,
            c,
            &FileWriteOptions::default(),
        )
        .await
    }
    async fn replace_file(&self, p: &Path, c: &[u8], temporary_prefix: &str) -> Result<()> {
        files::replace(&self.root, p, c, temporary_prefix).await
    }
    async fn append_file(&self, p: &Path, c: &[u8]) -> Result<()> {
        let p = contained(&self.root, p, true, None).await?;
        let mut f = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&p)
            .await
            .at("open", &p)?;
        f.write_all(c).await?;
        Ok(f.flush().await?)
    }
    async fn list_files(&self, p: &Path, o: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        files::list(&contained(&self.root, p, true, None).await?, o).await
    }
    async fn mkdir(&self, p: &Path, r: bool) -> Result<()> {
        files::mkdir(&contained(&self.root, p, true, None).await?, r).await
    }
    async fn remove(&self, p: &Path, r: bool) -> Result<()> {
        files::remove(&contained(&self.root, p, false, None).await?, r).await
    }
}
pub struct HostAgentRuntime {
    cwd: PathBuf,
    host: Option<Host>,
    session: LocalRuntimeStorage,
    agent: LocalRuntimeStorage,
    agent_dir: Option<PathBuf>,
    path_access: PathAccess,
    user_home: Option<PathBuf>,
    logger: Arc<dyn Logger>,
    classifier: Option<Arc<dyn Classifier>>,
    configured_shell: Option<String>,
    posix_shell: OnceCell<std::result::Result<String, String>>,
}
impl HostAgentRuntime {
    pub fn new(cwd: impl AsRef<Path>, options: HostAgentRuntimeOptions) -> Result<Self> {
        let base = std::env::current_dir()?;
        let cwd = absolute(&base, cwd.as_ref(), "Runtime cwd cannot contain NUL bytes")?;
        let storage_root =
            |p: &Path| absolute(&base, p, "Runtime storage root cannot contain NUL bytes");
        let session = create_local_runtime_storage(storage_root(&options.session_storage_root)?);
        let agent = create_local_runtime_storage(storage_root(&options.agent_storage_root)?);
        let agent_dir = options.agent_dir.as_deref().map(storage_root).transpose()?;
        let configured_shell = options.posix_shell.map(|v| v.trim().to_owned());
        if let Some(s) = &configured_shell {
            if s.is_empty() {
                return Err(Error::message("Configured POSIX shell cannot be empty"));
            }
            if s.contains('\0') {
                return Err(Error::message(
                    "Configured POSIX shell cannot contain NUL bytes",
                ));
            }
        }
        Ok(Self {
            cwd,
            session,
            agent,
            agent_dir,
            path_access: options.path_access,
            host: options.host,
            user_home: if options.path_access == PathAccess::Host {
                std::env::home_dir()
            } else {
                None
            },
            logger: options.logger.unwrap_or_else(create_silent_logger),
            classifier: options.classifier,
            configured_shell,
            posix_shell: OnceCell::new(),
        })
    }
    async fn resolved(&self, p: &Path, allow_root: bool) -> Result<PathBuf> {
        if self.path_access == PathAccess::Host {
            return resolve(&self.cwd, p);
        }
        contained(&self.cwd, p, allow_root, None).await
    }
    pub(crate) async fn file_path(&self, p: &Path, allow_root: bool) -> Result<PathBuf> {
        let absolute = resolve(&self.cwd, p)?;
        if self.path_access == PathAccess::Host {
            return Ok(absolute);
        }
        if absolute == self.cwd {
            return self.resolved(p, allow_root).await;
        }
        let parent = absolute.parent().unwrap_or(&absolute);
        let checked = self.resolved(parent, true).await?;
        Ok(absolute
            .file_name()
            .map_or_else(|| checked.clone(), |n| checked.join(n)))
    }
    async fn readable(&self, p: &Path) -> Result<PathBuf> {
        let absolute = resolve(&self.cwd, p)?;
        if self.path_access == PathAccess::Host {
            return Ok(absolute);
        }
        if absolute.starts_with(self.agent.root()) {
            return Err(Error::message(format!(
                "Path is inside agent storage: {}",
                absolute.display()
            )));
        }
        let root = if absolute.starts_with(&self.cwd) {
            &self.cwd
        } else if absolute.starts_with(self.session.root()) {
            self.session.root()
        } else {
            return Err(Error::message(format!(
                "Path escapes runtime root: {}",
                absolute.display()
            )));
        };
        contained(root, &absolute, true, Some(self.agent.root())).await
    }
    async fn posix(&self, cwd: &Path) -> Result<String> {
        self.posix_shell
            .get_or_init(|| self.find_posix_shell(cwd))
            .await
            .clone()
            .map_err(Error::message)
    }
    async fn find_posix_shell(&self, cwd: &Path) -> std::result::Result<String, String> {
        let Some(sh) = &self.configured_shell else {
            return Ok("/bin/sh".into());
        };
        let quoted = cwd.to_string_lossy().replace('\'', "'\\''");
        let args = [
            "-c".into(),
            format!("test -d '{quoted}' && printf '%s\\n' __FELAN_POSIX_SHELL__"),
        ];
        let options = ExecOptions {
            timeout: Some(2000),
            ..Default::default()
        };
        let result = process::capture(sh, &args, cwd, &Environment::new(), &options).await;
        if result
            .is_ok_and(|v| !v.killed && v.code == 0 && v.stdout.trim() == "__FELAN_POSIX_SHELL__")
        {
            return Ok(sh.clone());
        }
        Err(format!(
            "Configured POSIX shell is unavailable or cannot access the runtime cwd: {sh}"
        ))
    }
    async fn shell_process(
        &self,
        command: &str,
        o: &ShellProcessOptions,
    ) -> Result<(String, Vec<String>, PathBuf)> {
        let cwd = self
            .resolved(o.cwd.as_deref().unwrap_or(&self.cwd), true)
            .await?;
        let sh = if o.shell_flavor == ShellFlavor::Posix {
            self.posix(&cwd).await?
        } else {
            o.shell.clone().unwrap_or_else(shell::default_shell)
        };
        let mut args = vec![];
        if o.login.unwrap_or(true) {
            args.push("-l".into())
        }
        args.extend(["-c".into(), command.into()]);
        Ok((sh, args, cwd))
    }
}
#[async_trait]
impl AgentRuntimeProcesses for HostAgentRuntime {
    async fn start_shell(
        &self,
        command: &str,
        o: &ShellProcessOptions,
    ) -> Result<Arc<dyn AgentRuntimeProcess>> {
        let (sh, args, cwd) = self.shell_process(command, o).await?;
        Ok(process::start(&sh, &args, &cwd, &o.env, o.stdin, false)?)
    }
    async fn start_stdio(
        &self,
        command: &str,
        args: &[String],
        o: &StdioProcessOptions,
    ) -> Result<Arc<dyn AgentRuntimeStdioProcess>> {
        let cwd = self
            .resolved(o.cwd.as_deref().unwrap_or(&self.cwd), true)
            .await?;
        Ok(process::start(command, args, &cwd, &o.env, true, true)?)
    }
}
#[async_trait]
impl AgentRuntimeTerminals for HostAgentRuntime {
    async fn start_shell(
        &self,
        cmd: &str,
        o: &TerminalOptions,
    ) -> Result<Arc<dyn AgentRuntimeProcess>> {
        let (sh, args, cwd) = self.shell_process(cmd, &o.process).await?;
        terminal::start(&sh, &args, &cwd, &o.process.env).await
    }
}
#[async_trait]
impl AgentRuntime for HostAgentRuntime {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        &self.cwd
    }
    fn host(&self) -> Option<&Host> {
        self.host.as_ref()
    }
    fn user_home(&self) -> Option<&Path> {
        self.user_home.as_deref()
    }
    fn classifier(&self) -> Option<&dyn Classifier> {
        self.classifier.as_deref()
    }
    fn logger(&self) -> &dyn Logger {
        &*self.logger
    }
    fn processes(&self) -> Option<&dyn AgentRuntimeProcesses> {
        Some(self)
    }
    fn terminals(&self) -> Option<&dyn AgentRuntimeTerminals> {
        Some(self)
    }
    fn private_runtime(&self) -> Option<&dyn AgentRuntimePrivateRuntime> {
        Some(self)
    }
    fn files(&self) -> Option<&dyn RuntimeFiles> {
        Some(self)
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        match scope {
            StorageScope::Session => &self.session,
            StorageScope::Agent => &self.agent,
        }
    }
    async fn exec(&self, command: &str, args: &[String], o: &ExecOptions) -> Result<ExecResult> {
        let cwd = self
            .resolved(o.cwd.as_deref().unwrap_or(&self.cwd), true)
            .await?;
        process::capture(command, args, &cwd, &Environment::new(), o).await
    }
    async fn shell(&self, command: &str, o: &ShellOptions) -> Result<ExecResult> {
        let cwd = self
            .resolved(o.exec.cwd.as_deref().unwrap_or(&self.cwd), true)
            .await?;
        if o.shell_flavor == ShellFlavor::Default {
            return process::capture_default_shell(command, &cwd, o).await;
        }
        let sh = self.posix(&cwd).await?;
        process::capture(&sh, &["-c".into(), command.into()], &cwd, &o.env, &o.exec).await
    }
    async fn read_file(&self, p: &Path, o: &FileReadOptions) -> Result<Vec<u8>> {
        files::read(&self.readable(p).await?, o).await
    }
    async fn write_file(&self, p: &Path, c: &[u8], o: &FileWriteOptions) -> Result<()> {
        let p = if o.no_follow || o.read_only {
            self.file_path(p, true).await?
        } else {
            self.resolved(p, true).await?
        };
        files::write(&p, c, o).await
    }
    async fn list_files(&self, p: &Path, o: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        files::list(&self.readable(p).await?, o).await
    }
    async fn mkdir(&self, p: &Path, r: bool) -> Result<()> {
        files::mkdir(&self.resolved(p, true).await?, r).await
    }
    async fn remove(&self, p: &Path, r: bool) -> Result<()> {
        files::remove(&self.resolved(p, false).await?, r).await
    }
    async fn read_agent_file(&self, p: &Path) -> Result<Vec<u8>> {
        let dir = self.agent_dir.as_deref().ok_or_else(|| Error::System {
            code: "ENOENT".into(),
            message: "Runtime agent directory is unavailable".into(),
        })?;
        files::read(
            &contained(dir, p, true, None).await?,
            &FileReadOptions::default(),
        )
        .await
    }
    fn get_environment_variable(&self, name: &str) -> Result<Option<String>> {
        let mut n = name.bytes();
        if !n
            .next()
            .is_some_and(|c| c == b'_' || c.is_ascii_alphabetic())
            || !n.all(|c| c == b'_' || c.is_ascii_alphanumeric())
        {
            return Err(Error::message("Invalid environment variable name."));
        }
        Ok(std::env::var_os(name).map(|s| s.to_string_lossy().into_owned()))
    }
}
