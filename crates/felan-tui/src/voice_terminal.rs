use std::{
    cell::{Cell, RefCell},
    io::IsTerminal,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use felan_tui_core::{Component, Lines, component_handle, erase_component, lines};
use felan_tui_input::{
    is_key_release, is_key_repeat, is_kitty_protocol_active, matches_key, parse_key,
};
use felan_tui_screen::{
    AltScreenOptions, ProcessTerminal, Terminal, Tui, TuiOptions, UnixInput,
    drive_unix_with_prepare,
};
use felan_tui_view::theme::{Theme, ThemeOptions, config::ClientThemes};
use felan_voice_protocol::{
    VoiceCommand, VoiceError, VoiceKeyAction, VoiceResult, VoiceStatus,
    ports::{Cancellation, VoiceEngineHandle},
};
use felan_voice_runtime::{
    control::RemoteVoiceEngine,
    terminal_focus::{DISABLE_FOCUS_REPORTING, ENABLE_FOCUS_REPORTING, terminal_focus},
};
use tokio::sync::Notify;

#[derive(Default)]
pub struct VoiceInput {
    held: Option<(String, Option<String>)>,
    pub quitting: bool,
}
fn identity(data: &str) -> Option<String> {
    parse_key(data.as_bytes()).map(|key| key.rsplit('+').next().unwrap_or(&key).to_owned())
}
impl VoiceInput {
    pub fn release(&mut self) -> Option<VoiceCommand> {
        self.held.take().map(|_| VoiceCommand::Key {
            action: VoiceKeyAction::Up,
        })
    }
    pub fn handle(
        &mut self,
        data: &str,
        status: &VoiceStatus,
        kitty: bool,
    ) -> Option<VoiceCommand> {
        if self.quitting || is_key_repeat(data.as_bytes()) {
            return None;
        }
        if is_key_release(data.as_bytes()) {
            if self.held.as_ref().is_some_and(|(key, id)| {
                matches_key(data.as_bytes(), key) || id.is_some() && identity(data) == *id
            }) {
                return self.release();
            }
            return None;
        }
        if ["q", "escape", "ctrl+c"]
            .iter()
            .any(|key| matches_key(data.as_bytes(), key))
        {
            self.quitting = true;
            return None;
        }
        let key = status
            .settings
            .as_ref()
            .map(|s| s.key.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(if cfg!(target_os = "macos") {
                "right-option"
            } else {
                "f8"
            });
        if self.held.is_some() || key == "right-option" || !matches_key(data.as_bytes(), key) {
            return None;
        }
        let action = if kitty {
            self.held = Some((key.into(), identity(data)));
            VoiceKeyAction::Down
        } else {
            VoiceKeyAction::Tap
        };
        Some(VoiceCommand::Key { action })
    }
}

struct VoiceScreen {
    engine: Arc<dyn VoiceEngineHandle>,
    input: Rc<RefCell<VoiceInput>>,
    theme: Rc<RefCell<ClientThemes>>,
    host: felan_tui_core::TuiHostHandle,
    quit: Arc<Notify>,
}
impl Component for VoiceScreen {
    fn render(&mut self, width: usize) -> Lines {
        lines(crate::voice_view::render_voice(
            &self.engine.status(),
            width,
            self.host.terminal_rows(),
            is_kitty_protocol_active(),
            &self.theme.borrow().theme(),
        ))
    }
    fn handle_input(&mut self, data: &str) {
        if let Some(command) =
            self.input
                .borrow_mut()
                .handle(data, &self.engine.status(), is_kitty_protocol_active())
        {
            self.engine.dispatch(command);
        }
        if self.input.borrow().quitting {
            self.quit.notify_one();
        }
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn wants_key_release(&self) -> bool {
        true
    }
}

pub async fn run(
    engine: Arc<RemoteVoiceEngine>,
    cancel: Cancellation,
    agent_dir: PathBuf,
    start: Vec<VoiceCommand>,
) -> VoiceResult<()> {
    if cancel.is_cancelled() {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(VoiceError(
            "Felan Voice requires an interactive terminal.".into(),
        ));
    }
    tokio::task::spawn_blocking(move || {
        felan_tui_screen::run_local(run_inner(engine, cancel, agent_dir, start))
            .map_err(|error| VoiceError(error.to_string()))?
    })
    .await
    .map_err(|error| VoiceError(error.to_string()))?
}
async fn run_inner(
    engine: Arc<RemoteVoiceEngine>,
    cancel: Cancellation,
    agent_dir: PathBuf,
    start: Vec<VoiceCommand>,
) -> VoiceResult<()> {
    let error = |e: std::io::Error| VoiceError(e.to_string());
    let preferences = crate::preferences::ClientPreferences::load(Some(agent_dir.clone()))
        .await
        .unwrap_or_default();
    let capabilities = crate::terminal_capabilities::terminal_capabilities().await;
    let mut themes = ClientThemes::new(
        preferences.values()["theme"]
            .as_str()
            .unwrap_or("felan-dark")
            .into(),
        None,
        ClientThemes::appearance_hint(&std::env::var("COLORFGBG").unwrap_or_default()),
        ThemeOptions {
            mode: felan_tui_core::terminal_image::get_terminal_color_mode(capabilities),
            attributes: true,
        },
    )
    .map_err(VoiceError)?;
    let files = crate::preferences::theme_files(Some(agent_dir))
        .await
        .map_err(VoiceError)?;
    themes
        .load_files(files.iter().map(|(name, result)| {
            (
                name.as_str(),
                result
                    .as_ref()
                    .map(|text| text.as_deref())
                    .map_err(Clone::clone),
            )
        }))
        .map_err(VoiceError)?;
    let themes = Rc::new(RefCell::new(themes));
    let held = Rc::new(RefCell::new(VoiceInput::default()));
    let reporting = Rc::new(Cell::new(false));
    let quit = Arc::new(Notify::new());
    let tui = Rc::new(RefCell::new(voice_tui(
        ProcessTerminal::new(),
        engine.clone(),
        themes.clone(),
        held.clone(),
        reporting.clone(),
        quit.clone(),
        capabilities,
    )));
    let changed = Arc::new(Notify::new());
    let subscription = engine.on_status(Arc::new({
        let changed = changed.clone();
        move |_| changed.notify_one()
    }));
    let input = UnixInput::open().map_err(error)?;
    let result = async {
        start_terminal(&mut tui.borrow_mut(), engine.as_ref(), &reporting).map_err(error)?;
        let theme_host = tui.borrow().host();
        tui.borrow_mut().on_terminal_color_scheme_change({
            let themes = themes.clone();
            move |appearance| {
                themes.borrow_mut().set_appearance(appearance);
                theme_host.request_render();
            }
        });
        tui.borrow_mut()
            .set_terminal_color_scheme_notifications(true)
            .map_err(error)?;
        let apply_colors = {
            let themes = themes.clone();
            let host = tui.borrow().host();
            move |colors| {
                themes.borrow_mut().set_terminal_colors(colors);
                host.request_render();
            }
        };
        let mut colors = tui
            .borrow_mut()
            .query_terminal_colors(
                std::time::Duration::from_secs(1),
                Some(Box::new(apply_colors.clone())),
            )
            .map_err(error)?;
        for command in start {
            engine.dispatch(command);
        }
        let mut break_colors = false;
        drive_voice(
            tui.clone(),
            input,
            engine.clone(),
            held.clone(),
            reporting.clone(),
            cancel.clone(),
            async {
                loop {
                    tokio::select! {
                        _ = quit.notified() => break,
                        _ = cancel.cancelled() => break,
                        value = &mut colors, if !break_colors => {
                            if let Ok(value) = value { apply_colors(value); }
                            break_colors = true;
                        },
                        _ = changed.notified() => tui.borrow().request_render(),
                    }
                }
            },
        )
        .await
        .map_err(error)?;
        Ok(())
    }
    .await;
    let cleanup =
        stop_terminal(&mut tui.borrow_mut(), engine.as_ref(), &held, &reporting).map_err(error);
    drop(subscription);
    result?;
    cleanup
}

async fn drive_voice(
    tui: Rc<RefCell<Tui>>,
    input: impl tokio::io::AsyncRead + Unpin,
    engine: Arc<dyn VoiceEngineHandle>,
    held: Rc<RefCell<VoiceInput>>,
    reporting: Rc<Cell<bool>>,
    cancel: Cancellation,
    application: impl std::future::Future<Output = ()>,
) -> std::io::Result<()> {
    let cleanup_error = RefCell::new(None);
    let result = drive_unix_with_prepare(
        tui.clone(),
        input,
        || {
            if held.borrow().quitting || cancel.is_cancelled() {
                // Quit resolves before a pending JavaScript draw timer can run.
                if let Err(error) =
                    stop_terminal(&mut tui.borrow_mut(), engine.as_ref(), &held, &reporting)
                {
                    *cleanup_error.borrow_mut() = Some(error);
                }
            }
        },
        application,
    )
    .await;
    let cleanup = stop_terminal(&mut tui.borrow_mut(), engine.as_ref(), &held, &reporting);
    result?;
    if let Some(error) = cleanup_error.into_inner() {
        return Err(error);
    }
    cleanup
}

fn voice_tui(
    terminal: impl Terminal + 'static,
    engine: Arc<dyn VoiceEngineHandle>,
    themes: Rc<RefCell<ClientThemes>>,
    input: Rc<RefCell<VoiceInput>>,
    reporting: Rc<Cell<bool>>,
    quit: Arc<Notify>,
    capabilities: felan_tui_core::terminal_image::TerminalCapabilities,
) -> Tui {
    let mut tui = Tui::new_alternate(
        FocusTerminal {
            inner: terminal,
            theme: Rc::new({
                let themes = themes.clone();
                move || themes.borrow().theme()
            }),
            engine: engine.clone(),
            input: input.clone(),
            reporting,
        },
        TuiOptions::default(),
        AltScreenOptions {
            mouse: false,
            capabilities: Some(capabilities),
            ..Default::default()
        },
    );
    let screen = component_handle(VoiceScreen {
        engine,
        input,
        theme: themes,
        host: tui.host(),
        quit,
    });
    tui.add_child(erase_component(&screen));
    tui.set_focus(Some(erase_component(&screen)));
    tui
}

fn start_terminal(
    tui: &mut Tui,
    engine: &dyn VoiceEngineHandle,
    reporting: &Cell<bool>,
) -> std::io::Result<()> {
    tui.start()?;
    reporting.set(true);
    engine.dispatch(VoiceCommand::Window { focused: true });
    tui.terminal_mut().write(ENABLE_FOCUS_REPORTING)
}

fn finish_focus(
    engine: &dyn VoiceEngineHandle,
    input: &RefCell<VoiceInput>,
    reporting: &Cell<bool>,
    disable: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    input.borrow_mut().quitting = true;
    if let Some(command) = input.borrow_mut().release() {
        engine.dispatch(command);
    }
    if reporting.replace(false) {
        let result = disable();
        engine.dispatch(VoiceCommand::Window { focused: false });
        result
    } else {
        Ok(())
    }
}

fn stop_terminal(
    tui: &mut Tui,
    engine: &dyn VoiceEngineHandle,
    input: &RefCell<VoiceInput>,
    reporting: &Cell<bool>,
) -> std::io::Result<()> {
    let focus = finish_focus(engine, input, reporting, || {
        tui.terminal_mut().write(DISABLE_FOCUS_REPORTING)
    });
    let stop = if tui.is_running() {
        tui.stop(false)
    } else {
        Ok(())
    };
    focus.and(stop)
}

struct FocusTerminal<T> {
    inner: T,
    theme: Rc<dyn Fn() -> Rc<Theme>>,
    engine: Arc<dyn VoiceEngineHandle>,
    input: Rc<RefCell<VoiceInput>>,
    reporting: Rc<Cell<bool>>,
}
impl<T: Terminal> Terminal for FocusTerminal<T> {
    fn start(&mut self) -> std::io::Result<()> {
        self.inner.start()
    }
    fn stop(&mut self) -> std::io::Result<()> {
        let focus = finish_focus(self.engine.as_ref(), &self.input, &self.reporting, || {
            self.inner.write(DISABLE_FOCUS_REPORTING)
        });
        let stop = self.inner.stop();
        let reset = self.inner.write("\x1b[0m");
        focus.and(stop).and(reset)
    }
    fn write(&mut self, data: &str) -> std::io::Result<()> {
        if data == "\x1b[?2031l" {
            // The input driver can stop the screen before the application returns.
            finish_focus(self.engine.as_ref(), &self.input, &self.reporting, || {
                self.inner.write(DISABLE_FOCUS_REPORTING)
            })?;
        }
        if data == ENABLE_FOCUS_REPORTING || data == DISABLE_FOCUS_REPORTING {
            self.inner.write(data)
        } else {
            self.inner.write(&(self.theme)().terminal_write(data))
        }
    }
    fn hide_cursor(&mut self) -> std::io::Result<()> {
        self.inner.hide_cursor()
    }
    fn show_cursor(&mut self) -> std::io::Result<()> {
        self.inner.show_cursor()
    }
    fn columns(&self) -> usize {
        self.inner.columns()
    }
    fn rows(&self) -> usize {
        self.inner.rows()
    }
    fn resize(&mut self) -> std::io::Result<()> {
        self.inner.resize()
    }
    fn feed_input(&mut self, bytes: &[u8]) -> std::io::Result<Vec<String>> {
        let data = self.inner.feed_input(bytes)?;
        if self.reporting.get() && !self.input.borrow().quitting {
            for item in &data {
                if let Some(focused) = terminal_focus(item) {
                    self.engine.dispatch(VoiceCommand::Window { focused });
                }
            }
        }
        Ok(data
            .into_iter()
            .filter(|item| terminal_focus(item).is_none())
            .collect())
    }
    fn end_input(&mut self) -> std::io::Result<Vec<String>> {
        self.inner.end_input()
    }
    fn next_deadline(&self) -> Option<std::time::Instant> {
        self.inner.next_deadline()
    }
    fn service_timeout(&mut self, now: std::time::Instant) -> std::io::Result<Vec<String>> {
        self.inner.service_timeout(now)
    }
}

#[cfg(test)]
#[path = "../tests/voice_terminal_writes/mod.rs"]
mod tests;
