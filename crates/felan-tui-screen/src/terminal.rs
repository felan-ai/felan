use std::{io, time::Instant};

use felan_tui_core::utils::replace_control_characters;

use crate::ProgramStatus;

pub trait Terminal {
    fn start(&mut self) -> io::Result<()>;
    fn stop(&mut self) -> io::Result<()>;
    fn write(&mut self, data: &str) -> io::Result<()>;
    fn columns(&self) -> usize;
    fn rows(&self) -> usize;

    fn resize(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn feed_input(&mut self, bytes: &[u8]) -> io::Result<Vec<String>> {
        Ok(vec![String::from_utf8_lossy(bytes).into_owned()])
    }
    fn end_input(&mut self) -> io::Result<Vec<String>> {
        Ok(Vec::new())
    }
    fn next_deadline(&self) -> Option<Instant> {
        None
    }
    fn service_timeout(&mut self, _now: Instant) -> io::Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn move_by(&mut self, lines: isize) -> io::Result<()> {
        if lines > 0 {
            self.write(&format!("\x1b[{lines}B"))?;
        } else if lines < 0 {
            self.write(&format!("\x1b[{}A", lines.unsigned_abs()))?;
        }
        Ok(())
    }
    fn hide_cursor(&mut self) -> io::Result<()> {
        self.write("\x1b[?25l")
    }
    fn show_cursor(&mut self) -> io::Result<()> {
        self.write("\x1b[?25h")
    }
    fn clear_line(&mut self) -> io::Result<()> {
        self.write("\x1b[K")
    }
    fn clear_from_cursor(&mut self) -> io::Result<()> {
        self.write("\x1b[J")
    }
    fn clear_screen(&mut self) -> io::Result<()> {
        self.write("\x1b[2J\x1b[H")
    }
    fn set_title(&mut self, title: &str) -> io::Result<()> {
        self.write(&format!("\x1b]0;{}\x07", replace_control_characters(title)))
    }
    fn set_program_status(&mut self, _status: ProgramStatus) -> io::Result<()> {
        Ok(())
    }
    fn set_progress(&mut self, _active: bool) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyboardNegotiation {
    KittyFlags { nonzero: bool },
    DeviceAttributes,
}

pub fn parse_keyboard_negotiation(sequence: &str) -> Option<KeyboardNegotiation> {
    let body = sequence.strip_prefix("\x1b[?")?;
    if let Some(flags) = body.strip_suffix('u')
        && !flags.is_empty()
        && flags.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(KeyboardNegotiation::KittyFlags {
            nonzero: flags.bytes().any(|b| b != b'0'),
        });
    }
    if let Some(attributes) = body.strip_suffix('c')
        && attributes.bytes().all(|b| b.is_ascii_digit() || b == b';')
    {
        return Some(KeyboardNegotiation::DeviceAttributes);
    }
    None
}

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{ProcessTerminal, UnixInput};
