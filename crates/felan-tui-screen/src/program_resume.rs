use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    path::Path,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

pub const PROGRAM_RESUME_TOKEN_ENV: &str = "OSC7577_TOKEN";

pub struct ProgramResumeCommand<'a> {
    pub argv: &'a [&'a str],
    pub cwd: Option<&'a str>,
}

pub struct ProgramResumeSender<'a> {
    pub token: &'a str,
    pub pid: u32,
    pub time: u64,
}

pub fn take_program_resume_token(env: &mut BTreeMap<OsString, OsString>) -> Option<String> {
    env.remove(OsStr::new(PROGRAM_RESUME_TOKEN_ENV))?
        .into_string()
        .ok()
        .filter(|s| !s.is_empty())
}

pub fn format_program_resume(
    command: &ProgramResumeCommand<'_>,
    sender: &ProgramResumeSender<'_>,
) -> Option<String> {
    let program = command.argv.first()?;
    let bare = !program.is_empty() && !program.starts_with('-') && !program.contains(['/', '\\']);
    if !bare && !Path::new(program).is_absolute()
        || command.argv.len() > 64
        || !command.argv.iter().all(|arg| reportable_text(arg))
        || command
            .cwd
            .is_some_and(|cwd| !Path::new(cwd).is_absolute() || !reportable_text(cwd))
    {
        return None;
    }
    if command.argv.iter().map(|arg| arg.len()).sum::<usize>() + command.cwd.map_or(0, str::len)
        > 2048
    {
        return None;
    }
    let mut pairs = String::from("argv=");
    for (index, arg) in command.argv.iter().enumerate() {
        if index > 0 {
            pairs.push(',');
        }
        STANDARD.encode_string(arg, &mut pairs);
    }
    if let Some(cwd) = command.cwd {
        pairs.push_str(":cwd=");
        STANDARD.encode_string(cwd, &mut pairs);
    }
    let report = format_report(&pairs, sender);
    (report.len() <= 2048).then_some(report)
}

pub fn format_program_resume_clear(sender: &ProgramResumeSender<'_>) -> String {
    format_report("clear=1", sender)
}

fn reportable_text(text: &str) -> bool {
    !text
        .chars()
        .any(|c| matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}'))
}

fn format_report(pairs: &str, sender: &ProgramResumeSender<'_>) -> String {
    let body = format!("pid={}:time={}:{pairs}", sender.pid, sender.time);
    // OSC 7577 uses plain SHA-256 with the token last so shell code can use sha256sum.
    let mut hash = Sha256::new();
    hash.update(body.as_bytes());
    hash.update(b":");
    hash.update(sender.token.as_bytes());
    let mac = hex::encode(hash.finalize());
    format!("\x1b]7577;{body}:mac={mac}\x1b\\")
}
