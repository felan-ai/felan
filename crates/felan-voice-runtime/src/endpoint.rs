use crate::{VoiceError, VoiceResult, error};
use nix::unistd::geteuid;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    },
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct ControlTarget {
    pub agent_dir: PathBuf,
    pub build: String,
    pub handshake_timeout: std::time::Duration,
}
impl ControlTarget {
    pub fn new(agent_dir: impl Into<PathBuf>, build: impl Into<String>) -> Self {
        Self {
            agent_dir: agent_dir.into(),
            build: build.into(),
            handshake_timeout: std::time::Duration::from_secs(10),
        }
    }
}
#[derive(Clone, Debug)]
pub struct VoiceEndpoint {
    pub path: PathBuf,
    pub directory: PathBuf,
}
pub fn absolute(path: &Path) -> VoiceResult<PathBuf> {
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir().map_err(error)?.join(path)
    };
    if path.as_os_str().as_bytes().contains(&0) {
        return Err(VoiceError(
            "Voice agent directory must not contain NUL.".into(),
        ));
    }
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            other => result.push(other),
        }
    }
    Ok(result)
}
#[derive(Clone, Debug)]
pub struct EndpointLocation {
    pub path: PathBuf,
    pub directory: Option<PathBuf>,
}
pub fn voice_endpoint(agent_dir: &Path) -> VoiceResult<VoiceEndpoint> {
    let endpoint = voice_endpoint_for(agent_dir, std::env::consts::OS, &std::env::temp_dir())?;
    Ok(VoiceEndpoint {
        path: endpoint.path,
        directory: endpoint.directory.unwrap(),
    })
}
pub fn voice_endpoint_for(
    agent_dir: &Path,
    platform: &str,
    temporary: &Path,
) -> VoiceResult<EndpointLocation> {
    let absolute = absolute(agent_dir)?;
    let hash = Sha256::digest(absolute.as_os_str().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if matches!(platform, "win32" | "windows") {
        return Ok(EndpointLocation {
            path: PathBuf::from(format!("\\\\.\\pipe\\felan-voice-{}", &hash[..16])),
            directory: None,
        });
    }
    let limit = if matches!(platform, "darwin" | "macos") {
        103
    } else {
        107
    };
    let mut directory = absolute.join("voice");
    let mut path = directory.join("control.sock");
    if path.as_os_str().len() > limit {
        directory = self::absolute(temporary)?.join(format!("fv-{}", &hash[..16]));
        path = directory.join("c.sock");
        if path.as_os_str().len() > limit {
            return Err(VoiceError(format!(
                "Voice control socket path is too long; use a shorter TMPDIR than {}.",
                temporary.display()
            )));
        }
    }
    Ok(EndpointLocation {
        path,
        directory: Some(directory),
    })
}
pub(crate) fn path_stat(path: &Path) -> VoiceResult<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(stat) => Ok(Some(stat)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(error(e)),
    }
}
pub fn check_voice_directory(directory: &Path, create: bool) -> VoiceResult<bool> {
    if create {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)
            .map_err(error)?;
    }
    let Some(stat) = path_stat(directory)? else {
        return Ok(false);
    };
    let uid = geteuid().as_raw();
    if !stat.is_dir() || stat.uid() != uid || stat.mode() & 0o077 != 0 {
        return Err(VoiceError(format!(
            "Voice control directory must be owner-only and not a symlink: {}",
            directory.display()
        )));
    }
    let mut parent =
        fs::canonicalize(directory.parent().unwrap_or(Path::new("/"))).map_err(error)?;
    loop {
        let stat = fs::symlink_metadata(&parent).map_err(error)?;
        if !stat.is_dir()
            || (stat.uid() != uid && stat.uid() != 0)
            || (stat.mode() & 0o022 != 0 && stat.mode() & 0o1000 == 0)
        {
            return Err(VoiceError(format!(
                "Untrusted voice control directory ancestor: {}",
                parent.display()
            )));
        }
        if !parent.pop() {
            return Ok(true);
        }
    }
}
pub(crate) fn voice_socket_stat(path: &Path) -> VoiceResult<Option<fs::Metadata>> {
    let stat = path_stat(path)?;
    if stat
        .as_ref()
        .is_some_and(|s| !s.file_type().is_socket() || s.uid() != geteuid().as_raw())
    {
        return Err(VoiceError(format!(
            "Voice control endpoint must be an owned Unix socket: {}",
            path.display()
        )));
    }
    Ok(stat)
}
pub(crate) fn missing_listener(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
    )
}
