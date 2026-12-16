use std::time::Duration;

use felan_voice_protocol::{VoiceCaption, VoiceCaptionSpeaker, VoiceSpeaker};

use crate::protocol::{js_whitespace, utf16_prefix};

#[derive(Debug, Clone)]
struct OpenCaption {
    caption_id: String,
    turn_id: Option<String>,
    updated_at: Duration,
}

#[derive(Debug, Default)]
pub struct Captions {
    entries: Vec<VoiceCaption>,
    open: [Option<OpenCaption>; 2],
    last_done: [u64; 2],
    sequence: u64,
}

fn index(speaker: VoiceSpeaker) -> usize {
    usize::from(speaker == VoiceSpeaker::Felan)
}
fn caption_speaker(speaker: VoiceSpeaker) -> VoiceCaptionSpeaker {
    match speaker {
        VoiceSpeaker::User => VoiceCaptionSpeaker::User,
        VoiceSpeaker::Felan => VoiceCaptionSpeaker::Felan,
    }
}
fn normalize(text: &str) -> String {
    text.split(js_whitespace)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Captions {
    pub fn entries(&self) -> &[VoiceCaption] {
        &self.entries
    }
    pub fn cursor(&self) -> u64 {
        self.sequence
    }
    pub fn after(&self, cursor: u64) -> Vec<VoiceCaption> {
        self.entries
            .iter()
            .filter(|caption| {
                caption
                    .id
                    .strip_prefix("caption-")
                    .and_then(|id| id.parse::<u64>().ok())
                    .is_some_and(|id| id > cursor)
            })
            .cloned()
            .collect()
    }

    pub fn delta(
        &mut self,
        speaker: VoiceSpeaker,
        text: &str,
        turn_id: Option<&str>,
        now: Duration,
    ) -> bool {
        let slot = index(speaker);
        let previous = self.open[slot].clone();
        let new_turn = previous.as_ref().is_some_and(|previous| {
            previous
                .turn_id
                .as_deref()
                .zip(turn_id)
                .is_some_and(|(previous, current)| previous != current)
                || (previous.turn_id.is_none()
                    && turn_id.is_none()
                    && now.saturating_sub(previous.updated_at) >= Duration::from_millis(1_500))
        });
        if new_turn {
            self.finish(speaker);
        }
        if let Some(position) = self.position(speaker) {
            self.entries[position].text.push_str(text);
            self.entries[position].text = utf16_prefix(&self.entries[position].text, 2_000);
            self.open[slot] = Some(OpenCaption {
                caption_id: self.entries[position].id.clone(),
                turn_id: turn_id
                    .map(str::to_owned)
                    .or_else(|| previous.and_then(|previous| previous.turn_id)),
                updated_at: now,
            });
        } else {
            let caption_id = self.add(caption_speaker(speaker), text, false);
            self.open[slot] = Some(OpenCaption {
                caption_id,
                turn_id: turn_id.map(str::to_owned),
                updated_at: now,
            });
        }
        new_turn
    }

    pub fn finish(&mut self, speaker: VoiceSpeaker) {
        if let Some(position) = self.position(speaker) {
            self.entries[position].final_ = true;
        }
        self.open[index(speaker)] = None;
    }

    pub fn turn_done(&mut self, speaker: VoiceSpeaker, text: Option<&str>) {
        self.finish(speaker);
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            let transcript = normalize(text);
            let matching: Vec<_> = self
                .after(self.last_done[index(speaker)])
                .into_iter()
                .filter(|caption| {
                    caption.speaker == caption_speaker(speaker)
                        && transcript.contains(&normalize(&caption.text))
                })
                .map(|caption| caption.id)
                .collect();
            if let Some(first) = matching.first() {
                self.entries.retain_mut(|caption| {
                    if &caption.id == first {
                        caption.text = text.to_owned();
                        caption.final_ = true;
                        true
                    } else {
                        !matching.contains(&caption.id)
                    }
                });
            } else {
                self.add(caption_speaker(speaker), text, true);
            }
        }
        self.last_done[index(speaker)] = self.sequence;
    }

    pub fn action(&mut self, text: &str) {
        self.add(VoiceCaptionSpeaker::Action, text, true);
    }

    fn position(&self, speaker: VoiceSpeaker) -> Option<usize> {
        let id = &self.open[index(speaker)].as_ref()?.caption_id;
        self.entries.iter().position(|caption| &caption.id == id)
    }

    fn add(&mut self, speaker: VoiceCaptionSpeaker, text: &str, final_: bool) -> String {
        self.sequence += 1;
        let id = format!("caption-{}", self.sequence);
        if self.entries.len() >= 40 {
            self.entries.remove(0);
        }
        self.entries.push(VoiceCaption {
            id: id.clone(),
            speaker,
            text: text.to_owned(),
            final_,
        });
        id
    }
}
