use std::{
    collections::VecDeque,
    fmt::Write,
    io,
    time::{Duration, Instant},
};

use felan_tui_core::terminal_colors::{
    OscColorTarget, RgbColor, TerminalColors, parse_osc_color_response,
};
use tokio::sync::oneshot;

use crate::Terminal;

pub type LateColorReply = Box<dyn FnOnce(TerminalColors)>;

const PALETTE_SIZE: usize = 16;
const REPLY_COUNT: usize = PALETTE_SIZE + 2;

struct Query {
    sender: Option<(Instant, oneshot::Sender<TerminalColors>)>,
    on_late: Option<LateColorReply>,
    palette: [Option<RgbColor>; PALETTE_SIZE],
    foreground: Option<RgbColor>,
    background: Option<RgbColor>,
    replied: Vec<OscColorTarget>,
}

impl Query {
    fn colors(&self) -> TerminalColors {
        let palette = if self.palette.iter().all(Option::is_some) {
            Some(self.palette.map(Option::unwrap_or_default))
        } else {
            None
        };
        TerminalColors {
            foreground: self.foreground,
            background: self.background,
            palette,
        }
    }

    fn complete(&mut self) {
        if let Some((_, sender)) = self.sender.take() {
            self.on_late = None;
            let _ = sender.send(self.colors());
        } else if let Some(reply) = self.on_late.take() {
            reply(self.colors());
        }
    }
}

#[derive(Default)]
pub(crate) struct ColorQueries(VecDeque<Query>);

impl ColorQueries {
    pub fn start(
        &mut self,
        terminal: &mut dyn Terminal,
        timeout: Duration,
        on_late: Option<LateColorReply>,
    ) -> io::Result<oneshot::Receiver<TerminalColors>> {
        let now = Instant::now();
        let deadline = now
            .checked_add(timeout)
            .ok_or_else(|| io::Error::other("Color query timeout out of range"))?;
        let mut data = String::from("\x1b]10;?\x07\x1b]11;?\x07");
        for index in 0..PALETTE_SIZE {
            let _ = write!(data, "\x1b]4;{index};?\x07");
        }
        data.push_str("\x1b[c");
        terminal.write(&data)?;
        let (sender, receiver) = oneshot::channel();
        self.0.push_back(Query {
            sender: Some((deadline, sender)),
            on_late,
            palette: [None; PALETTE_SIZE],
            foreground: None,
            background: None,
            replied: Vec::with_capacity(REPLY_COUNT),
        });
        Ok(receiver)
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.0
            .iter()
            .filter_map(|q| q.sender.as_ref().map(|(at, _)| *at))
            .min()
    }

    pub fn expire(&mut self, now: Instant) {
        for query in &mut self.0 {
            if query
                .sender
                .as_ref()
                .is_some_and(|(deadline, _)| *deadline <= now)
                && let Some((_, sender)) = query.sender.take()
            {
                let _ = sender.send(query.colors());
            }
        }
    }

    pub fn consume(&mut self, data: &str) -> bool {
        let Some(query) = self.0.front_mut() else {
            return false;
        };
        let da1 = data
            .strip_prefix("\x1b[?")
            .and_then(|data| data.strip_suffix('c'))
            .is_some_and(|data| data.bytes().all(|b| b.is_ascii_digit() || b == b';'));
        if da1 {
            if let Some(mut query) = self.0.pop_front() {
                query.complete();
            }
            return true;
        }
        let Some(response) = parse_osc_color_response(data) else {
            return false;
        };
        if query.sender.is_none() && query.on_late.is_none() {
            return true;
        }
        if !query.replied.contains(&response.target) {
            query.replied.push(response.target);
            let dest = match response.target {
                OscColorTarget::Foreground => Some(&mut query.foreground),
                OscColorTarget::Background => Some(&mut query.background),
                OscColorTarget::Palette(index) => query.palette.get_mut(usize::from(index)),
            };
            if let Some(dest) = dest {
                *dest = response.rgb;
            }
            if query.replied.len() == REPLY_COUNT {
                query.complete();
            }
        }
        true
    }
}
