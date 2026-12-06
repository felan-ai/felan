use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

const SHIFT: u32 = 1;
const ALT: u32 = 2;
const CTRL: u32 = 4;
const SUPER: u32 = 8;
const LOCKS: u32 = 64 | 128;
const MODIFIERS: [(&str, u32); 4] = [
    ("shift", SHIFT),
    ("ctrl", CTRL),
    ("alt", ALT),
    ("super", SUPER),
];
const SYMBOLS: &[u8] = b"`-=[]\\;',./!@#$%^&*()_+|~{}:<>?";
const SHIFTED_SYMBOLS: &[u8] = b"~!@#$%^&*()_+|{}:<>?";
const ESCAPE: i32 = 27;
const ENTER: i32 = 13;
const KP_ENTER: i32 = 57414;
const TAB: i32 = 9;
const SPACE: i32 = 32;
const BACKSPACE: i32 = 127;
const UP: i32 = -1;
const DOWN: i32 = -2;
const RIGHT: i32 = -3;
const LEFT: i32 = -4;
const CLEAR: i32 = -5;
const DELETE: i32 = -10;
const INSERT: i32 = -11;
const PAGE_UP: i32 = -12;
const PAGE_DOWN: i32 = -13;
const HOME: i32 = -14;
const END: i32 = -15;
const F1: i32 = -21;
const F12: i32 = -32;
const FUNCTION_KEYS: [&str; 12] = [
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
];

pub type KeyId = String;

pub struct Key;

macro_rules! key_helper {
    ($($name:ident => $value:literal),+; $($method:ident => $prefix:literal),+) => {
        impl Key {
            $(pub const $name: &'static str = $value;)+
            pub const NAMED: &'static [(&'static str, &'static str)] = &[$((stringify!($name), $value)),+];
            $(pub fn $method(key: &str) -> KeyId {
                let mut id = String::with_capacity($prefix.len() + key.len());
                id.push_str($prefix);
                id.push_str(key);
                id
            })+
        }
    };
}

key_helper! {
    ESCAPE => "escape", ESC => "esc", ENTER => "enter", RETURN => "return",
    TAB => "tab", SPACE => "space", BACKSPACE => "backspace", DELETE => "delete",
    INSERT => "insert", CLEAR => "clear", HOME => "home", END => "end",
    PAGE_UP => "pageUp", PAGE_DOWN => "pageDown", UP => "up", DOWN => "down",
    LEFT => "left", RIGHT => "right", F1 => "f1", F2 => "f2", F3 => "f3", F4 => "f4",
    F5 => "f5", F6 => "f6", F7 => "f7", F8 => "f8", F9 => "f9", F10 => "f10", F11 => "f11", F12 => "f12",
    BACKTICK => "`", HYPHEN => "-", EQUALS => "=", LEFTBRACKET => "[", RIGHTBRACKET => "]",
    BACKSLASH => "\\", SEMICOLON => ";", QUOTE => "'", COMMA => ",", PERIOD => ".", SLASH => "/",
    EXCLAMATION => "!", AT => "@", HASH => "#", DOLLAR => "$", PERCENT => "%", CARET => "^",
    AMPERSAND => "&", ASTERISK => "*", LEFTPAREN => "(", RIGHTPAREN => ")", UNDERSCORE => "_",
    PLUS => "+", PIPE => "|", TILDE => "~", LEFTBRACE => "{", RIGHTBRACE => "}", COLON => ":",
    LESSTHAN => "<", GREATERTHAN => ">", QUESTION => "?";
    ctrl => "ctrl+", shift => "shift+", alt => "alt+", super_key => "super+",
    ctrl_shift => "ctrl+shift+", shift_ctrl => "shift+ctrl+", ctrl_alt => "ctrl+alt+",
    alt_ctrl => "alt+ctrl+", shift_alt => "shift+alt+", alt_shift => "alt+shift+",
    ctrl_super => "ctrl+super+", super_ctrl => "super+ctrl+", shift_super => "shift+super+",
    super_shift => "super+shift+", alt_super => "alt+super+", super_alt => "super+alt+",
    ctrl_shift_alt => "ctrl+shift+alt+", ctrl_shift_super => "ctrl+shift+super+"
}

#[derive(Clone, Copy, Debug, Default)]
pub struct KeyContext {
    pub kitty_protocol_active: bool,
    pub windows_terminal: bool,
}

static KITTY_PROTOCOL_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn set_kitty_protocol_active(active: bool) {
    KITTY_PROTOCOL_ACTIVE.store(active, Ordering::Relaxed);
}

pub fn is_kitty_protocol_active() -> bool {
    KITTY_PROTOCOL_ACTIVE.load(Ordering::Relaxed)
}

impl KeyContext {
    pub(crate) fn for_input(data: &[u8]) -> Self {
        let env_present = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        Self {
            kitty_protocol_active: is_kitty_protocol_active(),
            windows_terminal: data == b"\x08"
                && env_present("WT_SESSION")
                && !["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
                    .into_iter()
                    .any(env_present),
        }
    }

    pub fn matches_key(self, data: &[u8], id: &str) -> bool {
        BindingKey::parse(id).is_some_and(|key| self.matches_binding(data, key))
    }

    pub fn parse_key(self, data: &[u8]) -> Option<KeyId> {
        if let Some(key) = parse_kitty(data) {
            let (codepoint, modifiers) = logical_symbol(key.shifted, key.bits(), SYMBOLS)
                .unwrap_or((key.codepoint, key.bits()));
            return format_parsed(codepoint, modifiers, key.base);
        }
        if let Some(key) = parse_modify_other_keys(data) {
            let (codepoint, modifiers) =
                logical_symbol(Some(key.codepoint), key.bits(), SHIFTED_SYMBOLS)
                    .unwrap_or((key.codepoint, key.bits()));
            return format_parsed(codepoint, modifiers, None);
        }
        // These terminals' Home and End aliases match bindings but do not parse to a key ID.
        if matches!(data, b"\x1b[1~" | b"\x1b[4~") {
            return None;
        }
        if let Some((codepoint, modifiers)) = legacy_function(data, self.kitty_protocol_active) {
            return format_key(named_key(codepoint)?, modifiers);
        }
        let key = match data {
            b"\x1b" => "escape",
            b"\x1c" => "ctrl+\\",
            b"\x1d" => "ctrl+]",
            b"\x1f" => "ctrl+-",
            b"\x1b\x1b" => "ctrl+alt+[",
            b"\x1b\x1c" => "ctrl+alt+\\",
            b"\x1b\x1d" => "ctrl+alt+]",
            b"\x1b\x1f" => "ctrl+alt+-",
            b"\t" => "tab",
            b"\n" | b"\x1b\r" if self.kitty_protocol_active => "shift+enter",
            b"\r" | b"\n" | b"\x1bOM" => "enter",
            b"\x00" => "ctrl+space",
            b" " => "space",
            b"\x08" if self.windows_terminal => "ctrl+backspace",
            b"\x08" | b"\x7f" => "backspace",
            b"\x1b[Z" => "shift+tab",
            b"\x1b\r" => "alt+enter",
            b"\x1b " if !self.kitty_protocol_active => "alt+space",
            b"\x1b\x7f" | b"\x1b\x08" => "alt+backspace",
            [0x1b, code @ 1..=26] if !self.kitty_protocol_active => {
                return Some(Key::ctrl_alt(
                    char::from(code + 96).encode_utf8(&mut [0; 4]),
                ));
            }
            [0x1b, code] if !self.kitty_protocol_active && is_printable_id(*code) => {
                return Some(Key::alt(char::from(*code).encode_utf8(&mut [0; 4])));
            }
            [code @ 1..=26] => {
                return Some(Key::ctrl(char::from(code + 96).encode_utf8(&mut [0; 4])));
            }
            [code @ 32..=126] => return Some(char::from(*code).to_string()),
            _ => return None,
        };
        Some(key.into())
    }

    pub(crate) fn matches_binding(self, data: &[u8], key: BindingKey) -> bool {
        let BindingKey { codepoint, mods } = key;
        let kitty = || parse_kitty(data).is_some_and(|seq| matches_kitty(seq, codepoint, mods));
        let modify = || {
            parse_modify_other_keys(data).is_some_and(|seq| {
                seq.codepoint == f64::from(codepoint) && seq.modifier == f64::from(mods)
            })
        };
        match codepoint {
            ESCAPE => mods == 0 && (data == b"\x1b" || kitty() || modify()),
            SPACE => {
                (mods == 0 && data == b" ")
                    || (!self.kitty_protocol_active
                        && ((mods == CTRL && data == b"\x00") || (mods == ALT && data == b"\x1b ")))
                    || kitty()
                    || modify()
            }
            TAB => {
                (mods == 0 && data == b"\t")
                    || (mods == SHIFT && data == b"\x1b[Z")
                    || kitty()
                    || (mods != 0 && modify())
            }
            ENTER => {
                let raw = match mods {
                    0 => {
                        data == b"\r"
                            || data == b"\x1bOM"
                            || (!self.kitty_protocol_active && data == b"\n")
                    }
                    SHIFT => self.kitty_protocol_active && matches!(data, b"\x1b\r" | b"\n"),
                    ALT => !self.kitty_protocol_active && data == b"\x1b\r",
                    _ => false,
                };
                raw || parse_kitty(data).is_some_and(|seq| {
                    matches_kitty(seq, ENTER, mods) || matches_kitty(seq, KP_ENTER, mods)
                }) || (mods != 0 && modify())
            }
            BACKSPACE => {
                let raw = match mods {
                    0 => data == b"\x7f" || (!self.windows_terminal && data == b"\x08"),
                    CTRL => self.windows_terminal && data == b"\x08",
                    ALT => matches!(data, b"\x1b\x7f" | b"\x1b\x08"),
                    _ => false,
                };
                raw || kitty() || modify()
            }
            F12..=UP => {
                legacy_function(data, self.kitty_protocol_active) == Some((codepoint, mods))
                    || (codepoint != CLEAR && kitty())
            }
            _ => {
                let byte = codepoint as u8;
                let raw_ctrl = match byte {
                    b'a'..=b'z' | b'[' | b'\\' | b']' | b'_' => Some(byte & 0x1f),
                    b'-' => Some(31),
                    _ => None,
                };
                let raw = match mods {
                    0 => data == [byte],
                    SHIFT => byte.is_ascii_lowercase() && data == [byte.to_ascii_uppercase()],
                    CTRL => raw_ctrl.is_some_and(|raw| data == [raw]),
                    ALT => !self.kitty_protocol_active && data == [0x1b, byte],
                    m if m == CTRL | ALT => {
                        !self.kitty_protocol_active
                            && raw_ctrl.is_some_and(|raw| data == [0x1b, raw])
                    }
                    _ => false,
                };
                raw || kitty()
                    || parse_modify_other_keys(data).is_some_and(|seq| {
                        let codepoint = f64::from(codepoint);
                        (seq.modifier == f64::from(mods)
                            && shifted_identity(seq.codepoint, seq.bits()) == codepoint)
                            || logical_symbol(Some(seq.codepoint), seq.bits(), SHIFTED_SYMBOLS)
                                .is_some_and(|(cp, bits)| {
                                    cp == codepoint && f64::from(bits) == f64::from(mods)
                                })
                    })
            }
        }
    }
}

pub fn parse_key(data: &[u8]) -> Option<KeyId> {
    KeyContext::for_input(data).parse_key(data)
}

pub fn matches_key(data: &[u8], id: &str) -> bool {
    KeyContext::for_input(data).matches_key(data, id)
}

pub fn is_key_release(data: &[u8]) -> bool {
    contains_event_marker(data, b'3')
}

pub fn is_key_repeat(data: &[u8]) -> bool {
    contains_event_marker(data, b'2')
}

fn contains_event_marker(data: &[u8], event: u8) -> bool {
    data.windows(3)
        .any(|w| w[0] == b':' && w[1] == event && b"u~ABCDHFPQS".contains(&w[2]))
        && !data.windows(6).any(|w| w == b"\x1b[200~")
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BindingKey {
    codepoint: i32,
    mods: u32,
}

impl BindingKey {
    pub(crate) fn parse(id: &str) -> Option<Self> {
        let id = if id.bytes().any(|byte| byte.is_ascii_uppercase()) || !id.is_ascii() {
            Cow::Owned(id.to_lowercase())
        } else {
            Cow::Borrowed(id)
        };
        let mut key = id.as_ref();
        let mut mods = 0;
        while let Some((name, rest)) = key.split_once('+') {
            if key == "+" {
                break;
            }
            let mask = MODIFIERS.iter().find(|(modifier, _)| *modifier == name)?.1;
            if mods & mask != 0 {
                return None;
            }
            mods |= mask;
            key = rest;
        }
        let codepoint = match key {
            "esc" | "escape" => ESCAPE,
            "return" | "enter" => ENTER,
            "tab" => TAB,
            "space" => SPACE,
            "backspace" => BACKSPACE,
            "delete" => DELETE,
            "insert" => INSERT,
            "clear" => CLEAR,
            "home" => HOME,
            "end" => END,
            "pageup" => PAGE_UP,
            "pagedown" => PAGE_DOWN,
            "up" => UP,
            "down" => DOWN,
            "left" => LEFT,
            "right" => RIGHT,
            _ => match key.as_bytes() {
                [byte] if is_printable_id(*byte) => i32::from(*byte),
                _ => F1 - FUNCTION_KEYS.iter().position(|name| *name == key)? as i32,
            },
        };
        Some(Self { codepoint, mods })
    }
}

fn is_printable_id(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit() || SYMBOLS.contains(&byte)
}

fn legacy_function(data: &[u8], kitty_active: bool) -> Option<(i32, u32)> {
    Some(match data {
        b"\x1b[A" | b"\x1bOA" => (UP, 0),
        b"\x1b[B" | b"\x1bOB" => (DOWN, 0),
        b"\x1b[C" | b"\x1bOC" => (RIGHT, 0),
        b"\x1b[D" | b"\x1bOD" => (LEFT, 0),
        b"\x1b[H" | b"\x1bOH" | b"\x1b[1~" | b"\x1b[7~" => (HOME, 0),
        b"\x1b[F" | b"\x1bOF" | b"\x1b[4~" | b"\x1b[8~" => (END, 0),
        b"\x1b[2~" => (INSERT, 0),
        b"\x1b[3~" => (DELETE, 0),
        b"\x1b[5~" | b"\x1b[[5~" => (PAGE_UP, 0),
        b"\x1b[6~" | b"\x1b[[6~" => (PAGE_DOWN, 0),
        b"\x1b[E" | b"\x1bOE" => (CLEAR, 0),
        b"\x1b[a" => (UP, SHIFT),
        b"\x1b[b" => (DOWN, SHIFT),
        b"\x1b[c" => (RIGHT, SHIFT),
        b"\x1b[d" => (LEFT, SHIFT),
        b"\x1b[e" => (CLEAR, SHIFT),
        b"\x1b[2$" => (INSERT, SHIFT),
        b"\x1b[3$" => (DELETE, SHIFT),
        b"\x1b[5$" => (PAGE_UP, SHIFT),
        b"\x1b[6$" => (PAGE_DOWN, SHIFT),
        b"\x1b[7$" => (HOME, SHIFT),
        b"\x1b[8$" => (END, SHIFT),
        b"\x1bOa" => (UP, CTRL),
        b"\x1bOb" => (DOWN, CTRL),
        b"\x1bOc" => (RIGHT, CTRL),
        b"\x1bOd" => (LEFT, CTRL),
        b"\x1bOe" => (CLEAR, CTRL),
        b"\x1b[2^" => (INSERT, CTRL),
        b"\x1b[3^" => (DELETE, CTRL),
        b"\x1b[5^" => (PAGE_UP, CTRL),
        b"\x1b[6^" => (PAGE_DOWN, CTRL),
        b"\x1b[7^" => (HOME, CTRL),
        b"\x1b[8^" => (END, CTRL),
        b"\x1bp" => (UP, ALT),
        b"\x1bn" => (DOWN, ALT),
        b"\x1bb" => (LEFT, ALT),
        b"\x1bf" => (RIGHT, ALT),
        b"\x1bB" if !kitty_active => (LEFT, ALT),
        b"\x1bF" if !kitty_active => (RIGHT, ALT),
        b"\x1bOP" | b"\x1b[11~" | b"\x1b[[A" => (F1, 0),
        b"\x1bOQ" | b"\x1b[12~" | b"\x1b[[B" => (F1 - 1, 0),
        b"\x1bOR" | b"\x1b[13~" | b"\x1b[[C" => (F1 - 2, 0),
        b"\x1bOS" | b"\x1b[14~" | b"\x1b[[D" => (F1 - 3, 0),
        b"\x1b[15~" | b"\x1b[[E" => (F1 - 4, 0),
        b"\x1b[17~" => (F1 - 5, 0),
        b"\x1b[18~" => (F1 - 6, 0),
        b"\x1b[19~" => (F1 - 7, 0),
        b"\x1b[20~" => (F1 - 8, 0),
        b"\x1b[21~" => (F1 - 9, 0),
        b"\x1b[23~" => (F1 - 10, 0),
        b"\x1b[24~" => (F12, 0),
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyEventType {
    Press,
    Repeat,
    Release,
}

#[derive(Clone, Copy)]
struct Sequence {
    codepoint: f64,
    modifier: f64,
    shifted: Option<f64>,
    base: Option<f64>,
}

impl Sequence {
    fn simple(codepoint: f64, modifier: f64) -> Self {
        Self {
            codepoint,
            modifier,
            shifted: None,
            base: None,
        }
    }

    fn bits(self) -> u32 {
        js_bits(self.modifier)
    }
}

fn digits(input: &mut &[u8]) -> Option<f64> {
    let len = input
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if len == 0 {
        return None;
    }
    let (number, rest) = input.split_at(len);
    *input = rest;
    if len <= 15 {
        Some(
            number
                .iter()
                .fold(0_u64, |n, digit| n * 10 + u64::from(digit - b'0')) as f64,
        )
    } else {
        std::str::from_utf8(number).ok()?.parse().ok()
    }
}

fn eat(input: &mut &[u8], byte: u8) -> bool {
    if let Some(rest) = input.strip_prefix(&[byte]) {
        *input = rest;
        true
    } else {
        false
    }
}

fn js_bits(number: f64) -> u32 {
    if (0.0..=f64::from(u32::MAX)).contains(&number) {
        number as u32
    } else {
        number.rem_euclid(4_294_967_296.0) as u32
    }
}

fn alternate_codes(input: &mut &[u8]) -> Option<(f64, Option<f64>, Option<f64>)> {
    let primary = digits(input)?;
    let shifted = if eat(input, b':') {
        digits(input)
    } else {
        None
    };
    let base = if eat(input, b':') {
        Some(digits(input)?)
    } else {
        None
    };
    Some((primary, shifted, base))
}

fn modifier_and_event(input: &mut &[u8]) -> Option<f64> {
    let modifier = if eat(input, b';') {
        digits(input)? - 1.0
    } else {
        0.0
    };
    if eat(input, b':') {
        digits(input)?;
    }
    input.is_empty().then_some(modifier)
}

fn parse_csi_u(data: &[u8]) -> Option<Sequence> {
    let mut payload = data.strip_prefix(b"\x1b[")?.strip_suffix(b"u")?;
    let (codepoint, shifted, base) = alternate_codes(&mut payload)?;
    let modifier = modifier_and_event(&mut payload)?;
    Some(Sequence {
        codepoint,
        modifier,
        shifted,
        base,
    })
}

pub(crate) fn unmodified_kitty_printable(data: &[u8]) -> Option<f64> {
    let mut payload = data.strip_prefix(b"\x1b[")?.strip_suffix(b"u")?;
    let (codepoint, _, _) = alternate_codes(&mut payload)?;
    (payload.is_empty() && codepoint >= 32.0).then_some(codepoint)
}

fn parse_kitty(data: &[u8]) -> Option<Sequence> {
    let (&final_byte, mut payload) = data.strip_prefix(b"\x1b[")?.split_last()?;
    if final_byte == b'u' {
        return parse_csi_u(data);
    }
    let key = match final_byte {
        b'~' => match digits(&mut payload)? {
            2.0 => INSERT,
            3.0 => DELETE,
            5.0 => PAGE_UP,
            6.0 => PAGE_DOWN,
            7.0 => HOME,
            8.0 => END,
            11.0 => F1,
            12.0 => F1 - 1,
            13.0 => F1 - 2,
            14.0 => F1 - 3,
            15.0 => F1 - 4,
            17.0 => F1 - 5,
            18.0 => F1 - 6,
            19.0 => F1 - 7,
            20.0 => F1 - 8,
            21.0 => F1 - 9,
            23.0 => F1 - 10,
            24.0 => F12,
            _ => return None,
        },
        b'A'..=b'D' | b'H' | b'F' | b'P' | b'Q' | b'S' => {
            if !(payload.starts_with(b"1;")
                || payload.is_empty() && matches!(final_byte, b'P' | b'Q' | b'S'))
            {
                return None;
            }
            if !payload.is_empty() {
                payload = &payload[1..];
            }
            match final_byte {
                b'A' => UP,
                b'B' => DOWN,
                b'C' => RIGHT,
                b'D' => LEFT,
                b'F' => END,
                b'H' => HOME,
                b'P' => F1,
                b'Q' => F1 - 1,
                _ => F1 - 3,
            }
        }
        _ => return None,
    };
    Some(Sequence::simple(
        f64::from(key),
        modifier_and_event(&mut payload)?,
    ))
}

fn parse_modify_other_keys(data: &[u8]) -> Option<Sequence> {
    let mut payload = data.strip_prefix(b"\x1b[27;")?.strip_suffix(b"~")?;
    let modifier = digits(&mut payload)? - 1.0;
    if !eat(&mut payload, b';') {
        return None;
    }
    let codepoint = digits(&mut payload)?;
    payload
        .is_empty()
        .then_some(Sequence::simple(codepoint, modifier))
}

fn normalize_keypad(codepoint: f64) -> f64 {
    if (57399.0..=57408.0).contains(&codepoint) {
        return codepoint - 57399.0 + 48.0;
    }
    f64::from(match codepoint {
        57409.0 => b'.'.into(),
        57410.0 => b'/'.into(),
        57411.0 => b'*'.into(),
        57412.0 => b'-'.into(),
        57413.0 => b'+'.into(),
        57415.0 => b'='.into(),
        57416.0 => b','.into(),
        57417.0 => LEFT,
        57418.0 => RIGHT,
        57419.0 => UP,
        57420.0 => DOWN,
        57421.0 => PAGE_UP,
        57422.0 => PAGE_DOWN,
        57423.0 => HOME,
        57424.0 => END,
        57425.0 => INSERT,
        57426.0 => DELETE,
        _ => return codepoint,
    })
}

fn shifted_identity(codepoint: f64, modifiers: u32) -> f64 {
    if modifiers & SHIFT != 0 && (65.0..=90.0).contains(&codepoint) {
        codepoint + 32.0
    } else {
        codepoint
    }
}

fn symbol_as_utf16(codepoint: f64, symbols: &[u8]) -> Option<u8> {
    let unit = js_bits(codepoint) as u16;
    u8::try_from(unit)
        .ok()
        .filter(|byte| symbols.contains(byte))
}

fn logical_symbol(codepoint: Option<f64>, modifiers: u32, symbols: &[u8]) -> Option<(f64, u32)> {
    if modifiers & SHIFT == 0 {
        return None;
    }
    let normalized = normalize_keypad(codepoint?);
    symbol_as_utf16(normalized, symbols)?;
    Some((normalized, modifiers & !SHIFT))
}

fn matches_kitty(sequence: Sequence, expected: i32, mods: u32) -> bool {
    let actual_mods = sequence.bits() & !LOCKS;
    let codepoint = shifted_identity(normalize_keypad(sequence.codepoint), sequence.bits());
    let expected = f64::from(expected);
    if let Some((logical, bits)) = logical_symbol(sequence.shifted, actual_mods, SYMBOLS)
        && bits == mods
        && logical == expected
    {
        return true;
    }
    actual_mods == mods
        && (codepoint == expected
            || (sequence.base == Some(expected)
                && !(97.0..=122.0).contains(&codepoint)
                && symbol_as_utf16(codepoint, SYMBOLS).is_none()))
}

fn format_key(key: &str, modifiers: u32) -> Option<KeyId> {
    let modifiers = modifiers & !LOCKS;
    if modifiers & !(SHIFT | CTRL | ALT | SUPER) != 0 {
        return None;
    }
    let mut id = String::with_capacity(key.len() + if modifiers == 0 { 0 } else { 21 });
    for (name, bit) in MODIFIERS {
        if modifiers & bit != 0 {
            id.push_str(name);
            id.push('+');
        }
    }
    id.push_str(key);
    Some(id)
}

fn named_key(codepoint: i32) -> Option<&'static str> {
    Some(match codepoint {
        ESCAPE => "escape",
        TAB => "tab",
        ENTER | KP_ENTER => "enter",
        SPACE => "space",
        BACKSPACE => "backspace",
        DELETE => "delete",
        INSERT => "insert",
        HOME => "home",
        END => "end",
        PAGE_UP => "pageUp",
        PAGE_DOWN => "pageDown",
        UP => "up",
        DOWN => "down",
        LEFT => "left",
        RIGHT => "right",
        CLEAR => "clear",
        F12..=F1 => FUNCTION_KEYS[(F1 - codepoint) as usize],
        _ => return None,
    })
}

fn format_parsed(codepoint: f64, modifiers: u32, base: Option<f64>) -> Option<KeyId> {
    let identity = shifted_identity(normalize_keypad(codepoint), modifiers);
    let codepoint = if (97.0..=122.0).contains(&identity)
        || (48.0..=57.0).contains(&identity)
        || symbol_as_utf16(identity, SYMBOLS).is_some()
    {
        identity
    } else {
        base.unwrap_or(identity)
    };
    if codepoint == f64::from(codepoint as i32)
        && codepoint != f64::from(CLEAR)
        && let Some(name) = named_key(codepoint as i32)
    {
        return format_key(name, modifiers);
    }
    let byte = if (97.0..=122.0).contains(&codepoint) || (48.0..=57.0).contains(&codepoint) {
        codepoint as u8
    } else {
        symbol_as_utf16(codepoint, SYMBOLS)?
    };
    format_key(char::from(byte).encode_utf8(&mut [0; 4]), modifiers)
}

pub fn decode_kitty_printable(data: &[u8]) -> Option<char> {
    let key = parse_csi_u(data)?;
    let mods = key.bits() & !LOCKS;
    if mods & !SHIFT != 0 || !key.codepoint.is_finite() {
        return None;
    }
    let codepoint = normalize_keypad(if mods & SHIFT != 0 {
        key.shifted.unwrap_or(key.codepoint)
    } else {
        key.codepoint
    });
    if (57344.0..=63743.0).contains(&codepoint) {
        return None;
    }
    printable_char(codepoint)
}

pub fn decode_printable_key(data: &[u8]) -> Option<char> {
    decode_kitty_printable(data).or_else(|| {
        let key = parse_modify_other_keys(data)?;
        (key.bits() & !(LOCKS | SHIFT) == 0)
            .then(|| printable_char(key.codepoint))
            .flatten()
    })
}

fn printable_char(codepoint: f64) -> Option<char> {
    if !(32.0..=1_114_111.0).contains(&codepoint) || (127.0..=159.0).contains(&codepoint) {
        return None;
    }
    char::from_u32(codepoint as u32)
}
