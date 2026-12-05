use crate::js_trim;
use felan_extension::Result;
use felan_runtime::{AgentRuntime, FileReadOptions};
use std::path::{Component, Path, PathBuf};

pub async fn load_output_style_instructions(
    runtime: &dyn AgentRuntime,
    agent_dir: &str,
    path: &str,
) -> Result<String> {
    if path.contains('\0') {
        return Err("outputStyle.instructionsFile must not contain NUL bytes".into());
    }
    let resolved = if path.starts_with("~/") {
        PathBuf::from(path)
    } else {
        let path = Path::new(path);
        let joined = if path.is_absolute() {
            path.to_owned()
        } else {
            if js_trim(agent_dir).is_empty() {
                return Err("outputStyle.instructionsFile requires an agent directory".into());
            }
            Path::new(agent_dir).join(path)
        };
        let absolute = std::path::absolute(joined).map_err(|error| error.to_string())?;
        let mut normalized = PathBuf::new();
        for component in absolute.components() {
            match component {
                Component::CurDir => (),
                Component::ParentDir => {
                    normalized.pop();
                }
                component => normalized.push(component),
            }
        }
        normalized
    };
    let bytes = runtime
        .read_file(&resolved, &FileReadOptions::default())
        .await
        .map_err(|error| {
            let path = resolved.display();
            if error.code().as_deref() == Some("ENOENT") {
                format!("outputStyle.instructionsFile not found: {path}")
            } else {
                format!("outputStyle.instructionsFile could not be read: {path}: {error}")
            }
        })?;
    let text = String::from_utf8_lossy(&bytes);
    let text = js_trim(&text);
    if text.is_empty() {
        return Err(format!(
            "outputStyle.instructionsFile is empty: {}",
            resolved.display()
        ));
    }
    Ok(text.into())
}
