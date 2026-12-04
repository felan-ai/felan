use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_tui_core::utils::{is_whitespace_char, replace_control_characters};

pub const PROGRAM_STATUS_QUERY: &str = "\x1b]7501;?\x1b\\";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramState {
    Idle,
    Working,
    Blocked,
    Done,
    Error,
    Clear,
}

impl ProgramState {
    fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Error => "error",
            Self::Clear => "clear",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramStatusKind {
    Permission,
    Question,
    Auth,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProgramStatus {
    pub state: ProgramState,
    pub app: Option<String>,
    pub kind: Option<ProgramStatusKind>,
    pub message: Option<String>,
}

impl ProgramStatus {
    pub fn new(state: ProgramState) -> Self {
        Self {
            state,
            app: None,
            kind: None,
            message: None,
        }
    }
}

pub fn is_program_status_reply(sequence: &str) -> bool {
    sequence
        .strip_prefix("\x1b]7501;?")
        .and_then(|rest| {
            rest.strip_suffix('\x07')
                .or_else(|| rest.strip_suffix("\x1b\\"))
        })
        .is_some_and(|body| !body.contains(['\x1b', '\x07']))
}

pub fn format_program_status(status: &ProgramStatus) -> String {
    let mut report = String::from("\x1b]7501;state=");
    report.push_str(status.state.name());
    if let Some(app) = &status.app
        && (1..=32).contains(&app.len())
        && app
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
    {
        report.push_str(":app=");
        report.push_str(app);
    }
    if status.state == ProgramState::Blocked
        && let Some(kind) = status.kind
    {
        report.push_str(match kind {
            ProgramStatusKind::Permission => ":kind=permission",
            ProgramStatusKind::Question => ":kind=question",
            ProgramStatusKind::Auth => ":kind=auth",
        });
    }
    if let Some(message) = &status.message {
        let message = replace_control_characters(message);
        let message =
            message.trim_matches(|c: char| is_whitespace_char(c.encode_utf8(&mut [0; 4])));
        if !message.is_empty() {
            report.push_str(":msg=");
            STANDARD.encode_string(&message[..message.floor_char_boundary(2048)], &mut report);
        }
    }
    report.push_str("\x1b\\");
    report
}
