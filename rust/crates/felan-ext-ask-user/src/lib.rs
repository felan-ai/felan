//! Interactive questions and the version 2 ask-user form codec.
pub mod data;
mod normalize;
mod tool;
pub mod ui;

pub use data::ASK_USER_FORM_HINT;
pub use normalize::{
    AskUserOption, AskUserQuestion, AskUserRequest, MAX_ASK_USER_QUESTIONS,
    normalize_ask_user_option, normalize_ask_user_request, prepare_ask_user_arguments,
    validate_ask_user_host_outcome,
};
pub use tool::{AskUserExecution, AskUserExtension, AskUserHost, tool_declaration};
