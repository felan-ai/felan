use std::process::Stdio;

pub async fn open_in_browser(url: &str) -> Result<(), String> {
    if std::env::var_os("FELAN_DAEMON_FIXTURE_HOST_IO").as_deref()
        == Some(std::ffi::OsStr::new("1"))
    {
        return Err("Browser links are unavailable in the isolated fixture.".into());
    }
    let parsed = url::Url::parse(url).map_err(|error| error.to_string())?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err("The URL is not a browser link.".into());
    }
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    tokio::process::Command::new(program)
        .arg(parsed.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}
