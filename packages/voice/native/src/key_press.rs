#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Down,
    Up,
    Cancel,
}

#[derive(Default)]
pub struct Press {
    down: bool,
}

impl Press {
    pub fn right_option(
        &mut self,
        pressed: bool,
        other_modifier: bool,
        armed: bool,
    ) -> Option<Action> {
        if !pressed {
            return self.finish(Action::Up);
        }
        if self.down || !armed || other_modifier {
            return None;
        }
        self.down = true;
        Some(Action::Down)
    }

    pub fn key_down(&mut self) -> Option<Action> {
        self.finish(Action::Cancel)
    }

    pub fn disarm(&mut self) -> Option<Action> {
        self.finish(Action::Up)
    }

    fn finish(&mut self, action: Action) -> Option<Action> {
        std::mem::take(&mut self.down).then_some(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn armed_press_and_release_are_reported() {
        let mut press = Press::default();
        assert_eq!(press.right_option(true, false, true), Some(Action::Down));
        assert_eq!(press.right_option(true, false, true), None);
        assert_eq!(press.right_option(false, true, true), Some(Action::Up));
        assert_eq!(press.right_option(false, false, true), None);
    }

    #[test]
    fn other_modifiers_and_disarmed_presses_are_ignored() {
        let mut press = Press::default();
        for (other_modifier, armed) in [(true, true), (false, false)] {
            assert_eq!(press.right_option(true, other_modifier, armed), None);
            assert_eq!(press.right_option(false, false, true), None);
        }
    }

    #[test]
    fn chord_cancels_once() {
        let mut press = Press::default();
        press.right_option(true, false, true);
        assert_eq!(press.key_down(), Some(Action::Cancel));
        assert_eq!(press.key_down(), None);
        assert_eq!(press.disarm(), None);
        assert_eq!(press.right_option(false, false, true), None);
    }

    #[test]
    fn disarm_ends_the_press_and_the_next_press_counts() {
        let mut press = Press::default();
        press.right_option(true, false, true);
        assert_eq!(press.disarm(), Some(Action::Up));
        assert_eq!(press.right_option(false, false, true), None);
        assert_eq!(press.right_option(true, false, true), Some(Action::Down));
    }
}
