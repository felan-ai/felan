#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Down,
    Up,
    Cancel,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Transition {
    pub swallow: bool,
    pub action: Option<Action>,
}

impl Transition {
    fn swallow(action: Option<Action>) -> Self {
        Self {
            swallow: true,
            action,
        }
    }
}

#[derive(Default)]
pub enum Press {
    #[default]
    Idle,
    Down,
    AwaitingRelease,
}

impl Press {
    pub fn right_option(&mut self, pressed: bool, other_modifier: bool, armed: bool) -> Transition {
        match (&self, pressed) {
            (Self::Idle, true) if armed && !other_modifier => {
                *self = Self::Down;
                Transition::swallow(Some(Action::Down))
            }
            (Self::Down | Self::AwaitingRelease, true) => Transition::swallow(None),
            (Self::Down, false) => {
                *self = Self::Idle;
                Transition::swallow(Some(Action::Up))
            }
            (Self::AwaitingRelease, false) => {
                *self = Self::Idle;
                Transition::swallow(None)
            }
            (Self::Idle, _) => Transition::default(),
        }
    }

    pub fn key_down(&mut self) -> Option<Action> {
        self.finish(Action::Cancel)
    }

    pub fn disarm(&mut self) -> Option<Action> {
        self.finish(Action::Up)
    }

    fn finish(&mut self, action: Action) -> Option<Action> {
        if matches!(self, Self::Down) {
            *self = Self::AwaitingRelease;
            Some(action)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn armed_press_and_release_are_swallowed() {
        let mut press = Press::default();
        assert_eq!(
            press.right_option(true, false, true),
            Transition::swallow(Some(Action::Down))
        );
        assert_eq!(
            press.right_option(false, true, true),
            Transition::swallow(Some(Action::Up))
        );
    }

    #[test]
    fn other_modifiers_and_disarmed_presses_pass_through() {
        let mut press = Press::default();
        assert_eq!(press.right_option(true, true, true), Transition::default());
        assert_eq!(
            press.right_option(false, false, true),
            Transition::default()
        );
        assert_eq!(
            press.right_option(true, false, false),
            Transition::default()
        );
        assert_eq!(
            press.right_option(false, false, true),
            Transition::default()
        );
    }

    #[test]
    fn chord_cancels_once_without_passing_the_release() {
        let mut press = Press::default();
        press.right_option(true, false, true);
        assert_eq!(press.key_down(), Some(Action::Cancel));
        assert_eq!(press.key_down(), None);
        assert_eq!(press.disarm(), None);
        assert_eq!(
            press.right_option(false, false, false),
            Transition::swallow(None)
        );
    }

    #[test]
    fn disarm_ends_the_press_and_rearm_only_counts_a_new_press() {
        let mut press = Press::default();
        press.right_option(true, false, true);
        assert_eq!(press.disarm(), Some(Action::Up));
        assert_eq!(press.disarm(), None);
        assert_eq!(press.key_down(), None);
        assert_eq!(
            press.right_option(true, false, true),
            Transition::swallow(None)
        );
        assert_eq!(
            press.right_option(false, false, true),
            Transition::swallow(None)
        );
        assert_eq!(
            press.right_option(true, false, true),
            Transition::swallow(Some(Action::Down))
        );
    }
}
