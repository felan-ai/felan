use std::time::Duration;

pub(crate) async fn reset_time(seconds: f64) -> Option<String> {
    if seconds == 0.0 || seconds.is_nan() {
        return None;
    }
    let ms = (seconds * 1000.0).trunc();
    if ms.abs() > 8_640_000_000_000_000.0 {
        return Some("Invalid Date".into());
    }
    let seconds = (ms as i64).div_euclid(1000);
    let mut cmd = tokio::process::Command::new("/bin/date");
    // The system tool applies the host time zone and honors TZ on both supported platforms.
    if cfg!(target_os = "macos") {
        cmd.args(["-r", &seconds.to_string()]);
    } else {
        cmd.args(["-d", &format!("@{seconds}")]);
    }
    let output = tokio::time::timeout(
        Duration::from_secs(10),
        cmd.arg("+%H:%M:%S")
            .env("LC_ALL", "C")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return Some("Invalid Date".into());
    }
    let time = std::str::from_utf8(&output.stdout).ok()?.trim_end();
    let (hour, rest) = time.split_once(':')?;
    let hour = hour.parse::<u8>().ok()?;
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default();
    let locale = locale
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .replace('-', "_");
    let period = match (locale.as_str(), hour < 12) {
        ("en_CA", true) => "a.m.",
        ("en_CA", false) => "p.m.",
        ("en_AU", true) => "am",
        ("en_AU", false) => "pm",
        ("" | "C" | "POSIX" | "en" | "en_US", true) => "AM",
        ("" | "C" | "POSIX" | "en" | "en_US", false) => "PM",
        ("ja" | "ja_JP", _) => return Some(format!("{hour}:{rest}")),
        _ => return Some(time.to_owned()),
    };
    let hour = if hour % 12 == 0 { 12 } else { hour % 12 };
    Some(format!("{hour}:{rest} {period}"))
}
