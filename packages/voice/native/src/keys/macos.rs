use std::cell::OnceCell;
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result};
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFMachPort, CFRetained, CFRunLoop, CFRunLoopRunResult, CFString,
    CFType, kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType, CGSessionCopyCurrentDictionary,
};
use tokio::sync::mpsc::UnboundedSender;

use super::{Event, Reason};
use crate::key_press::{Action, Press};

const RIGHT_OPTION_KEYCODE: i64 = 61;
const NX_DEVICELALTKEYMASK: u64 = 0x20;
const NX_DEVICERALTKEYMASK: u64 = 0x40;
const OTHER_MODIFIERS: u64 = NX_DEVICELALTKEYMASK
    | CGEventFlags::MaskCommand.bits()
    | CGEventFlags::MaskControl.bits()
    | CGEventFlags::MaskShift.bits()
    | CGEventFlags::MaskSecondaryFn.bits();

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: &'static CFString;
    fn AXIsProcessTrustedWithOptions(options: &CFDictionary) -> u8;
}

/// Hardware key events reach every logged-in account. Only the account on screen may act on them.
fn on_screen() -> bool {
    let Some(session) = CGSessionCopyCurrentDictionary() else {
        return false;
    };
    let session = unsafe { session.cast_unchecked::<CFString, CFType>() };
    session
        .get(&CFString::from_static_str("kCGSSessionOnConsoleKey"))
        .and_then(|value| value.downcast::<CFBoolean>().ok())
        .is_some_and(|value| value.value())
}

struct State {
    armed: AtomicBool,
    press: Mutex<Press>,
    events: UnboundedSender<Event>,
}

impl State {
    fn key(&self, action: Option<Action>) {
        if let Some(action) = action {
            let _ = self.events.send(Event::Key { action });
        }
    }

    fn unavailable(&self, reason: Reason, message: &'static str) {
        let _ = self.events.send(Event::Unavailable { reason, message });
    }
}

pub(super) struct Monitor {
    state: Arc<State>,
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    pub(super) fn start(events: UnboundedSender<Event>) -> Self {
        let state = Arc::new(State {
            armed: AtomicBool::new(false),
            press: Mutex::default(),
            events,
        });
        let (stop, stopped) = mpsc::channel();
        let worker = state.clone();
        let thread = thread::Builder::new()
            .name("voice-key-tap".into())
            .spawn(move || {
                if let Err(error) = run(&worker, &stopped) {
                    eprintln!("{error:#}");
                    worker.unavailable(
                        Reason::Failed,
                        "The macOS voice key monitor stopped unexpectedly.",
                    );
                }
            });
        match thread {
            Ok(thread) => Self {
                state,
                stop,
                thread: Some(thread),
            },
            Err(error) => {
                eprintln!("could not start voice key monitor thread: {error}");
                state.unavailable(
                    Reason::Failed,
                    "Could not start the macOS voice key monitor.",
                );
                Self {
                    state,
                    stop,
                    thread: None,
                }
            }
        }
    }

    pub(super) fn arm(&self, armed: bool) {
        // Keep disarm and its up event ordered with the tap's press transitions.
        let Ok(mut press) = self.state.press.lock() else {
            return;
        };
        self.state.armed.store(armed, Ordering::Relaxed);
        if !armed {
            self.state.key(press.disarm());
        }
    }

    pub(super) fn close(self) -> Result<()> {
        self.arm(false);
        drop(self.stop);
        if let Some(thread) = self.thread {
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("voice key tap thread panicked"))?;
        }
        Ok(())
    }
}

struct TapContext<'a> {
    state: &'a State,
    tap: OnceCell<CFRetained<CFMachPort>>,
}

fn run(state: &State, stopped: &mpsc::Receiver<()>) -> Result<()> {
    let context = TapContext {
        state,
        tap: OnceCell::new(),
    };
    let mut prompted = false;
    let tap = loop {
        if !matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            return Ok(());
        }
        if let Some(tap) = create_tap(&context) {
            break tap;
        }
        if !prompted {
            unsafe {
                let options =
                    CFDictionary::from_slices(&[kAXTrustedCheckOptionPrompt], &[CFBoolean::new(true)]);
                AXIsProcessTrustedWithOptions(options.as_opaque());
            }
            state.unavailable(Reason::Permission, "Allow Accessibility for your terminal app in System Settings → Privacy & Security → Accessibility.");
            prompted = true;
        }
        if !matches!(
            stopped.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            return Ok(());
        }
    };

    let tap = context.tap.get_or_init(|| tap);
    let result = run_tap(tap, state, stopped);
    tap.invalidate();
    result
}

fn run_tap(tap: &CFMachPort, state: &State, stopped: &mpsc::Receiver<()>) -> Result<()> {
    let run_loop = CFRunLoop::current().context("missing voice key tap run loop")?;
    let source = CFMachPort::new_run_loop_source(None, Some(tap), 0)
        .context("could not create voice key tap run loop source")?;
    let mode = unsafe { kCFRunLoopDefaultMode };
    run_loop.add_source(Some(&source), mode);
    let _ = state.events.send(Event::Listening);

    while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        if CFRunLoop::run_in_mode(mode, 0.25, false) == CFRunLoopRunResult::Finished {
            anyhow::bail!("voice key tap run loop lost its source");
        }
    }
    Ok(())
}

fn create_tap(context: &TapContext<'_>) -> Option<CFRetained<CFMachPort>> {
    let mask = (1 << CGEventType::FlagsChanged.0) | (1 << CGEventType::KeyDown.0);
    [
        CGEventTapLocation::HIDEventTap,
        CGEventTapLocation::SessionEventTap,
    ]
    .into_iter()
    .find_map(|location| {
        // The context outlives the tap, which is invalidated before leaving this thread.
        let tap = unsafe {
            CGEvent::tap_create(
                location,
                CGEventTapPlacement::HeadInsertEventTap,
                // macOS holds back every key press until an active tap answers. A listen-only tap cannot block the keyboard.
                CGEventTapOptions::ListenOnly,
                mask,
                Some(on_event),
                ptr::from_ref(context).cast_mut().cast(),
            )
        }?;
        // Without permission macOS still creates a listen-only tap, but never turns it on.
        CGEvent::tap_enable(&tap, true);
        if CGEvent::tap_is_enabled(&tap) {
            return Some(tap);
        }
        tap.invalidate();
        None
    })
}

unsafe extern "C-unwind" fn on_event(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    context: *mut c_void,
) -> *mut CGEvent {
    let context = unsafe { &*context.cast::<TapContext<'_>>() };
    if matches!(
        kind,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        if let Some(tap) = context.tap.get() {
            CGEvent::tap_enable(tap, true);
        }
        return event.as_ptr();
    }
    let state = context.state;
    if kind == CGEventType::KeyDown {
        if let Ok(mut press) = state.press.lock() {
            state.key(press.key_down());
        }
    } else if kind == CGEventType::FlagsChanged {
        let event_ref = Some(unsafe { event.as_ref() });
        if CGEvent::integer_value_field(event_ref, CGEventField::KeyboardEventKeycode)
            == RIGHT_OPTION_KEYCODE
        {
            let flags = CGEvent::flags(event_ref).bits();
            let on_screen = on_screen();
            if let Ok(mut press) = state.press.lock() {
                state.key(press.right_option(
                    flags & NX_DEVICERALTKEYMASK != 0,
                    flags & OTHER_MODIFIERS != 0,
                    state.armed.load(Ordering::Relaxed) && on_screen,
                ));
            }
        }
    }
    event.as_ptr()
}
