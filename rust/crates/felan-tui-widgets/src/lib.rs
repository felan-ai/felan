use std::rc::Rc;

mod alt_screen_flash;
mod boxed;
mod image;
mod layout;
mod layout_node;
mod loader;
mod mouse_region;
mod scroll_view;
mod select_list;
mod stack;
mod text;

pub use alt_screen_flash::*;
pub use boxed::Box;
pub use image::*;
pub use layout::*;
pub use layout_node::*;
pub use loader::*;
pub use mouse_region::*;
pub use scroll_view::*;
pub use select_list::*;
pub use stack::*;
pub use text::{Spacer, Text, TruncatedText};

pub type Style = Rc<dyn Fn(&str) -> String>;

fn trim(text: &str) -> &str {
    text.trim_matches(|c| {
        matches!(
            c,
            '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
                | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
        )
    })
}
