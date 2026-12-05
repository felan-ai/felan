mod layout;
mod preferences;

pub use layout::{AnnotatedRow, SingleSelectRows, render_single_select_rows};
pub use preferences::{
    AskUserConfig, DisplayMode, ShortcutOverride, SingleSelectLayout, normalize_ask_user_shortcut,
};

mod form;
mod select;

pub use felan_ext_ask_user::{ASK_USER_FORM_HINT, AskUserQuestion, AskUserRequest};
pub use form::{
    AskUserForm, AskUserOptions, AskUserOutcome, CancellationReason, FormEnvironment,
    QuestionAnswer, Response,
};

mod tool;
pub use tool::ask_user_tool_presentation;

mod generic;
mod host;
mod presenter;

pub use generic::{GenericTuiDriver, create_generic_tui_driver};
pub use host::{
    CustomAnswer, CustomDialog, DialogOptions, DialogResult, FormHost, MountedDialog, NoticeLevel,
    OverlayChange, OverlayToggle,
};
pub use presenter::{
    AskUserPresenter, ProgressCallback, create_tui_ask_user_presenter, present_ask_user_form,
};
