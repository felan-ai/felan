use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};
use tokio::sync::watch;
static STARTING: LazyLock<Mutex<HashMap<PathBuf, watch::Receiver<()>>>> =
    LazyLock::new(Default::default);
pub(crate) struct Launching(PathBuf, watch::Sender<()>);
impl Launching {
    pub fn begin(key: PathBuf) -> Self {
        let (tx, rx) = watch::channel(());
        STARTING.lock().unwrap().insert(key.clone(), rx);
        Self(key, tx)
    }
    pub fn pending(key: &Path) -> bool {
        STARTING.lock().unwrap().contains_key(key)
    }
    pub async fn wait(key: &Path) {
        let rx = STARTING.lock().unwrap().get(key).cloned();
        if let Some(mut rx) = rx {
            let _ = rx.changed().await;
        }
    }
}
impl Drop for Launching {
    fn drop(&mut self) {
        STARTING.lock().unwrap().remove(&self.0);
        self.1.send_replace(());
    }
}
