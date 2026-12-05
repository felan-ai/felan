use crate::*;
use std::{path::Path, time::Duration};
use tokio::{fs, process::Command, time::timeout};
pub(crate) fn default_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
}
pub async fn get_shell_config(custom: Option<&Path>) -> Result<(String, Vec<String>)> {
    let shell = if let Some(p) = custom.filter(|p| !p.as_os_str().is_empty()) {
        if !fs::try_exists(p).await.unwrap_or(false) {
            return Err(Error::message(format!(
                "Custom shell path not found: {}",
                p.display()
            )));
        }
        p.to_string_lossy().into_owned()
    } else if fs::try_exists("/bin/bash").await.unwrap_or(false) {
        "/bin/bash".into()
    } else {
        timeout(
            Duration::from_secs(5),
            Command::new("which")
                .arg("bash")
                .kill_on_drop(true)
                .output(),
        )
        .await
        .ok()
        .and_then(|r| r.ok())
        .filter(|v| v.status.success())
        .and_then(|v| {
            String::from_utf8_lossy(&v.stdout)
                .trim()
                .lines()
                .next()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "sh".into())
    };
    Ok((shell, vec!["-c".into()]))
}
