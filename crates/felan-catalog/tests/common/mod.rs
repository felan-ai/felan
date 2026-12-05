use std::{io::ErrorKind, path::Path, process::Command};

pub fn node(script: &str) -> Option<String> {
    let dir = tempfile::tempdir_in(if cfg!(windows) {
        std::env::temp_dir()
    } else {
        "/tmp".into()
    })
    .unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(script);
    let output = Command::new("node")
        .arg(path)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir.path())
        .env("TMPDIR", dir.path())
        .env("FELAN_AGENT_DIR", dir.path().join("agent"))
        .output();
    let output = match output {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            eprintln!("Skipping {script}: node is missing.");
            return None;
        }
        result => result.unwrap(),
    };
    if output.status.code() == Some(77) {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        return None;
    }
    assert!(
        output.status.success(),
        "{script}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(String::from_utf8(output.stdout).unwrap())
}
