//! Terminal input parsing and editor input state.

pub mod keybindings;
pub mod keys;
pub mod kill_ring;
pub mod stdin_buffer;
pub mod undo_stack;

pub use keybindings::{
    KeybindingConflict, KeybindingDefinition, KeybindingDefinitions, KeybindingValue,
    KeybindingsConfig, KeybindingsManager, SharedKeybindings, TUI_KEYBINDINGS, get_keybindings,
    get_select_page_index, set_keybindings,
};
pub use keys::{
    Key, KeyContext, KeyEventType, KeyId, decode_kitty_printable, decode_printable_key,
    is_key_release, is_key_repeat, is_kitty_protocol_active, matches_key, parse_key,
    set_kitty_protocol_active,
};
pub use kill_ring::{KillRing, KillRingPushOptions};
pub use stdin_buffer::{
    BRACKETED_PASTE_END, BRACKETED_PASTE_START, DEFAULT_ESCAPE_TIMEOUT_MS,
    DEFAULT_SEQUENCE_TIMEOUT_MS, InputEvent, StdinBuffer, StdinBufferOptions,
};
pub use undo_stack::UndoStack;
