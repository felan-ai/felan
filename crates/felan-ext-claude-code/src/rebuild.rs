use crate::logging::iso_timestamp;
use felan_extension::Result;
use indexmap::IndexSet;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub(crate) struct RebuildOutcome {
    pub(crate) resume: Option<String>,
    pub(crate) integrity_warnings: Vec<IntegrityWarning>,
}

pub(crate) struct IntegrityWarning {
    pub(crate) message: String,
    pub(crate) path: PathBuf,
}

pub(crate) fn rebuild(
    history: Vec<Value>,
    cwd: &Path,
    model: Option<&str>,
    previous_session_id: Option<&str>,
    force_rotate: bool,
    claude_dir: Option<&Path>,
) -> Result<RebuildOutcome> {
    rebuild_with_clock(
        history,
        cwd,
        model,
        previous_session_id,
        force_rotate,
        claude_dir,
        || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_millis() as u64)
        },
    )
}

fn rebuild_with_clock(
    history: Vec<Value>,
    cwd: &Path,
    model: Option<&str>,
    previous_session_id: Option<&str>,
    force_rotate: bool,
    claude_dir: Option<&Path>,
    now: impl FnOnce() -> u64,
) -> Result<RebuildOutcome> {
    let normalized = normalized_project_path(cwd);
    let project_key = normalized_project_path(Path::new(&normalized));
    let directory = claude_project_dir(claude_dir, &project_key)?;
    // The ID comes from a CLI event. Never use an unvalidated value as a path component.
    let previous = previous_session_id.filter(|id| id.len() == 36 && Uuid::try_parse(id).is_ok());
    let attachments =
        previous.and_then(|id| read_attachments(&directory.join(format!("{id}.jsonl"))));
    let preserved = previous.filter(|_| !force_rotate);
    let session_id = preserved.map_or_else(|| Uuid::new_v4().to_string(), str::to_owned);
    let path = directory.join(format!("{session_id}.jsonl"));
    if preserved.is_some() {
        ignore_missing(fs::remove_file(&path))
            .map_err(|error| fs_message("unlink", &path, &error))?;
        let companion = directory.join(&session_id);
        remove_companion(&companion).map_err(|error| fs_message("rm", &companion, &error))?;
    }

    let repaired = repair_tool_pairing(history);
    let mut placed = place_attachments(attachments, &repaired);
    let mut transcript = Transcript {
        session_id: &session_id,
        cwd: &normalized,
        slug: slug(),
        next_timestamp: now(),
        parent_uuid: None,
        records: Vec::new(),
    };
    let model = model.filter(|model| !model.is_empty());
    for (index, message) in repaired.into_iter().enumerate() {
        transcript.add_message(message, model)?;
        if let Some(attachments) = placed.remove(&index) {
            for attachment in attachments {
                transcript.add("attachment", Some(attachment), None, None);
            }
        }
    }

    if !transcript.records.is_empty() {
        fs::create_dir_all(&directory).map_err(|error| fs_message("mkdir", &directory, &error))?;
        save(&path, &transcript.records)?;
    }
    let integrity_warnings = verify_written_session(&path, &session_id, transcript.records.len());
    Ok(RebuildOutcome {
        resume: Some(session_id),
        integrity_warnings,
    })
}

fn normalized_project_path(path: &Path) -> String {
    let real = fs::canonicalize(if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    });
    let path = real.as_deref().unwrap_or(path).to_string_lossy();
    #[cfg(windows)]
    let path = if let Some(tail) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{tail}").into()
    } else if let Some(tail) = path.strip_prefix(r"\\?\") {
        tail.to_owned().into()
    } else {
        path
    };
    normalize_nfc(&path)
}

fn claude_project_dir(claude_dir: Option<&Path>, project: &str) -> Result<PathBuf> {
    let claude_dir = claude_dir
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from))
        .or_else(|| std::env::home_dir().map(|home| home.join(".claude")))
        .ok_or("Could not find the Claude Code configuration directory")?;
    Ok(claude_dir.join("projects").join(project_path_hash(project)))
}

fn project_path_hash(project: &str) -> String {
    let mut sanitized = String::new();
    let mut hash = 0i32;
    let mut length = 0;
    for unit in project.encode_utf16() {
        if length < 200 {
            sanitized.push(if unit < 128 && (unit as u8).is_ascii_alphanumeric() {
                char::from(unit as u8)
            } else {
                '-'
            });
        }
        length += 1;
        hash = hash.wrapping_mul(31).wrapping_add(i32::from(unit));
    }
    if length > 200 {
        sanitized.push('-');
        let mut value = hash.unsigned_abs();
        let mut digits = [0; 7];
        let mut start = digits.len();
        loop {
            start -= 1;
            digits[start] = b"0123456789abcdefghijklmnopqrstuvwxyz"[(value % 36) as usize];
            value /= 36;
            if value == 0 {
                break;
            }
        }
        sanitized.extend(digits[start..].iter().copied().map(char::from));
    }
    sanitized
}

fn synthetic_result(id: &str) -> Value {
    json!({"type":"tool_result","tool_use_id":id,"content":"[no tool result recorded]","is_error":true})
}

fn repair_tool_pairing(messages: Vec<Value>) -> Vec<Value> {
    let mut repaired = Vec::with_capacity(messages.len());
    let mut pending = IndexSet::<String>::new();
    for mut message in messages {
        if message["role"] == "assistant" {
            flush_pending(&mut repaired, &mut pending);
            if let Some(blocks) = message["content"].as_array() {
                pending.extend(
                    blocks
                        .iter()
                        .filter(|block| block["type"] == "tool_use")
                        .filter_map(|block| block["id"].as_str().map(str::to_owned)),
                );
            }
            repaired.push(message);
            continue;
        }
        let content = &mut message["content"];
        if pending.is_empty() && !has_tool_results(content) {
            repaired.push(message);
            continue;
        }
        let input = match content.take() {
            Value::Array(blocks) => blocks,
            Value::String(text) if !text.is_empty() => vec![json!({"type":"text","text":text})],
            _ => Vec::new(),
        };
        let mut provided = IndexSet::new();
        let kept = input
            .into_iter()
            .filter(|block| {
                if block["type"] != "tool_result" {
                    true
                } else if let Some(id) = block["tool_use_id"]
                    .as_str()
                    .filter(|id| pending.contains(*id))
                {
                    provided.insert(id.to_owned());
                    true
                } else {
                    false
                }
            })
            .collect::<Vec<_>>();
        let mut blocks = pending
            .drain(..)
            .filter(|id| !provided.contains(id))
            .map(|id| synthetic_result(&id))
            .collect::<Vec<_>>();
        blocks.extend(kept);
        if blocks.is_empty() {
            if repaired.is_empty() {
                repaired.push(json!({"role":"user","content":[{"type":"text","text":"[orphaned tool result removed]"}]}));
            }
        } else {
            *content = Value::Array(blocks);
            repaired.push(message);
        }
    }
    flush_pending(&mut repaired, &mut pending);
    repaired
}

fn flush_pending(messages: &mut Vec<Value>, pending: &mut IndexSet<String>) {
    if !pending.is_empty() {
        let results: Vec<_> = pending.drain(..).map(|id| synthetic_result(&id)).collect();
        messages.push(json!({"role":"user","content":results}));
    }
}

fn has_tool_results(content: &Value) -> bool {
    content
        .as_array()
        .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "tool_result"))
}

fn prompt_text(content: &Value) -> Option<String> {
    if let Some(text) = content.as_str() {
        return (!text.is_empty()).then(|| text.to_owned());
    }
    let blocks = content.as_array()?;
    let mut has_text = false;
    let mut parts = Vec::new();
    for block in blocks {
        match block["type"].as_str() {
            Some("tool_result") => return None,
            Some("text") => {
                if let Some(text) = block.get("text").filter(|text| truthy(text)) {
                    has_text = true;
                    parts.push(js_string(Some(text)));
                }
            }
            Some("image") => (),
            _ => parts.push(format!("[{}]", js_string(block.get("type")))),
        }
    }
    has_text.then(|| parts.join("\n"))
}

struct CarriedAttachment {
    ordinal: usize,
    attachment: Value,
}

struct Attachments {
    prompts: Vec<String>,
    files: Vec<CarriedAttachment>,
}

fn read_attachments(path: &Path) -> Option<Attachments> {
    let bytes = fs::read(path).ok()?;
    let contents = String::from_utf8_lossy(&bytes);
    let mut prompts = Vec::new();
    let mut files = Vec::new();
    let mut ordinal_by_uuid = HashMap::new();
    for line in jsonl_lines(&contents) {
        let mut record = felan_json::parse(line).ok()?;
        if record.is_null() {
            return None;
        }
        let id = record["uuid"].as_str().map(str::to_owned);
        if record["type"] == "user" {
            let content = &record["message"]["content"];
            if !has_tool_results(content)
                && content
                    .as_array()
                    .is_some_and(|blocks| blocks.iter().any(Value::is_null))
            {
                return None;
            }
            if let Some(text) = prompt_text(content) {
                ordinal_by_uuid.insert(id, prompts.len());
                prompts.push(text);
            }
        } else if record["type"] == "attachment"
            && record.get("parentUuid") != Some(&Value::Null)
            && let Some(&ordinal) =
                ordinal_by_uuid.get(&record["parentUuid"].as_str().map(str::to_owned))
        {
            ordinal_by_uuid.insert(id, ordinal);
            if record["attachment"]["type"] == "file" {
                files.push(CarriedAttachment {
                    ordinal,
                    attachment: record["attachment"].take(),
                });
            }
        }
    }
    Some(Attachments { prompts, files })
}

fn place_attachments(
    attachments: Option<Attachments>,
    messages: &[Value],
) -> HashMap<usize, Vec<Value>> {
    let mut placed = HashMap::<_, Vec<_>>::new();
    if let Some(Attachments { prompts, files }) =
        attachments.filter(|items| !items.files.is_empty())
    {
        let candidates: Vec<_> = messages
            .iter()
            .enumerate()
            .filter(|(_, message)| message["role"] == "user")
            .filter_map(|(index, message)| {
                prompt_text(&message["content"]).map(|text| (index, text))
            })
            .collect();
        for item in files {
            if let Some((index, text)) = candidates.get(item.ordinal)
                && text == &prompts[item.ordinal]
            {
                placed.entry(*index).or_default().push(item.attachment);
            }
        }
    }
    placed
}

struct Transcript<'a> {
    session_id: &'a str,
    cwd: &'a str,
    slug: String,
    next_timestamp: u64,
    parent_uuid: Option<String>,
    records: Vec<Value>,
}

impl Transcript<'_> {
    fn add(
        &mut self,
        kind: &str,
        attachment: Option<Value>,
        request_id: Option<String>,
        message: Option<Value>,
    ) {
        let uuid = Uuid::new_v4().to_string();
        let mut record = json!({"type":kind});
        if let Some(attachment) = attachment {
            record["attachment"] = attachment;
        }
        record["uuid"] = json!(uuid);
        record["parentUuid"] = json!(self.parent_uuid);
        record["sessionId"] = json!(self.session_id);
        record["timestamp"] = json!(iso_timestamp(self.next_timestamp));
        record["isSidechain"] = json!(false);
        record["cwd"] = json!(self.cwd);
        record["userType"] = json!("external");
        record["version"] = json!("2.1.83");
        record["gitBranch"] = json!("HEAD");
        record["slug"] = json!(self.slug);
        record["entrypoint"] = json!("cli");
        if let Some(request_id) = request_id {
            record["requestId"] = json!(request_id);
        }
        if let Some(message) = message {
            record["message"] = message;
        }
        self.next_timestamp += 1;
        self.parent_uuid = Some(uuid);
        self.records.push(record);
    }

    fn add_message(&mut self, mut message: Value, model: Option<&str>) -> Result<()> {
        let content = message["content"].take();
        if message["role"] == "assistant" {
            let blocks = match content {
                Value::String(text) => vec![json!({"type":"text","text":text})],
                Value::Array(blocks) => blocks,
                _ => {
                    return Err(
                        "Claude Code assistant history requires text or content blocks".into(),
                    );
                }
            };
            let stop = if blocks.iter().any(|block| block["type"] == "tool_use") {
                "tool_use"
            } else {
                "end_turn"
            };
            let payload = json!({
                "id": synthetic_id("msg"), "type":"message", "role":"assistant",
                "model": model.unwrap_or("claude-sonnet-4-6"), "content":blocks, "stop_reason":stop,
                "stop_sequence":null, "usage":{"input_tokens":0,"output_tokens":0}
            });
            self.add("assistant", None, Some(synthetic_id("req")), Some(payload));
        } else if content.is_string() {
            self.add_user(content);
        } else if let Value::Array(blocks) = content {
            let (results, rest): (Vec<_>, Vec<_>) = blocks
                .into_iter()
                .partition(|block| block["type"] == "tool_result");
            if !results.is_empty() {
                self.add_user(Value::Array(results.into_iter().map(tool_result).collect()));
            }
            if !rest.is_empty() {
                self.add_user(Value::Array(rest));
            }
        } else {
            return Err("Claude Code user history requires text or content blocks".into());
        }
        Ok(())
    }

    fn add_user(&mut self, content: Value) {
        self.add(
            "user",
            None,
            None,
            Some(json!({"role":"user","content":content})),
        );
    }
}

fn tool_result(mut block: Value) -> Value {
    let mut result = json!({"type":"tool_result"});
    for key in ["tool_use_id", "content"] {
        if let Some(value) = block
            .as_object_mut()
            .and_then(|block| block.swap_remove(key))
        {
            result[key] = value;
        }
    }
    if truthy(&block["is_error"]) {
        result["is_error"] = json!(true);
    }
    result
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(_) => value.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        _ => true,
    }
}

fn synthetic_id(prefix: &str) -> String {
    format!(
        "{prefix}_syn_{}",
        &Uuid::new_v4().simple().to_string()[..24]
    )
}

fn slug() -> String {
    let adjectives = [
        "ancient", "bold", "bright", "calm", "clever", "cool", "crimson", "daring", "eager",
        "fast", "fierce", "gentle", "golden", "happy", "hidden", "iron", "keen", "lively",
        "mighty", "nimble", "pale", "proud", "quick", "rapid", "sharp", "silent", "smooth",
        "steady", "swift", "vivid", "warm", "wild",
    ];
    let nouns = [
        "arrow", "badge", "beacon", "blade", "brook", "castle", "cedar", "cloud", "comet", "crest",
        "dawn", "drift", "eagle", "ember", "falcon", "flame", "forge", "gale", "grove", "harbor",
        "hawk", "jade", "kettle", "lance", "maple", "marsh", "needle", "oak", "pearl", "pine",
        "ridge", "river", "rune", "sage", "shade", "spark", "stone", "thorn", "tower", "wave",
    ];
    let random = Uuid::new_v4().into_bytes();
    let noun = u32::from_le_bytes([random[0], random[1], random[2], random[3]]);
    format!(
        "{}-{}-{}",
        adjectives[usize::from(random[4]) % adjectives.len()],
        adjectives[usize::from(random[5]) % adjectives.len()],
        nouns[noun as usize % nouns.len()]
    )
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn remove_companion(path: &Path) -> io::Result<()> {
    ignore_missing(match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    })
}

fn save(path: &Path, records: &[Value]) -> Result<()> {
    let write = || -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = BufWriter::new(options.open(path)?);
        for record in records {
            writeln!(file, "{}", felan_json::to_string(record))?;
        }
        file.flush()
    };
    write().map_err(|error| fs_message("open", path, &error))
}

fn jsonl_lines(contents: &str) -> impl Iterator<Item = &str> {
    contents.split('\n').filter(|line| !line.trim_matches(|c: char| {
        matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
    }).is_empty())
}

fn verify_written_session(
    path: &Path,
    expected_id: &str,
    expected_count: usize,
) -> Vec<IntegrityWarning> {
    let warning = |message| {
        vec![IntegrityWarning {
            message,
            path: path.into(),
        }]
    };
    let shown = path.display();
    let stat = match fs::metadata(path) {
        Ok(stat) => stat,
        Err(error) => {
            return warning(format!(
                "file missing after save — path={shown} err={}",
                fs_message("stat", path, &error)
            ));
        }
    };
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return warning(format!(
                "file unreadable — path={shown} size={} err={}",
                stat.len(),
                fs_message("read", path, &error)
            ));
        }
    };
    let contents = String::from_utf8_lossy(&bytes);
    let lines: Vec<_> = jsonl_lines(&contents).collect();
    if lines.len() != expected_count {
        return warning(format!(
            "record count mismatch — expected={expected_count} actual={} path={shown} bytes={}",
            lines.len(),
            contents.encode_utf16().count()
        ));
    }
    let parse = |line: Option<&&str>| -> Result<Value> {
        let Some(&line) = line else {
            return Err("\"undefined\" is not valid JSON".into());
        };
        felan_json::parse(line).map_err(|error| json_error_message(line, &error))
    };
    let compare = || -> Result<Option<String>> {
        let parse_record = |line| -> Result<Value> {
            let record = parse(line)?;
            if record.is_null() {
                Err("Cannot read properties of null (reading 'sessionId')".into())
            } else {
                Ok(record)
            }
        };
        let first = parse_record(lines.first())?;
        let last = parse_record(lines.last())?;
        let first = first.get("sessionId");
        let last = last.get("sessionId");
        if first.and_then(Value::as_str) == Some(expected_id)
            && last.and_then(Value::as_str) == Some(expected_id)
        {
            Ok(None)
        } else {
            Ok(Some(format!(
                "sessionId drift — expected={expected_id} first={} last={}",
                js_string(first),
                js_string(last)
            )))
        }
    };
    match compare() {
        Ok(None) => Vec::new(),
        Ok(Some(message)) => warning(message),
        Err(error) => warning(format!("malformed JSONL — path={shown} err={error}")),
    }
}

fn js_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(Value::String(value)) => value.clone(),
        Some(Value::Object(_)) => "[object Object]".into(),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                if value.is_null() {
                    String::new()
                } else {
                    js_string(Some(value))
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(value) => felan_json::to_string(value),
    }
}

fn fs_message(operation: &str, path: &Path, error: &io::Error) -> String {
    let (code, message) = match error.kind() {
        io::ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        io::ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        io::ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        io::ErrorKind::NotADirectory => ("ENOTDIR", "not a directory"),
        io::ErrorKind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        io::ErrorKind::DirectoryNotEmpty => ("ENOTEMPTY", "directory not empty"),
        _ => return format!("{error}, {operation} '{}'", path.display()),
    };
    if operation == "read" {
        format!("{code}: {message}, {operation}")
    } else {
        format!("{code}: {message}, {operation} '{}'", path.display())
    }
}

fn json_error_message(line: &str, error: &serde_json::Error) -> String {
    if error.is_eof() {
        return "Unexpected end of JSON input".into();
    }
    let byte = error.column().saturating_sub(1);
    let Some(token) = line.get(byte..).and_then(|tail| tail.chars().next()) else {
        return error.to_string();
    };
    if !line.trim_start().starts_with(['{', '[', '"']) && line.encode_utf16().count() <= 20 {
        return format!("Unexpected token '{token}', \"{line}\" is not valid JSON");
    }
    let position = line[..byte].encode_utf16().count();
    let message = error.to_string();
    let reason = if message.starts_with("key must be a string") {
        if line[..byte].trim_end().ends_with(',') {
            "Expected double-quoted property name in JSON"
        } else {
            "Expected property name or '}' in JSON"
        }
    } else if message.starts_with("trailing characters") {
        "Unexpected non-whitespace character after JSON"
    } else {
        return message;
    };
    format!(
        "{reason} at position {position} (line 1 column {})",
        position + 1
    )
}

const HANGUL_FIRST: u32 = 0xac00;
const LEADING_JAMO: u32 = 0x1100;
const VOWEL_JAMO: u32 = 0x1161;
const TRAILING_JAMO: u32 = 0x11a7;
const LEADING_COUNT: u32 = 19;
const VOWEL_COUNT: u32 = 21;
const TRAILING_COUNT: u32 = 28;
const SYLLABLE_COUNT: u32 = LEADING_COUNT * VOWEL_COUNT * TRAILING_COUNT;

#[derive(Default)]
struct NfcTables {
    decompositions: HashMap<char, Vec<char>>,
    compositions: HashMap<(char, char), char>,
    classes: HashMap<char, u8>,
}

static NFC: LazyLock<NfcTables> = LazyLock::new(|| {
    let mut tables = NfcTables::default();
    for line in include_str!("../tests/transcript-rebuild/normalization.txt").lines() {
        let mut parts = line.split(' ');
        let kind = parts.next();
        let mut codes =
            parts.map(|part| u32::from_str_radix(part, 16).expect("recorded NFC scalar"));
        let first = nfc_char(codes.next().expect("NFC entry key"));
        let second = codes.next().expect("NFC entry value");
        match kind {
            Some("d") => {
                let decomposition = std::iter::once(second).chain(codes).map(nfc_char).collect();
                tables.decompositions.insert(first, decomposition);
            }
            Some("c") => {
                let result = nfc_char(codes.next().expect("NFC composition result"));
                tables
                    .compositions
                    .insert((first, nfc_char(second)), result);
            }
            Some("r") => {
                tables.classes.insert(first, second as u8);
            }
            _ => unreachable!("unknown recorded NFC entry type"),
        }
    }
    tables
});

fn nfc_char(code: u32) -> char {
    char::from_u32(code).expect("recorded or algorithmic Unicode scalar")
}

fn compose_hangul(first: char, second: char) -> Option<char> {
    let first = u32::from(first);
    let second = u32::from(second);
    let l = first.wrapping_sub(LEADING_JAMO);
    let v = second.wrapping_sub(VOWEL_JAMO);
    if l < LEADING_COUNT && v < VOWEL_COUNT {
        return Some(nfc_char(
            HANGUL_FIRST + (l * VOWEL_COUNT + v) * TRAILING_COUNT,
        ));
    }
    let syllable = first.wrapping_sub(HANGUL_FIRST);
    let t = second.wrapping_sub(TRAILING_JAMO);
    (syllable < SYLLABLE_COUNT
        && syllable.is_multiple_of(TRAILING_COUNT)
        && (1..TRAILING_COUNT).contains(&t))
    .then(|| nfc_char(first + t))
}

fn normalize_nfc(path: &str) -> String {
    if path.is_ascii() {
        return path.to_owned();
    }
    let mut decomposed = Vec::new();
    for c in path.chars() {
        let syllable = u32::from(c).wrapping_sub(HANGUL_FIRST);
        if syllable < SYLLABLE_COUNT {
            let lv = syllable / TRAILING_COUNT;
            decomposed.push(nfc_char(LEADING_JAMO + lv / VOWEL_COUNT));
            decomposed.push(nfc_char(VOWEL_JAMO + lv % VOWEL_COUNT));
            let t = syllable % TRAILING_COUNT;
            if t != 0 {
                decomposed.push(nfc_char(TRAILING_JAMO + t));
            }
        } else if let Some(parts) = NFC.decompositions.get(&c) {
            decomposed.extend_from_slice(parts);
        } else {
            decomposed.push(c);
        }
    }

    let rank = |c: &char| NFC.classes.get(c).copied().unwrap_or(0);
    let mut start = 0;
    for index in 0..decomposed.len() {
        if rank(&decomposed[index]) == 0 {
            decomposed[start..index].sort_by_key(rank);
            start = index + 1;
        }
    }
    decomposed[start..].sort_by_key(rank);

    let mut composed = Vec::with_capacity(decomposed.len());
    let mut starter = None;
    let mut previous_class = 0;
    for c in decomposed {
        let class = rank(&c);
        if let Some(index) = starter
            && (previous_class == 0 || previous_class < class)
            && let Some(combined) = compose_hangul(composed[index], c)
                .or_else(|| NFC.compositions.get(&(composed[index], c)).copied())
        {
            composed[index] = combined;
        } else {
            if class == 0 {
                starter = Some(composed.len());
            }
            composed.push(c);
            previous_class = class;
        }
    }
    composed.into_iter().collect()
}

#[cfg(test)]
#[path = "../tests/transcript-rebuild/replay.rs"]
mod tests;
