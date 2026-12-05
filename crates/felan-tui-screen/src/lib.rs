//! Terminal screen rendering and input dispatch.

mod color_query;
mod driver;
mod frame;
mod main_screen;
mod overlay;
pub mod program_resume;
pub mod program_status;
mod terminal;
mod tui;
mod wheel_scroll;

pub use color_query::LateColorReply;
pub use driver::{DriveExit, SharedTui, drive, run_local};
#[cfg(unix)]
pub use driver::{drive_unix, drive_unix_with_prepare};
pub use main_screen::{MainScreen, MainScreenOptions, MainScreenState};
pub use overlay::{
    OverlayAnchor, OverlayBounds, OverlayMargin, OverlayOptions, SizeValue, composite_tui_line,
};
pub use program_status::{ProgramState, ProgramStatus, ProgramStatusKind};
pub use terminal::{KeyboardNegotiation, Terminal, parse_keyboard_negotiation};
#[cfg(unix)]
pub use terminal::{ProcessTerminal, UnixInput};
pub use tui::{
    InputAction, ListenerId, OverlayHandle, OverlayMouseHit, OverlayUnfocus, Tui, TuiOptions,
};

pub use tui::AltScreenOptions;
pub use wheel_scroll::{WheelScrollAccelerator, WheelScrollLines};
