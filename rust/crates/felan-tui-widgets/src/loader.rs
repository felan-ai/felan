use std::{
    borrow::Cow,
    boxed::Box,
    ops::{Deref, DerefMut},
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
};

use felan_tui_core::{Component, Lines, TuiHostHandle};
use felan_tui_input::get_keybindings;

use crate::{Style, Text};

const DEFAULT_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const DEFAULT_INTERVAL_MS: u64 = 80;

#[derive(Clone, Debug, Default)]
pub struct LoaderIndicatorOptions {
    pub frames: Option<Vec<String>>,
    pub interval_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LoaderTimer {
    pub revision: u64,
    pub interval_ms: u64,
}

pub struct Loader {
    text: Text,
    host: TuiHostHandle,
    spinner_style: Style,
    message_style: Style,
    message: String,
    indicator: Option<LoaderIndicatorOptions>,
    current_frame: usize,
    revision: u64,
    running: bool,
    cached: Option<(Lines, Lines)>,
}

impl Loader {
    pub fn new(
        host: TuiHostHandle,
        spinner_style: Style,
        message_style: Style,
        message: Option<String>,
        indicator: Option<LoaderIndicatorOptions>,
    ) -> Self {
        let mut loader = Self {
            text: Text::new("", 1, 0, None),
            host,
            spinner_style,
            message_style,
            message: message.unwrap_or_else(|| "Loading...".into()),
            indicator: None,
            current_frame: 0,
            revision: 0,
            running: false,
            cached: None,
        };
        loader.set_indicator(indicator);
        loader
    }

    pub fn start(&mut self) {
        self.update_display();
        self.revision = self.revision.wrapping_add(1);
        self.running = self.frame_count() > 1;
    }

    pub fn stop(&mut self) {
        self.running = false;
    }

    pub fn timer(&self) -> Option<LoaderTimer> {
        self.running.then(|| LoaderTimer {
            revision: self.revision,
            interval_ms: self
                .indicator
                .as_ref()
                .and_then(|indicator| indicator.interval_ms)
                .filter(|&ms| ms > 0)
                .unwrap_or(DEFAULT_INTERVAL_MS),
        })
    }

    pub fn tick(&mut self) {
        if self.running {
            self.current_frame = (self.current_frame + 1) % self.frame_count();
            self.update_display();
        }
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.update_display();
    }

    pub fn set_indicator(&mut self, indicator: Option<LoaderIndicatorOptions>) {
        self.indicator = indicator;
        self.current_frame = 0;
        self.start();
    }

    pub fn set_text(&mut self, text: impl AsRef<str>) {
        self.text.set_text(text);
    }

    pub fn set_padding_x(&mut self, padding_x: usize) {
        self.text.set_padding_x(padding_x);
        self.invalidate();
    }

    pub fn set_custom_bg_fn(&mut self, background: Option<Style>) {
        self.text.set_custom_bg_fn(background);
    }

    fn frame_count(&self) -> usize {
        self.indicator
            .as_ref()
            .and_then(|indicator| indicator.frames.as_ref())
            .map_or(DEFAULT_FRAMES.len(), Vec::len)
    }

    fn update_display(&mut self) {
        let frame = match self
            .indicator
            .as_ref()
            .and_then(|indicator| indicator.frames.as_ref())
        {
            Some(frames) => frames.get(self.current_frame).map_or("", String::as_str),
            None => DEFAULT_FRAMES[self.current_frame],
        };
        let frame = if self.indicator.is_some() {
            Cow::Borrowed(frame)
        } else {
            Cow::Owned((self.spinner_style)(frame))
        };
        let message = (self.message_style)(&self.message);
        self.text.set_text_owned(if frame.is_empty() {
            message
        } else {
            format!("{frame} {message}")
        });
        self.host.request_render();
    }
}

impl Component for Loader {
    fn invalidate(&mut self) {
        self.text.invalidate();
        self.cached = None;
        self.update_display();
    }

    fn render(&mut self, width: usize) -> Lines {
        let text = self.text.render(width);
        if let Some((previous, rendered)) = &self.cached
            && Rc::ptr_eq(previous, &text)
        {
            return rendered.clone();
        }
        let result: Lines = std::iter::once(Rc::<str>::from(""))
            .chain(text.iter().cloned())
            .collect();
        self.cached = Some((text, result.clone()));
        result
    }
}

type AbortListeners = Option<Vec<Box<dyn FnOnce() + Send>>>;

#[derive(Clone)]
pub struct LoaderSignal(Arc<Mutex<AbortListeners>>);

impl LoaderSignal {
    pub fn aborted(&self) -> bool {
        self.listeners().is_none()
    }

    pub fn on_abort(&self, listener: impl FnOnce() + Send + 'static) -> bool {
        if let Some(listeners) = self.listeners().as_mut() {
            listeners.push(Box::new(listener));
            true
        } else {
            false
        }
    }

    fn listeners(&self) -> MutexGuard<'_, AbortListeners> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn abort(&self) {
        let listeners = self.listeners().take();
        for listener in listeners.into_iter().flatten() {
            listener();
        }
    }
}

pub struct CancellableLoader {
    loader: Loader,
    signal: LoaderSignal,
    pub on_abort: Option<Box<dyn FnMut()>>,
}

impl CancellableLoader {
    pub fn new(
        host: TuiHostHandle,
        spinner_style: Style,
        message_style: Style,
        message: Option<String>,
        indicator: Option<LoaderIndicatorOptions>,
    ) -> Self {
        Self {
            loader: Loader::new(host, spinner_style, message_style, message, indicator),
            signal: LoaderSignal(Arc::new(Mutex::new(Some(Vec::new())))),
            on_abort: None,
        }
    }

    pub fn signal(&self) -> LoaderSignal {
        self.signal.clone()
    }
    pub fn aborted(&self) -> bool {
        self.signal.aborted()
    }
    pub fn dispose(&mut self) {
        self.loader.stop();
    }
}

impl Deref for CancellableLoader {
    type Target = Loader;
    fn deref(&self) -> &Self::Target {
        &self.loader
    }
}

impl DerefMut for CancellableLoader {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.loader
    }
}

impl Component for CancellableLoader {
    fn invalidate(&mut self) {
        self.loader.invalidate();
    }
    fn render(&mut self, width: usize) -> Lines {
        self.loader.render(width)
    }
    fn handles_input(&self) -> bool {
        true
    }

    fn handle_input(&mut self, data: &str) {
        let bindings = get_keybindings();
        if !bindings
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .matches(data.as_bytes(), "tui.select.cancel")
        {
            return;
        }
        self.signal.abort();
        if let Some(on_abort) = &mut self.on_abort {
            on_abort();
        }
    }
}
