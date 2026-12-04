use std::{
    ffi::OsStr,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    os::unix::ffi::OsStrExt,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};

use async_io::{Async, ReadableOwned};
use felan_tui_input::{
    BRACKETED_PASTE_END, BRACKETED_PASTE_START, InputEvent, StdinBuffer, StdinBufferOptions,
    set_kitty_protocol_active,
};
use rustix::termios::{
    self, ControlModes, InputModes, LocalModes, OptionalActions, OutputModes, SpecialCodeIndex,
    Termios,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, ReadBuf},
    time::{Instant as AsyncInstant, timeout_at},
};

use super::{KeyboardNegotiation, Terminal, parse_keyboard_negotiation};
use crate::program_status::{
    PROGRAM_STATUS_QUERY, ProgramState, ProgramStatus, format_program_status,
    is_program_status_reply,
};

const PROGRESS_ACTIVE: &str = "\x1b]9;4;3\x07";
const PROGRESS_CLEAR: &str = "\x1b]9;4;0\x07";
const PROGRESS_INTERVAL: Duration = Duration::from_secs(1);
const NEGOTIATION_TIMEOUT: Duration = Duration::from_millis(150);

pub struct UnixInput {
    terminal: Arc<Async<File>>,
    readable: Option<ReadableOwned<File>>,
}

impl UnixInput {
    pub fn open() -> io::Result<Self> {
        // Open a new file description so nonblocking mode doesn't change the shell's stdin.
        let path = termios::ttyname(io::stdin(), Vec::new())?;
        Self::new(File::open(OsStr::from_bytes(path.to_bytes()))?)
    }

    fn new(terminal: File) -> io::Result<Self> {
        Ok(Self {
            terminal: Arc::new(Async::new(terminal)?),
            readable: None,
        })
    }
}

impl AsyncRead for UnixInput {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if output.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            if let Some(readable) = &mut self.readable {
                let result = ready!(Pin::new(readable).poll(cx));
                self.readable = None;
                result?;
            }
            match self.terminal.get_ref().read(output.initialize_unfilled()) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    // poll_readable wakes the previous waker when clone and original vtables differ.
                    self.readable = Some(self.terminal.clone().readable_owned());
                }
                result => {
                    output.advance(result?);
                    return Poll::Ready(Ok(()));
                }
            }
        }
    }
}

pub struct ProcessTerminal {
    input: io::Stdin,
    output: io::Stdout,
    original_mode: Option<Termios>,
    running: bool,
    columns: usize,
    rows: usize,
    buffer: StdinBuffer,
    buffer_deadline: Option<Instant>,
    negotiation_buffer: String,
    negotiation_deadline: Option<Instant>,
    kitty: bool,
    modify_other_keys: bool,
    pushed_keyboard: bool,
    pending_da: usize,
    progress_deadline: Option<Instant>,
    status: Option<ProgramStatus>,
    status_supported: bool,
    status_query_pending: bool,
}

impl Default for ProcessTerminal {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessTerminal {
    pub fn new() -> Self {
        let output = io::stdout();
        let (columns, rows) = dimensions(&output);
        Self {
            input: io::stdin(),
            output,
            original_mode: None,
            running: false,
            columns,
            rows,
            buffer: StdinBuffer::default(),
            buffer_deadline: None,
            negotiation_buffer: String::new(),
            negotiation_deadline: None,
            kitty: false,
            modify_other_keys: false,
            pushed_keyboard: false,
            pending_da: 0,
            progress_deadline: None,
            status: None,
            status_supported: false,
            status_query_pending: false,
        }
    }

    pub fn kitty_protocol_active(&self) -> bool {
        self.kitty
    }

    pub fn modify_other_keys_active(&self) -> bool {
        self.modify_other_keys
    }

    fn start_inner(&mut self) -> io::Result<()> {
        if self.input.is_terminal() {
            let original = termios::tcgetattr(&self.input)?;
            let mut raw = original.clone();
            // Node's libuv raw mode keeps output newline processing enabled if it was enabled before.
            raw.input_modes.remove(
                InputModes::BRKINT
                    | InputModes::ICRNL
                    | InputModes::INPCK
                    | InputModes::ISTRIP
                    | InputModes::IXON,
            );
            raw.output_modes.insert(OutputModes::ONLCR);
            raw.control_modes.insert(ControlModes::CS8);
            raw.local_modes.remove(
                LocalModes::ECHO | LocalModes::ICANON | LocalModes::IEXTEN | LocalModes::ISIG,
            );
            raw.special_codes[SpecialCodeIndex::VMIN] = 1;
            raw.special_codes[SpecialCodeIndex::VTIME] = 0;
            termios::tcsetattr(&self.input, OptionalActions::Drain, &raw)?;
            self.original_mode = Some(original);
        }
        self.running = true;
        self.write("\x1b[?2004h")?;
        self.resize()?;
        self.buffer = StdinBuffer::new(StdinBufferOptions {
            escape_timeout_ms: escape_timeout_ms(),
            ..Default::default()
        });
        self.clear_negotiation_fragment();
        self.pushed_keyboard = true;
        self.pending_da += 1;
        let status_override = std::env::var("PI_PROGRAM_STATUS").ok();
        self.status_supported = status_override.as_deref() == Some("1");
        self.status_query_pending = !matches!(status_override.as_deref(), Some("0" | "1"));
        let query = if self.status_query_pending {
            PROGRAM_STATUS_QUERY
        } else {
            ""
        };
        self.write(&format!("\x1b[>7u\x1b[?u{query}\x1b[c"))?;
        self.write_status()
    }

    fn write_status(&mut self) -> io::Result<()> {
        if self.status_supported
            && let Some(status) = &self.status
        {
            self.write(&format_program_status(status))?;
        }
        Ok(())
    }

    fn set_modify_other_keys(&mut self, enabled: bool) -> io::Result<()> {
        if self.modify_other_keys != enabled {
            self.modify_other_keys = enabled;
            self.write(if enabled { "\x1b[>4;2m" } else { "\x1b[>4;0m" })?;
        }
        Ok(())
    }

    fn disable_keyboard(&mut self) -> io::Result<()> {
        self.clear_negotiation_fragment();
        let kitty = if self.pushed_keyboard || self.kitty {
            self.pushed_keyboard = false;
            self.kitty = false;
            set_kitty_protocol_active(false);
            self.write("\x1b[<u")
        } else {
            Ok(())
        };
        let modify = self.set_modify_other_keys(false);
        kitty.and(modify)
    }

    fn clear_negotiation_fragment(&mut self) {
        self.negotiation_buffer.clear();
        self.negotiation_deadline = None;
    }

    fn take_negotiation_fragment(&mut self) -> String {
        self.negotiation_deadline = None;
        std::mem::take(&mut self.negotiation_buffer)
    }

    fn handle_negotiation(&mut self, parsed: KeyboardNegotiation) -> io::Result<bool> {
        match parsed {
            KeyboardNegotiation::KittyFlags { nonzero: true } => {
                self.set_modify_other_keys(false)?;
                self.kitty = true;
                set_kitty_protocol_active(true);
            }
            KeyboardNegotiation::DeviceAttributes if self.pending_da == 0 => return Ok(false),
            KeyboardNegotiation::DeviceAttributes => {
                self.pending_da -= 1;
                if self.pending_da == 0 {
                    self.status_query_pending = false;
                }
                if !self.kitty {
                    self.set_modify_other_keys(true)?;
                }
            }
            KeyboardNegotiation::KittyFlags { nonzero: false } => {
                if !self.kitty {
                    self.set_modify_other_keys(true)?;
                }
            }
        }
        Ok(true)
    }

    fn dispatch_events(
        &mut self,
        events: Vec<InputEvent>,
        now: Instant,
    ) -> io::Result<Vec<String>> {
        let mut output = Vec::with_capacity(events.len());
        for event in events {
            let data = match event {
                InputEvent::Paste(paste) => {
                    output.push(format!(
                        "{BRACKETED_PASTE_START}{paste}{BRACKETED_PASTE_END}"
                    ));
                    continue;
                }
                InputEvent::Data(data) => data,
            };
            if is_program_status_reply(&data) {
                if self.status_query_pending {
                    self.status_query_pending = false;
                    self.status_supported = true;
                    self.write_status()?;
                }
                continue;
            }
            if !self.negotiation_buffer.is_empty() {
                let mut buffered = self.take_negotiation_fragment();
                let saved_len = buffered.len();
                buffered.push_str(&data);
                if let Some(reply) = parse_keyboard_negotiation(&buffered) {
                    if !self.handle_negotiation(reply)? {
                        output.push(buffered);
                    }
                    continue;
                }
                if negotiation_prefix(&buffered) {
                    self.negotiation_buffer = buffered;
                    self.negotiation_deadline = Some(now + NEGOTIATION_TIMEOUT);
                    continue;
                }
                buffered.truncate(saved_len);
                output.push(buffered);
            }
            if let Some(reply) = parse_keyboard_negotiation(&data) {
                if self.handle_negotiation(reply)? {
                    continue;
                }
            } else if negotiation_prefix(&data) {
                self.negotiation_buffer = data;
                self.negotiation_deadline = Some(now + NEGOTIATION_TIMEOUT);
                continue;
            }
            output.push(data);
        }
        Ok(output)
    }

    pub async fn drain_input(
        &mut self,
        mut input: impl AsyncRead + Unpin,
        max: Duration,
        idle: Duration,
    ) -> io::Result<()> {
        self.disable_keyboard()?;
        let end = AsyncInstant::now() + max;
        let mut buffer = [0; 8192];
        loop {
            let deadline = end.min(AsyncInstant::now() + idle);
            if deadline <= AsyncInstant::now() {
                return Ok(());
            }
            match timeout_at(deadline, input.read(&mut buffer)).await {
                Ok(Ok(0)) | Err(_) => return Ok(()),
                Ok(Ok(count)) => {
                    self.feed_input(&buffer[..count])?;
                }
                Ok(Err(error)) => return Err(error),
            }
        }
    }
}

impl Terminal for ProcessTerminal {
    fn start(&mut self) -> io::Result<()> {
        if self.running {
            return Ok(());
        }
        let result = self.start_inner();
        if result.is_err() {
            let _ = self.stop();
        }
        result
    }

    fn stop(&mut self) -> io::Result<()> {
        if !self.running {
            return Ok(());
        }
        self.running = false;
        let progress = if self.progress_deadline.take().is_some() {
            self.write(PROGRESS_CLEAR)
        } else {
            Ok(())
        };
        let status = if self.status_supported && self.status.is_some() {
            self.write(&format_program_status(&ProgramStatus::new(
                ProgramState::Clear,
            )))
        } else {
            Ok(())
        };
        self.status_supported = false;
        self.status_query_pending = false;
        let paste = self.write("\x1b[?2004l");
        let keyboard = self.disable_keyboard();
        self.buffer.clear();
        self.buffer_deadline = None;
        let mode = if let Some(original) = &self.original_mode {
            // Discard queued raw input instead of delivering it to the shell after mode restore.
            let result = termios::tcsetattr(&self.input, OptionalActions::Flush, original)
                .map_err(io::Error::from);
            if result.is_ok() {
                self.original_mode = None;
            }
            result
        } else {
            Ok(())
        };
        progress.and(status).and(paste).and(keyboard).and(mode)
    }

    fn write(&mut self, data: &str) -> io::Result<()> {
        let mut output = self.output.lock();
        output.write_all(data.as_bytes())?;
        output.flush()
    }

    fn columns(&self) -> usize {
        self.columns
    }
    fn rows(&self) -> usize {
        self.rows
    }

    fn resize(&mut self) -> io::Result<()> {
        (self.columns, self.rows) = dimensions(&self.output);
        Ok(())
    }

    fn feed_input(&mut self, bytes: &[u8]) -> io::Result<Vec<String>> {
        let now = Instant::now();
        let previous = self.buffer.timeout_revision();
        let events = self.buffer.process(bytes);
        if self.buffer.timeout_revision() != previous {
            self.buffer_deadline = self
                .buffer
                .timeout_ms()
                .map(|delay| now + Duration::from_millis(delay));
        }
        self.dispatch_events(events, now)
    }

    fn end_input(&mut self) -> io::Result<Vec<String>> {
        let now = Instant::now();
        let mut events = self.buffer.end_input();
        events.extend(self.buffer.flush_timeout());
        if let Some(last) = self.buffer.flush() {
            events.push(InputEvent::Data(last));
        }
        self.buffer_deadline = None;
        let mut output = self.dispatch_events(events, now)?;
        if !self.negotiation_buffer.is_empty() {
            output.push(self.take_negotiation_fragment());
        }
        Ok(output)
    }

    fn next_deadline(&self) -> Option<Instant> {
        [
            self.progress_deadline,
            self.buffer_deadline,
            self.negotiation_deadline,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn service_timeout(&mut self, now: Instant) -> io::Result<Vec<String>> {
        let due = |deadline: Option<Instant>| deadline.is_some_and(|at| at <= now);
        let mut output = Vec::new();
        if due(self.negotiation_deadline) {
            output.push(self.take_negotiation_fragment());
        }
        if due(self.buffer_deadline) {
            let events = self.buffer.flush_timeout();
            self.buffer_deadline = self
                .buffer
                .timeout_ms()
                .map(|delay| now + Duration::from_millis(delay));
            output.extend(self.dispatch_events(events, now)?);
        }
        if due(self.progress_deadline) {
            self.progress_deadline = Some(now + PROGRESS_INTERVAL);
            self.write(PROGRESS_ACTIVE)?;
        }
        Ok(output)
    }

    fn set_program_status(&mut self, status: ProgramStatus) -> io::Result<()> {
        let report = self
            .status_supported
            .then(|| format_program_status(&status));
        self.status = (status.state != ProgramState::Clear).then_some(status);
        if let Some(report) = report {
            self.write(&report)?;
        }
        Ok(())
    }

    fn set_progress(&mut self, active: bool) -> io::Result<()> {
        if active {
            self.progress_deadline
                .get_or_insert_with(|| Instant::now() + PROGRESS_INTERVAL);
            self.write(PROGRESS_ACTIVE)
        } else {
            self.progress_deadline = None;
            self.write(PROGRESS_CLEAR)
        }
    }
}

impl Drop for ProcessTerminal {
    fn drop(&mut self) {
        let _ = self.stop();
        if let Some(original) = &self.original_mode {
            let _ = termios::tcsetattr(&self.input, OptionalActions::Flush, original);
        }
    }
}

fn negotiation_prefix(data: &str) -> bool {
    data == "\x1b["
        || data
            .strip_prefix("\x1b[?")
            .is_some_and(|data| data.bytes().all(|b| b.is_ascii_digit() || b == b';'))
}

fn escape_timeout_ms() -> u64 {
    if let Some(ms) = std::env::var("PI_TUI_ESC_TIMEOUT")
        .ok()
        .and_then(|ms| ms.trim().parse::<f64>().ok())
        && ms.is_finite()
        && ms > 0.0
    {
        return if ms > f64::from(i32::MAX) {
            1
        } else {
            (ms as u64).max(1)
        };
    }
    if ["SSH_CONNECTION", "SSH_TTY"]
        .into_iter()
        .any(|key| std::env::var_os(key).is_some_and(|s| !s.is_empty()))
    {
        100
    } else {
        10
    }
}

fn dimensions(output: &io::Stdout) -> (usize, usize) {
    let size = termios::tcgetwinsize(output).ok();
    let dimension = |value: Option<u16>, env, fallback| {
        value
            .map(usize::from)
            .filter(|n| *n != 0)
            .or_else(|| {
                std::env::var(env)
                    .ok()?
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n != 0)
            })
            .unwrap_or(fallback)
    };
    (
        dimension(size.map(|size| size.ws_col), "COLUMNS", 80),
        dimension(size.map(|size| size.ws_row), "LINES", 24),
    )
}

#[cfg(test)]
mod tests {
    use std::{
        os::{fd::OwnedFd, unix::net::UnixStream},
        sync::atomic::{AtomicUsize, Ordering},
        task::{Wake, Waker},
    };

    use super::*;

    #[test]
    fn empty_input_does_not_wake_a_previous_read_poll() {
        #[derive(Default)]
        struct WakeCount(AtomicUsize);
        impl Wake for WakeCount {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        let (reader, mut writer) = UnixStream::pair().unwrap();
        let mut input = UnixInput::new(File::from(OwnedFd::from(reader))).unwrap();
        let first = Arc::<WakeCount>::default();
        let mut bytes = [0];
        let mut output = ReadBuf::new(&mut bytes);
        for waker in [Waker::from(first.clone()), Waker::noop().clone()] {
            assert!(
                Pin::new(&mut input)
                    .poll_read(&mut Context::from_waker(&waker), &mut output)
                    .is_pending()
            );
        }
        assert_eq!(first.0.load(Ordering::Relaxed), 0);

        writer.write_all(b"q").unwrap();
        crate::run_local(async {
            tokio::time::timeout(Duration::from_secs(5), input.read_exact(&mut bytes))
                .await
                .unwrap()
                .unwrap();
        })
        .unwrap();
        assert_eq!(bytes, *b"q");
    }
}
