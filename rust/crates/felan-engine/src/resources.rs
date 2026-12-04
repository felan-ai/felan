use crate::prompt::trim;
use felan_runtime::{AgentRuntime, ListFilesOptions};
use ignore::gitignore::GitignoreBuilder;
use indexmap::IndexMap;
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
#[derive(Clone, Copy)]
pub enum LocalSkillScope {
    Project,
    User,
}
impl LocalSkillScope {
    fn name(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::User => "user",
        }
    }
}
impl Resources {
    fn warn(&mut self, path: &Path, msg: &str) {
        self.diagnostics
            .push(json!({"type":"warning","message":msg,"path":path}));
    }
    async fn file(
        &mut self,
        rt: &dyn AgentRuntime,
        path: &Path,
        known: &mut HashSet<PathBuf>,
        scope: &str,
    ) {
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
        self.skills.push(json!({"name":name,"description":desc,"filePath":path,"baseDir":dir,"sourceInfo":{"path":path,"source":"local","scope":scope,"origin":"top-level","baseDir":dir},"disableModelInvocation":yaml["disable-model-invocation"].as_bool()==Some(true)}));
    }
}
pub async fn load_skills(rt: &dyn AgentRuntime, paths: &[PathBuf]) -> Resources {
    load_scoped_skills(rt, paths, &IndexMap::new()).await
}

pub(crate) async fn load_scoped_skills(
    rt: &dyn AgentRuntime,
    paths: &[PathBuf],
    scopes: &IndexMap<PathBuf, LocalSkillScope>,
) -> Resources {
    let mut result = Resources::default();
    let mut known = HashSet::new();
    let opt = ListFilesOptions {
        include_directories: true,
        include_other: true,
        ..Default::default()
    };
    for path in paths {
        let root = rt.cwd().join(path);
        let scope = scopes.get(&root).map_or("temporary", |s| s.name());
        let mut scan = SkillDirectory {
            rt,
            root: &root,
            scope,
            rules: GitignoreBuilder::new(&root),
            ancestors: HashSet::new(),
            known: &mut known,
            result: &mut result,
            options: &opt,
        };
        match rt.list_files(&root, &opt).await {
            Ok(entries) => scan.visit(root.clone(), entries, true).await,
            Err(_) if markdown(&root) => result.file(rt, &root, &mut known, scope).await,
            Err(_) => result.warn(&root, "skill path does not exist"),
        }
    }
    result
}

fn markdown(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|s| s.as_encoded_bytes().ends_with(b".md"))
}

async fn is_file(rt: &dyn AgentRuntime, path: &Path) -> bool {
    use felan_runtime::FileKind;
    let Some(files) = rt.files() else {
        return rt.list_files(path, &Default::default()).await.is_err();
    };
    match files.inspect(path).await.map(|info| info.kind) {
        Ok(FileKind::File) => true,
        Ok(FileKind::Symlink) => match files.canonical_path(path).await {
            Ok(path) => files
                .inspect(&path)
                .await
                .is_ok_and(|info| info.kind == FileKind::File),
            Err(_) => false,
        },
        _ => false,
    }
}

struct SkillDirectory<'a> {
    rt: &'a dyn AgentRuntime,
    root: &'a Path,
    scope: &'a str,
    rules: GitignoreBuilder,
    ancestors: HashSet<PathBuf>,
    known: &'a mut HashSet<PathBuf>,
    result: &'a mut Resources,
    options: &'a ListFilesOptions,
}
impl SkillDirectory<'_> {
    async fn visit(&mut self, dir: PathBuf, entries: Vec<PathBuf>, root: bool) {
        let real = if let Some(files) = self.rt.files() {
            files
                .canonical_path(&dir)
                .await
                .unwrap_or_else(|_| dir.clone())
        } else {
            dir.clone()
        };
        if !self.ancestors.insert(real.clone()) {
            return;
        }
        self.read_entries(&dir, entries, root).await;
        self.ancestors.remove(&real);
    }

    async fn read_entries(&mut self, dir: &Path, entries: Vec<PathBuf>, root: bool) {
        let relative = dir.strip_prefix(self.root).unwrap_or(dir);
        for filename in [".gitignore", ".ignore", ".fdignore"] {
            if let Ok(bytes) = self
                .rt
                .read_file(&dir.join(filename), &Default::default())
                .await
            {
                for line in String::from_utf8_lossy(&bytes)
                    .lines()
                    .filter(|l| !trim(l).is_empty() && !trim(l).starts_with('#'))
                {
                    let (prefix, pat) = line.strip_prefix('!').map_or(
                        ("", line.strip_prefix("\\!").map_or(line, |_| &line[1..])),
                        |s| ("!", s),
                    );
                    let pat = pat.strip_prefix('/').unwrap_or(pat);
                    let pat = if relative.as_os_str().is_empty() {
                        pat.to_string()
                    } else {
                        format!("{}/{pat}", relative.display())
                    };
                    let _ = self.rules.add_line(None, &format!("{prefix}{pat}"));
                }
            }
        }
        let Ok(ig) = self.rules.build() else {
            return;
        };
        let file = dir.join("SKILL.md");
        if entries.iter().any(|e| e == Path::new("SKILL.md"))
            && !ig.matched(&file, false).is_ignore()
            && is_file(self.rt, &file).await
        {
            self.result
                .file(self.rt, &file, self.known, self.scope)
                .await;
            return;
        }
        for entry in entries {
            let name = entry.to_string_lossy();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            let child = dir.join(&entry);
            match self.rt.list_files(&child, self.options).await {
                Ok(entries) if !ig.matched(&child, true).is_ignore() => {
                    Box::pin(self.visit(child, entries, false)).await;
                }
                Err(_)
                    if root
                        && markdown(&entry)
                        && !ig.matched(&child, false).is_ignore()
                        && is_file(self.rt, &child).await =>
                {
                    self.result
                        .file(self.rt, &child, self.known, self.scope)
                        .await;
                }
                _ => (),
            }
        }
    }
}
