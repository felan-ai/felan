use crate::{
    diagnostic,
    installer::{Invocation, join},
};
use felan_extension::Result;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, CancellationToken, ExecOptions, FileReadOptions,
    StorageScope,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;
use uuid::Uuid;

pub(crate) const INPUT_LIMIT: usize = 20 * 1024 * 1024;
const OUTPUT_LIMIT: usize = 10 * 1024 * 1024;
const CACHE: &str = "markitdown/cache";
const STAGING: &str = "markitdown/staging";
pub(crate) const CANCELLED: &str = "MarkItDown conversion was cancelled";
pub(crate) const EXTENSIONS: &[&str] = &[
    ".pdf", ".docx", ".pptx", ".ppt", ".xlsx", ".xls", ".rtf", ".epub", ".msg",
];

pub(crate) fn extension(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .and_then(|name| name.rfind('.').map(|i| name[i..].to_lowercase()))
        .unwrap_or_default()
}

pub(crate) struct Conversion {
    pub path: String,
    pub cache_hit: bool,
    pub markdown: String,
}

fn validate(source: &[u8], ext: &str) -> Result<()> {
    let pdf = source[..source.len().min(1024)].windows(8).any(|s| {
        s.starts_with(b"%PDF-") && s[5].is_ascii_digit() && s[6] == b'.' && s[7].is_ascii_digit()
    });
    if ext == ".pdf" && !pdf {
        return Err("MarkItDown PDF input does not contain a valid %PDF- signature within the first 1024 bytes".into());
    }
    if ext != ".pdf" && pdf {
        return Err("MarkItDown refuses PDF content with a non-PDF extension".into());
    }
    let image = if source.starts_with(b"\x89PNG\r\n\x1a\n") {
        "PNG"
    } else if source.starts_with(b"\xff\xd8\xff") {
        "JPEG"
    } else if source.starts_with(b"GIF87a") || source.starts_with(b"GIF89a") {
        "GIF"
    } else if source.starts_with(b"RIFF") && source.get(8..12) == Some(b"WEBP") {
        "WebP"
    } else if source.starts_with(b"BM") {
        "BMP"
    } else if [b"II*\0", b"II+\0", b"MM\0*", b"MM\0+"]
        .iter()
        .any(|p| source.starts_with(*p))
    {
        "TIFF"
    } else {
        return Ok(());
    };
    Err(format!(
        "MarkItDown intentionally does not handle {image} image content; use Felan's existing image workflow instead"
    ))
}

pub(crate) fn validate_pdf(bytes: &[u8]) -> Result<()> {
    if bytes.len() > INPUT_LIMIT {
        return Err("MarkItDown PDF input exceeds the 20 MiB input limit".into());
    }
    validate(bytes, ".pdf")
}

fn diagnostic(s: &str) -> String {
    diagnostic::clean(s, 1000, "no diagnostic output")
}
pub(crate) fn check(signal: Option<&CancellationToken>) -> Result<()> {
    if signal.is_some_and(CancellationToken::is_cancelled) {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

pub(crate) fn cache_directory(runtime: &dyn AgentRuntime) -> String {
    join(
        &runtime
            .storage(StorageScope::Session)
            .root()
            .to_string_lossy(),
        &[CACHE],
    )
}

pub(crate) async fn document(
    runtime: &dyn AgentRuntime,
    invocation: &Invocation,
    path: &str,
    ext: &str,
    signal: &CancellationToken,
) -> Result<Conversion> {
    let description = diagnostic::json(&Value::String(path.to_owned()));
    let source = runtime
        .read_file(
            Path::new(path),
            &FileReadOptions {
                max_bytes: Some(INPUT_LIMIT),
            },
        )
        .await
        .map_err(|e| {
            format!(
                "MarkItDown cannot read {description} within the 20 MiB input limit: {}",
                diagnostic(&e.to_string())
            )
        })?;
    validate(&source, ext)?;
    convert(
        runtime,
        invocation,
        &source,
        ext,
        &description,
        Some(signal),
    )
    .await
}

fn cache_key(version: &str, ext: &str, source: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(format!("markitdown:{version}\0{ext}\0"));
    digest.update(source);
    hex::encode(digest.finalize())
}

async fn cache(
    runtime: &dyn AgentRuntime,
    storage: &dyn AgentRuntimeStorage,
    path: &str,
    relative: &Path,
) -> Option<String> {
    let bytes = runtime
        .read_file(
            Path::new(path),
            &FileReadOptions {
                max_bytes: Some(OUTPUT_LIMIT),
            },
        )
        .await
        .ok()?;
    let markdown = diagnostic::markdown(&bytes);
    if markdown.is_empty() {
        return None;
    }
    if bytes.strip_suffix(b"\n") != Some(markdown.as_bytes()) {
        let mut normalized = markdown.as_bytes().to_vec();
        normalized.push(b'\n');
        storage.write_file(relative, &normalized).await.ok()?;
    }
    Some(markdown)
}

pub(crate) async fn convert(
    runtime: &dyn AgentRuntime,
    invocation: &Invocation,
    source: &[u8],
    ext: &str,
    description: &str,
    signal: Option<&CancellationToken>,
) -> Result<Conversion> {
    check(signal)?;
    let hash = cache_key(&invocation.version, ext, source);
    let storage = runtime.storage(StorageScope::Session);
    let root = storage.root().to_string_lossy();
    let relative = format!("{CACHE}/{hash}.md");
    let relative = Path::new(&relative);
    let path = join(&root, &[&relative.to_string_lossy()]);
    if let Some(markdown) = cache(runtime, storage, &path, relative).await {
        check(signal)?;
        return Ok(Conversion {
            path,
            cache_hit: true,
            markdown,
        });
    }
    let _ = storage.remove(relative, false).await;
    tokio::try_join!(
        storage.mkdir(Path::new(CACHE), true),
        storage.mkdir(Path::new(STAGING), true)
    )
    .map_err(|e| e.to_string())?;
    let nonce = Uuid::new_v4();
    let input = format!("{STAGING}/{hash}.{nonce}{ext}");
    let output = format!("{STAGING}/{hash}.{nonce}.md");
    let staged = async {
        storage
            .write_file(Path::new(&input), source)
            .await
            .map_err(|e| e.to_string())?;
        check(signal)?;
        let output_path = join(&root, &[&output]);
        let mut args = invocation.args.clone();
        args.extend(["-o".into(), output_path.clone(), join(&root, &[&input])]);
        let result = runtime
            .exec(
                &invocation.command,
                &args,
                &ExecOptions {
                    cwd: Some(runtime.cwd().into()),
                    timeout: Some(60_000),
                    max_output_bytes: Some(64 * 1024),
                    signal: signal.cloned(),
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        check(signal)?;
        if result.killed {
            return Err("conversion exceeded the 60-second limit".into());
        }
        if result.code != 0 {
            let message = if result.stderr.is_empty() {
                result.stdout
            } else {
                result.stderr
            };
            return Err(format!(
                "converter exited with code {}: {}",
                result.code,
                diagnostic(&message)
            ));
        }
        let output = runtime
            .read_file(
                Path::new(&output_path),
                &FileReadOptions {
                    max_bytes: Some(OUTPUT_LIMIT),
                },
            )
            .await
            .map_err(|e| format!("conversion output is missing or exceeds 10 MiB: {e}"))?;
        let mut markdown = diagnostic::markdown(&output);
        if markdown.is_empty() {
            return Err("converter returned no document text".into());
        }
        markdown.push('\n');
        if markdown.len() > OUTPUT_LIMIT {
            return Err("conversion output exceeds 10 MiB after sanitization".into());
        }
        storage
            .write_file(relative, markdown.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        markdown.pop();
        Ok(Conversion {
            path,
            cache_hit: false,
            markdown,
        })
    }
    .await
    .map_err(|e: String| {
        if signal.is_some_and(CancellationToken::is_cancelled) {
            CANCELLED.into()
        } else {
            format!(
                "MarkItDown could not convert {description}: {}",
                diagnostic(&e)
            )
        }
    });
    let _ = tokio::join!(
        storage.remove(Path::new(&input), false),
        storage.remove(Path::new(&output), false)
    );
    staged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_paths_and_versioned_bytes() {
        let recorded = felan_json::parse(include_str!("../tests/bytes/recorded.json")).unwrap();
        for row in recorded["paths"].as_array().unwrap() {
            let ext = extension(row["path"].as_str().unwrap());
            assert_eq!(row["extension"], ext);
            assert_eq!(row["allowed"], EXTENSIONS.contains(&ext.as_str()));
        }
        for row in recorded["bytes"].as_array().unwrap() {
            let bytes = |key: &str| serde_json::from_value::<Vec<u8>>(row[key].clone()).unwrap();
            assert_eq!(diagnostic::markdown(&bytes("output")), row["markdown"]);
            let key = cache_key(row["version"].as_str().unwrap(), ".pdf", &bytes("source"));
            assert_eq!(format!("/session/{CACHE}/{key}.md"), row["cachePath"]);
        }
    }

    #[test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    fn live_bytes_oracle() {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bytes/generate.mjs");
        match std::process::Command::new("node").arg(script).status() {
            Ok(status) => assert!(status.success()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("Skipping live MarkItDown bytes oracle: node is missing.")
            }
            Err(e) => panic!("{e}"),
        }
    }
}
