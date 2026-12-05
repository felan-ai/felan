//! The agent navigator and the active agent rail.

use std::rc::Rc;

mod navigator;
mod rail_editor;
mod row;

pub use navigator::{
    AgentControl, AgentNavigator, AgentNavigatorOptions, NavigatorEvent, TranscriptSetup,
    navigator_overlay_options,
};
pub use rail_editor::{AgentRailEditor, AgentRailEditorOptions};

pub type Clock = Rc<dyn Fn() -> i64>;
pub const AGENT_NAVIGATOR_SHORTCUT: &str = "alt+a";
