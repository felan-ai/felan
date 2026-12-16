use felan_client::ui::ui_text;
use felan_tui_core::utils::{
    is_whitespace_char, strip_terminal_sequences, truncate_to_width, visible_width,
    wrap_text_with_ansi,
};
use felan_tui_view::theme::{Theme, ThemeBg, ThemeColor};
use felan_voice_protocol::{
    VoiceCallPhase, VoiceCaptionSpeaker, VoiceMode, VoiceSessionState, VoiceSettings, VoiceStatus,
    default_voice_key, voice_key_label,
};

fn line(value: &str) -> String {
    let clean = ui_text(&strip_terminal_sequences(value));
    clean
        .split(|c: char| is_whitespace_char(c.encode_utf8(&mut [0; 4])))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn fit(text: &str, width: usize) -> String {
    truncate_to_width(text, width, "…", false)
}

fn fit_plain(text: &str, width: usize) -> String {
    strip_terminal_sequences(&fit(text, width)).into_owned()
}

fn subtitle(settings: &VoiceSettings) -> String {
    let model = if settings.model == "gpt-live" || settings.model.starts_with("gpt-live-") {
        "GPT-Live".into()
    } else {
        line(&settings.model)
    };
    match settings.provider.as_str() {
        "openai-codex" => format!("{model} via Codex login · audio → OpenAI"),
        "openai" => format!("{model} via OpenAI API key · audio → OpenAI"),
        provider => format!("{model} · audio → {}", line(provider)),
    }
}

fn header(status: &VoiceStatus, width: usize, rows: usize, theme: &Theme) -> Vec<String> {
    let destination = status.settings.as_ref().map(subtitle);
    if rows < 18 {
        let mut text = theme.fg(ThemeColor::Accent, " ◉ Felan Voice");
        if let Some(destination) = destination {
            text.push_str(&theme.fg(ThemeColor::Dim, &format!(" · {destination}")));
        }
        return vec![fit(&text, width)];
    }
    let mut result = vec![
        String::new(),
        theme.fg(ThemeColor::Accent, &fit_plain(" ◉  Felan Voice", width)),
    ];
    if let Some(destination) = destination {
        result.push(theme.fg(
            ThemeColor::Dim,
            &fit_plain(&format!("    {destination}"), width),
        ));
    }
    result.push(String::new());
    result
}

struct Presentation {
    glyph: &'static str,
    phrase: &'static str,
    color: ThemeColor,
    glyph_color: ThemeColor,
    rule: ThemeColor,
    hints: Vec<(String, &'static str)>,
}

fn phase_presentation(status: &VoiceStatus, kitty: bool) -> Presentation {
    use ThemeColor::*;
    let key_name = line(
        status
            .settings
            .as_ref()
            .map_or("", |settings| &settings.key),
    );
    let key_name = if key_name.is_empty() {
        default_voice_key()
    } else {
        &key_name
    };
    let key = voice_key_label(key_name);
    let can_hold = kitty || key_name == "right-option";
    let double_tap = format!("double-tap {key}");
    let (glyph, phrase, color, glyph_color, rule, hints) = match (status.phase, status.mode) {
        (VoiceCallPhase::Connecting, _) => ("◌", "Connecting…", Muted, Muted, Dim, vec![]),
        (VoiceCallPhase::Speaking, VoiceMode::Call) => (
            "◉",
            "In a call · Felan is speaking",
            MdLink,
            MdLink,
            MdLink,
            vec![("talk".into(), "to interrupt"), (double_tap, "end call")],
        ),
        (VoiceCallPhase::Speaking, _) => (
            "◉",
            "Felan is speaking",
            MdLink,
            MdLink,
            MdLink,
            vec![(key, "interrupt")],
        ),
        (VoiceCallPhase::Listening, VoiceMode::PushToTalk) => (
            "◉",
            "Listening",
            Accent,
            Accent,
            Accent,
            vec![if can_hold {
                (format!("release {key}"), "send")
            } else {
                (key, "mute")
            }],
        ),
        (VoiceCallPhase::Listening, VoiceMode::Call) => (
            "◉",
            "In a call · listening",
            Accent,
            Accent,
            Accent,
            vec![(double_tap, "end call")],
        ),
        _ => (
            "○",
            "Voice ready",
            Text,
            Dim,
            Border,
            vec![
                (
                    key,
                    if can_hold {
                        "hold to talk"
                    } else {
                        "press to talk"
                    },
                ),
                (double_tap, "call"),
            ],
        ),
    };
    Presentation {
        glyph,
        phrase,
        color,
        glyph_color,
        rule,
        hints,
    }
}

fn footer(
    status: &VoiceStatus,
    width: usize,
    rows: usize,
    kitty: bool,
    theme: &Theme,
) -> Vec<String> {
    let phase = phase_presentation(status, kitty);
    let message = format!(
        " {} {}",
        theme.fg(phase.glyph_color, phase.glyph),
        theme.fg(phase.color, phase.phrase)
    );
    let compact = rows < 12;
    let prefix = if compact {
        format!("{message}  ")
    } else {
        " ".into()
    };
    let hint = |key: &str, label: &str| {
        format!(
            "{} {}",
            theme.fg(ThemeColor::Muted, key),
            theme.fg(ThemeColor::Dim, label)
        )
    };
    let quit = hint("q", "quit");
    let mut hints = phase
        .hints
        .iter()
        .map(|(key, label)| hint(key, label))
        .collect::<Vec<_>>();
    hints.push(quit.clone());
    let divider = theme.fg(ThemeColor::Muted, " · ");
    let mut first = 0;
    while hints.len() - first > 1
        && visible_width(&format!("{prefix}{}", hints[first..].join(&divider))) > width
    {
        first += 1;
    }
    let mut controls = format!("{prefix}{}", hints[first..].join(&divider));
    if visible_width(&controls) > width {
        let clipped = if compact {
            fit(&message, width.saturating_sub(visible_width(&quit) + 2))
        } else {
            String::new()
        };
        controls = if !clipped.is_empty() {
            format!("{clipped}  {quit}")
        } else if width > visible_width(&quit) {
            format!(" {quit}")
        } else {
            fit(&quit, width)
        };
    }
    if compact {
        return vec![controls];
    }
    let rule = theme.fg(phase.rule, &"─".repeat(width));
    vec![rule.clone(), fit(&message, width), rule, controls]
}

fn session_state(state: VoiceSessionState) -> (&'static str, ThemeColor, &'static str) {
    match state {
        VoiceSessionState::Waiting => ("●", ThemeColor::Warning, "needs you"),
        VoiceSessionState::Working => ("●", ThemeColor::Accent, "working"),
        VoiceSessionState::Idle => ("○", ThemeColor::Dim, "idle"),
    }
}

fn sessions(status: &VoiceStatus, width: usize, rows: usize, theme: &Theme) -> Vec<String> {
    if rows == 0 {
        return vec![];
    }
    if status.sessions.is_empty() {
        let mut result = vec![
            theme.fg(ThemeColor::Dim, &fit_plain(" No sessions yet.", width)),
            String::new(),
        ];
        result.truncate(rows);
        return result;
    }
    let mut ordered = Vec::with_capacity(status.sessions.len());
    let mut counts = Vec::new();
    for state in [
        VoiceSessionState::Waiting,
        VoiceSessionState::Working,
        VoiceSessionState::Idle,
    ] {
        let before = ordered.len();
        ordered.extend(
            status
                .sessions
                .iter()
                .filter(|session| session.state == state),
        );
        let count = ordered.len() - before;
        if count > 0 {
            counts.push(format!("{count} {}", session_state(state).2));
        }
    }
    let label = fit(
        &format!(
            " {}  {}",
            theme.fg(ThemeColor::Muted, "Sessions"),
            theme.fg(ThemeColor::Dim, &counts.join(" · "))
        ),
        width,
    );
    let slots = 6.min((rows / 3).max(1)).min(rows - 1);
    if slots == 0 {
        return vec![label];
    }
    let shown_count = ordered
        .len()
        .min(slots - usize::from(status.sessions.len() > slots));
    let shown = &ordered[..shown_count];
    let titles = shown
        .iter()
        .map(|session| line(&session.title))
        .collect::<Vec<_>>();
    let title_width = 6.max(
        28.min(width * 35 / 100).min(
            titles
                .iter()
                .map(|title| visible_width(title))
                .max()
                .unwrap_or(0),
        ),
    );
    let mut result = vec![label];
    for (session, title) in shown.iter().zip(titles) {
        let (glyph, color, label) = session_state(session.state);
        let title = fit_plain(&title, title_width);
        let title_color = if status.focus.as_deref() == Some(&session.session) {
            ThemeColor::Accent
        } else {
            ThemeColor::Text
        };
        let state = format!(
            " {} {}{}{}",
            theme.fg(color, glyph),
            theme.fg(title_color, &title),
            " ".repeat(title_width - visible_width(&title) + 2),
            theme.fg(color, label)
        );
        let gap = " ".repeat(9 - label.len() + 2);
        let detail = session
            .detail
            .as_ref()
            .map(|detail| {
                fit_plain(
                    &line(detail),
                    width.saturating_sub(visible_width(&state) + gap.len()),
                )
            })
            .unwrap_or_default();
        result.push(if detail.is_empty() {
            fit(&state, width)
        } else {
            format!("{state}{gap}{}", theme.fg(ThemeColor::Dim, &detail))
        });
    }
    let hidden = status.sessions.len() - shown.len();
    if hidden > 0 {
        result.push(theme.fg(
            ThemeColor::Dim,
            &fit_plain(&format!("   +{hidden} more"), width),
        ));
    }
    result.push(String::new());
    result.truncate(rows);
    result
}

fn conversation(status: &VoiceStatus, width: usize, rows: usize, theme: &Theme) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut count = 0;
    for (index, caption) in status.captions.iter().enumerate().rev() {
        if count >= rows {
            break;
        }
        let user = caption.speaker == VoiceCaptionSpeaker::User;
        let action = caption.speaker == VoiceCaptionSpeaker::Action;
        let text_width = width.saturating_sub(if user {
            2
        } else if action {
            3
        } else {
            1
        });
        let mut lines = wrap_text_with_ansi(&line(&caption.text), text_width.max(1))
            .into_iter()
            .map(|text| {
                let content = fit_plain(&text, text_width);
                if user {
                    theme.bg(
                        ThemeBg::UserMessageBg,
                        &format!(
                            " {}{}",
                            theme.fg(ThemeColor::UserMessageText, &content),
                            " ".repeat(width - 1 - visible_width(&content))
                        ),
                    )
                } else if action {
                    format!(
                        "{}{}",
                        theme.fg(
                            ThemeColor::Dim,
                            &" → ".chars().take(width).collect::<String>()
                        ),
                        theme.fg(ThemeColor::Muted, &content)
                    )
                } else {
                    format!(" {}", theme.fg(ThemeColor::Text, &content))
                }
            })
            .collect::<Vec<_>>();
        if user {
            let pad = theme.bg(ThemeBg::UserMessageBg, &" ".repeat(width));
            lines.insert(0, pad.clone());
            lines.push(pad);
        }
        if !action
            || index == 0
            || status.captions[index - 1].speaker != VoiceCaptionSpeaker::Action
        {
            lines.insert(0, String::new());
        }
        let keep = lines.len().min(rows - count);
        count += keep;
        chunks.push(lines.split_off(lines.len() - keep));
    }
    let mut result = vec![String::new(); rows - count];
    for chunk in chunks.into_iter().rev() {
        result.extend(chunk);
    }
    result
}

pub fn render_voice(
    status: &VoiceStatus,
    width: usize,
    rows: usize,
    kitty: bool,
    theme: &Theme,
) -> Vec<String> {
    if width == 0 || rows == 0 {
        return vec![];
    }
    let foot = footer(status, width, rows, kitty, theme);
    if rows == 1 {
        return foot;
    }
    let mut head = header(status, width, rows, theme);
    let available = rows - head.len() - foot.len();
    let mut notices = [
        (ThemeColor::Error, &status.error),
        (ThemeColor::Warning, &status.notice),
    ]
    .into_iter()
    .filter_map(|(color, text)| {
        let message = line(text.as_deref()?);
        (!message.is_empty()).then(|| theme.fg(color, &fit_plain(&format!(" {message}"), width)))
    })
    .take(available)
    .collect::<Vec<_>>();
    if !notices.is_empty() && available > notices.len() {
        notices.insert(0, String::new());
    }
    let body_rows = available - notices.len();
    let list = sessions(status, width, body_rows, theme);
    let captions = conversation(status, width, body_rows - list.len(), theme);
    head.extend(list);
    head.extend(captions);
    head.extend(notices);
    head.extend(foot);
    head
}
