use felan_daemon::{Result, ownership::DaemonOwnership, target::DaemonTarget};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};
pub static REF: LazyLock<Value> =
    LazyLock::new(|| felan_json::parse(include_str!("../reference.json")).unwrap());
pub struct Fixture(pub PathBuf);
impl Fixture {
    pub fn input(&self) -> DaemonTarget {
        let directory = self.0.join("rt");
        DaemonTarget {
            kind: Default::default(),
            namespace_id: "test".into(),
            store_roots: Some(vec![directory.clone()]),
            directory,
        }
    }
    pub fn coord(&self) -> PathBuf {
        self.0.join("coordinator")
    }
    pub fn owner(&self) -> Result<DaemonOwnership> {
        DaemonOwnership::acquire(&self.input(), &self.coord())
    }
}
pub fn isolated(name: &str) -> Option<Fixture> {
    isolated_with_env(name, &[])
}

pub fn isolated_with_env(name: &str, values: &[(&str, &str)]) -> Option<Fixture> {
    if let Some(root) = env::var_os("C3_TEST_FIXTURE") {
        let root = PathBuf::from(root);
        assert_eq!(
            root.parent().unwrap(),
            Path::new("/tmp").canonicalize().unwrap()
        );
        assert!(
            root.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("c3-")
        );
        assert!(root.symlink_metadata().unwrap().is_dir());
        assert_eq!(env::var_os("HOME").unwrap(), root.join("home"));
        assert_eq!(
            env::var_os("FELAN_AGENT_DIR").unwrap(),
            root.join("rt/agent")
        );
        return Some(Fixture(root));
    }
    let dir = tempfile::Builder::new()
        .prefix("c3-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let root = dir.path().canonicalize().unwrap();
    for d in ["home", "tmp"] {
        fs::create_dir(root.join(d)).unwrap();
    }
    let child = Command::new(env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap())
        .env("HOME", root.join("home"))
        .env("TMPDIR", root.join("tmp"))
        .env("FELAN_AGENT_DIR", root.join("rt/agent"))
        // A completed login refreshes the model catalog from the public catalog host unless this is set.
        .env("PI_OFFLINE", "1")
        .env("FELAN_DEPENDENCY_INSTALLS", "deny")
        .env("C3_TEST_FIXTURE", &root)
        .envs(values.iter().copied())
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&child.stdout);
    let err = String::from_utf8_lossy(&child.stderr);
    assert!(
        child.status.success() && out.contains("1 passed"),
        "{out}\n{err}"
    );
    if !err.is_empty() {
        eprint!("{err}");
    }
    None
}
