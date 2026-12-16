use serde::{Deserialize, Deserializer, Serialize};
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
macro_rules! strings {
    ($name:ident { $($variant:ident = $wire:literal),+ }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name { $(#[serde(rename = $wire)] $variant),+ }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $wire),+ }
            }
            pub fn from_wire(s: &str) -> Option<Self> {
                match s { $($wire => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}
mod common;
pub mod literal;
pub use common::*;
mod operations;
pub use operations::*;
mod publication;
pub use publication::*;
mod session;
pub use session::*;
mod transport;
pub use transport::*;
mod ui;
pub use ui::*;
mod voice;
pub use voice::*;
