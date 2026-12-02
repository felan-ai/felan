use crate::prompt::trim;
use felan_runtime::{AgentRuntime, ListFilesOptions};
use ignore::gitignore::GitignoreBuilder;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
use yaml_rust2::{Yaml, YamlLoader};

pub(crate) fn frontmatter(raw: &str) -> Result<(Yaml, String), String> {
    let s = raw
        .strip_prefix('\u{feff}')
        .unwrap_or(raw)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let Some(end) = s
        .strip_prefix("---")
        .and_then(|v| v.find("\n---"))
        .map(|i| i + 3)
    else {
        return Ok((Yaml::Null, s));
    };
    let yaml = s.get(4..end).unwrap_or("");
    let docs = YamlLoader::load_from_str(yaml).map_err(|e| e.to_string())?;
    if docs.len() > 1 {
        return Err("Source contains multiple documents".into());
    }
    Ok((
        docs.into_iter().next().unwrap_or(Yaml::Null),
        trim(&s[end + 4..]).into(),
    ))
}
#[derive(Default)]
pub struct Resources {
    pub skills: Vec<Value>,
    pub diagnostics: Vec<Value>,
}
impl Resources {
    fn warn(&mut self, path: &Path, msg: &str) {
        self.diagnostics
            .push(json!({"type":"warning","message":msg,"path":path}));
    }
    async fn file(&mut self, rt: &dyn AgentRuntime, path: &Path, known: &mut HashSet<PathBuf>) {
        let key = if let Some(files) = rt.files() {
            files
                .canonical_path(path)
                .await
                .unwrap_or_else(|_| path.into())
        } else {
            path.to_owned()
        };
        if known.contains(&key) {
            return;
        }
        let declared = path.file_name().is_some_and(|s| s == "SKILL.md");
        let bytes = match rt.read_file(path, &Default::default()).await {
            Ok(b) => b,
            Err(e) => {
                self.warn(path, &e.to_string());
                return;
            }
        };
        let yaml = match frontmatter(&String::from_utf8_lossy(&bytes)) {
            Ok((yaml, _)) => yaml,
            Err(e) => {
                if declared {
                    self.warn(path, &e);
                }
                return;
            }
        };
        let Some(desc) = yaml["description"].as_str().filter(|s| !trim(s).is_empty()) else {
            if declared {
                self.warn(path, "description is required");
            }
            return;
        };
        let len = desc.encode_utf16().count();
        if len > 1024 {
            self.warn(
                path,
                &format!("description exceeds 1024 characters ({len})"),
            );
        }
        let dir = path.parent().unwrap_or(path);
        let name = yaml["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| dir.file_name().and_then(|s| s.to_str()).unwrap_or(""));
        let len = name.encode_utf16().count();
        if len > 64 {
            self.warn(path, &format!("name exceeds 64 characters ({len})"));
        }
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            self.warn(
                path,
                "name contains invalid characters (must be lowercase a-z, 0-9, hyphens only)",
            );
        }
        if name.starts_with('-') || name.ends_with('-') {
            self.warn(path, "name must not start or end with a hyphen");
        }
        if name.contains("--") {
            self.warn(path, "name must not contain consecutive hyphens");
        }
        if let Some(old) = self.skills.iter().find(|s| s["name"] == name) {
            self.diagnostics.push(json!({"type":"collision","message":format!("name \"{name}\" collision"),"path":path,"collision":{"resourceType":"skill","name":name,"winnerPath":old["filePath"],"loserPath":path}}));
            return;
        }
        known.insert(key);
        self.skills.push(json!({"name":name,"description":desc,"filePath":path,"baseDir":dir,"sourceInfo":{"path":path,"source":"local","scope":"temporary","origin":"top-level","baseDir":dir},"disableModelInvocation":yaml["disable-model-invocation"].as_bool()==Some(true)}));
    }
}
pub async fn load_skills(rt: &dyn AgentRuntime, paths: &[PathBuf]) -> Resources {
    let mut result = Resources::default();
    let mut known = HashSet::new();
    let opt = ListFilesOptions {
        include_directories: true,
        include_other: true,
        ..Default::default()
    };
    for p in paths {
        let p = rt.cwd().join(p);
        let Ok(list) = rt.list_files(&p, &opt).await else {
            if p.extension().is_some_and(|s| s == "md") {
                result.file(rt, &p, &mut known).await;
            } else {
                result.warn(&p, "skill path does not exist");
            }
            continue;
        };
        let mut dirs = vec![(p.clone(), list, true)];
        let mut rules = GitignoreBuilder::new(&p);
        let mut visited = HashSet::new();
        while let Some((dir, list, root)) = dirs.pop() {
            let real = if let Some(files) = rt.files() {
                files
                    .canonical_path(&dir)
                    .await
                    .unwrap_or_else(|_| dir.clone())
            } else {
                dir.clone()
            };
            if !visited.insert(real) {
                continue;
            }
            let relative = dir.strip_prefix(&p).unwrap_or(&dir);
            for filename in [".gitignore", ".ignore", ".fdignore"] {
                if let Ok(bytes) = rt.read_file(&dir.join(filename), &Default::default()).await {
                    for line in String::from_utf8_lossy(&bytes)
                        .lines()
                        .filter(|l| !trim(l).is_empty() && !trim(l).starts_with('#'))
                    {
                        let (prefix, pat) = line.strip_prefix('!').map_or(("", line), |s| ("!", s));
                        let pat = pat.strip_prefix('/').unwrap_or(pat);
                        let pat = if relative.as_os_str().is_empty() {
                            pat.to_string()
                        } else {
                            format!("{}/{pat}", relative.display())
                        };
                        let _ = rules.add_line(None, &format!("{prefix}{pat}"));
                    }
                }
            }
            let Ok(ig) = rules.build() else {
                continue;
            };
            let file = dir.join("SKILL.md");
            if list.iter().any(|e| e == Path::new("SKILL.md"))
                && !ig.matched(&file, false).is_ignore()
            {
                result.file(rt, &file, &mut known).await;
                continue;
            }
            let mut work = vec![];
            for entry in list {
                let name = entry.to_string_lossy();
                if name.starts_with('.') || name == "node_modules" {
                    continue;
                }
                let child = dir.join(&entry);
                match rt.list_files(&child, &opt).await {
                    Ok(list) if !ig.matched(&child, true).is_ignore() => {
                        work.push((child, list, false))
                    }
                    Err(_)
                        if root
                            && entry.extension().is_some_and(|s| s == "md")
                            && !ig.matched(&child, false).is_ignore() =>
                    {
                        result.file(rt, &child, &mut known).await
                    }
                    _ => (),
                }
            }
            dirs.extend(work.into_iter().rev());
        }
    }
    result
}
