#![cfg(unix)]
use felan_runtime::*;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
fn slaves() -> Vec<PathBuf> {
    let mut out = vec![];
    for entry in fs::read_dir("/proc/self/fd").unwrap() {
        let f = entry.unwrap().path();
        if fs::read_link(&f).is_ok_and(|p| {
            p.parent() == Some(Path::new("/dev/pts"))
                && p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .bytes()
                    .all(|c| c.is_ascii_digit())
        }) {
            out.push(f)
        }
    }
    out.sort();
    out
}
async fn run(r: &dyn AgentRuntimeTerminals, cmd: &str, options: &TerminalOptions) -> Value {
    let h = r.start_shell(cmd, options).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(15), async {
        let mut offset = 0;
        loop {
            let s = h
                .read(
                    offset,
                    &ProcessReadOptions {
                        wait_ms: 1000,
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            offset = s.next_offset;
            if !s.running {
                let tail = h
                    .read(
                        0,
                        &ProcessReadOptions {
                            max_bytes: Some(80),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap()
                    .output;
                break json!([
                    offset,
                    s.exit_code,
                    tail.iter().map(|b| format!("{b:02x}")).collect::<String>()
                ]);
            }
        }
    })
    .await;
    h.dispose().await.unwrap();
    result.unwrap()
}
#[cfg_attr(target_os = "linux", tokio::test)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
async fn retains_complete_output_and_closes_close_on_exec_slave_descriptors() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if !manifest
        .join("../../original/packages/agent-core/dist/host-agent-runtime.js")
        .is_file()
    {
        eprintln!("skipping PTY comparison: agent-core dist is missing");
        return;
    }
    let cmd = "exec node -e \"process.stdout.write('old line\\n'.repeat(40000)+'last-one\\nlast-two 🌍\\n',()=>{process.exitCode=7})\"";
    let expected = match Command::new("node")
        .arg(manifest.join("tests/linux-pty.mjs"))
        .arg(cmd)
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("FELAN_AGENT_DIR", dir.path())
        .env("TMPDIR", dir.path())
        .output()
    {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping PTY comparison: node is missing");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    assert!(
        expected.status.success(),
        "{}",
        String::from_utf8_lossy(&expected.stderr)
    );
    let reference = felan_json::parse(std::str::from_utf8(&expected.stdout).unwrap()).unwrap();
    let before = slaves();
    let host = HostAgentRuntime::new(
        dir.path(),
        HostAgentRuntimeOptions::new(dir.path(), dir.path()),
    )
    .unwrap();
    let api = host.terminals().unwrap();
    let opt = TerminalOptions {
        process: ShellProcessOptions {
            login: Some(false),
            shell_flavor: ShellFlavor::Posix,
            ..Default::default()
        },
        ..Default::default()
    };
    let a = run(api, cmd, &opt).await;
    let b = run(api, cmd, &opt).await;
    let (c, d) = tokio::join!(run(api, cmd, &opt), run(api, cmd, &opt));
    let h = api.start_shell("exec sleep 30", &opt).await.unwrap();
    let flags = slaves()
        .iter()
        .filter(|p| !before.contains(p))
        .map(|p| {
            let data =
                fs::read_to_string(Path::new("/proc/self/fdinfo").join(p.file_name().unwrap()))
                    .unwrap();
            let flag = data.lines().find_map(|s| s.strip_prefix("flags:")).unwrap();
            u64::from_str_radix(flag.trim(), 8).unwrap() & 0o2000000 != 0
        })
        .collect::<Vec<_>>();
    h.dispose().await.unwrap();
    h.dispose().await.unwrap();
    assert_eq!(json!([[a, b, c, d], flags, before == slaves()]), reference);
}
