use std::time::Duration;

use felan_voice_protocol::VoiceKeyAction;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceGesture {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub press: Option<Press>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    pub latched: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Press {
    pub at: Duration,
    pub intercepted: bool,
    pub double: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PendingKind {
    Press,
    Tap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub kind: PendingKind,
    pub until: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GestureResult {
    pub state: VoiceGesture,
    pub interrupt: Option<bool>,
    pub toggle_call: bool,
}

pub fn holding(gesture: &VoiceGesture) -> bool {
    gesture.latched || gesture.press.is_some_and(|press| !press.intercepted)
}

pub fn reset_gesture(gesture: &VoiceGesture) -> VoiceGesture {
    VoiceGesture {
        press: gesture.press.map(|press| Press {
            intercepted: true,
            ..press
        }),
        ..VoiceGesture::default()
    }
}

pub fn key_gesture(
    state: &VoiceGesture,
    action: VoiceKeyAction,
    now: Duration,
    in_call: bool,
) -> GestureResult {
    let mut result = GestureResult {
        state: *state,
        interrupt: None,
        toggle_call: false,
    };
    let released = VoiceGesture {
        latched: state.latched,
        ..VoiceGesture::default()
    };
    match action {
        VoiceKeyAction::Cancel => result.state = released,
        VoiceKeyAction::Up => {
            let Some(press) = state.press else {
                return result;
            };
            result.state = released;
            if press.intercepted || now.saturating_sub(press.at) >= Duration::from_millis(250) {
                return result;
            }
            if press.double {
                result.state = VoiceGesture::default();
                result.toggle_call = true;
            } else {
                result.state.pending = Some(Pending {
                    kind: PendingKind::Press,
                    until: press.at + Duration::from_millis(400),
                });
            }
        }
        VoiceKeyAction::Down | VoiceKeyAction::Tap => {
            if state.press.is_some() {
                return result;
            }
            let kind = if action == VoiceKeyAction::Down {
                PendingKind::Press
            } else {
                PendingKind::Tap
            };
            let double = state
                .pending
                .is_some_and(|pending| now <= pending.until && pending.kind == kind);
            result.state = released;
            if action == VoiceKeyAction::Down {
                result.state.press = Some(Press {
                    at: now,
                    intercepted: false,
                    double,
                });
                result.interrupt = Some(true);
            } else if double {
                result.state = VoiceGesture::default();
                result.toggle_call = true;
                result.interrupt = Some(true);
            } else {
                result.state.latched = !in_call && !state.latched;
                result.state.pending = Some(Pending {
                    kind: PendingKind::Tap,
                    until: now + Duration::from_millis(400),
                });
                result.interrupt = Some(in_call || !state.latched);
            }
        }
    }
    result
}
