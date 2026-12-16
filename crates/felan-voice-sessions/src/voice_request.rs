use crate::text::excerpt;
use felan_voice_protocol::{VoiceSpeaker, VoiceTranscriptLine};
const FULL: &str = "The user said this on a Felan Voice call. It was transcribed from speech, so expect recognition errors and go by the whole request. Your final answer is read aloud: open with one or two plain sentences that give the outcome, with any names or numbers in the sentences themselves, then any detail. If this arrives while you are working, reply promptly with a short status, then continue.";
const CONTINUED: &str =
    "Said on the same Felan Voice call; the earlier voice call notes still apply.";
pub fn voice_request(request: &str, full: bool, transcript: &[VoiceTranscriptLine]) -> String {
    let mut lines: Vec<_> = transcript
        .iter()
        .skip(transcript.len().saturating_sub(6))
        .filter_map(|line| {
            let text = excerpt(&line.text, 300)
                .replace(['<', '>'], "")
                .trim()
                .to_owned();
            (!text.is_empty()).then(|| {
                format!(
                    "{}: {text}",
                    match line.speaker {
                        VoiceSpeaker::User => "user",
                        VoiceSpeaker::Felan => "felan",
                    }
                )
            })
        })
        .collect();
    while lines.join("\n").len() > 1500 {
        lines.remove(0);
    }
    format!(
        "{request}\n\n<voice_call>\n{}{}\n</voice_call>",
        if full { FULL } else { CONTINUED },
        if lines.is_empty() {
            String::new()
        } else {
            format!("\nRecent call, for context only:\n{}", lines.join("\n"))
        }
    )
}
pub fn strip_voice_request(text: &str) -> &str {
    if let Some(start) = text.rfind("\n\n<voice_call>\n")
        && crate::text::js_trim_end(text).ends_with("</voice_call>")
    {
        &text[..start]
    } else {
        text
    }
}
