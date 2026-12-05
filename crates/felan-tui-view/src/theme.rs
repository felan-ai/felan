use std::{collections::HashMap, rc::Rc, sync::LazyLock};

use felan_tui_core::{
    colors::{
        Color, TerminalColorMode, background_ansi, color_to_oklch, foreground_ansi, parse_color,
    },
    terminal_colors::TerminalColorScheme,
    utils::is_whitespace_char,
};
use felan_tui_input::KeybindingsManager;
use felan_tui_markdown::MarkdownTheme;
use felan_tui_widgets::{SelectListTheme, Style};
use regex::Regex;
use serde_json::{Map, Value};

pub const THEME_BYTES: usize = 128 * 1024;
pub type Appearance = TerminalColorScheme;

macro_rules! tokens {
    ($ty:ident { $($variant:ident: $name:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum $ty { $($variant),+ }
        impl $ty {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub fn name(self) -> &'static str { match self { $(Self::$variant => $name),+ } }
            pub fn from_name(name: &str) -> Option<Self> {
                match name { $($name => Some(Self::$variant)),+, _ => None }
            }
        }
    };
}

tokens!(ThemeColor {
    Accent: "accent",
    Border: "border",
    BorderAccent: "borderAccent",
    BorderMuted: "borderMuted",
    Success: "success",
    Error: "error",
    Warning: "warning",
    Muted: "muted",
    Dim: "dim",
    Text: "text",
    ThinkingText: "thinkingText",
    ScrollbarTrack: "scrollbarTrack",
    ScrollbarThumb: "scrollbarThumb",
    SearchMatchText: "searchMatchText",
    UserMessageText: "userMessageText",
    CustomMessageText: "customMessageText",
    CustomMessageLabel: "customMessageLabel",
    ToolTitle: "toolTitle",
    ToolOutput: "toolOutput",
    MdHeading: "mdHeading",
    MdLink: "mdLink",
    MdLinkUrl: "mdLinkUrl",
    MdCode: "mdCode",
    MdCodeBlock: "mdCodeBlock",
    MdCodeBlockBorder: "mdCodeBlockBorder",
    MdQuote: "mdQuote",
    MdQuoteBorder: "mdQuoteBorder",
    MdHr: "mdHr",
    MdListBullet: "mdListBullet",
    ToolDiffAdded: "toolDiffAdded",
    ToolDiffRemoved: "toolDiffRemoved",
    ToolDiffContext: "toolDiffContext",
    SyntaxComment: "syntaxComment",
    SyntaxKeyword: "syntaxKeyword",
    SyntaxFunction: "syntaxFunction",
    SyntaxVariable: "syntaxVariable",
    SyntaxString: "syntaxString",
    SyntaxNumber: "syntaxNumber",
    SyntaxType: "syntaxType",
    SyntaxOperator: "syntaxOperator",
    SyntaxPunctuation: "syntaxPunctuation",
    ThinkingOff: "thinkingOff",
    ThinkingMinimal: "thinkingMinimal",
    ThinkingLow: "thinkingLow",
    ThinkingMedium: "thinkingMedium",
    ThinkingHigh: "thinkingHigh",
    ThinkingXhigh: "thinkingXhigh",
    ThinkingMax: "thinkingMax",
    BashMode: "bashMode",
});

tokens!(ThemeBg {
    SelectedBg: "selectedBg",
    SearchMatchBg: "searchMatchBg",
    UserMessageBg: "userMessageBg",
    CustomMessageBg: "customMessageBg",
    ToolPendingBg: "toolPendingBg",
    ToolSuccessBg: "toolSuccessBg",
    ToolErrorBg: "toolErrorBg",
});

impl ThemeColor {
    fn fallback(self) -> Option<Self> {
        match self {
            Self::ScrollbarTrack => Some(Self::Muted),
            Self::ScrollbarThumb | Self::SearchMatchText => Some(Self::Text),
            Self::ThinkingMax => Some(Self::ThinkingXhigh),
            _ => None,
        }
    }

    pub fn thinking_border(level: &str) -> Self {
        match level {
            "minimal" => Self::ThinkingMinimal,
            "low" => Self::ThinkingLow,
            "medium" => Self::ThinkingMedium,
            "high" => Self::ThinkingHigh,
            "xhigh" => Self::ThinkingXhigh,
            "max" => Self::ThinkingMax,
            _ => Self::ThinkingOff,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ThemeOptions {
    pub mode: TerminalColorMode,
    pub attributes: bool,
}

#[derive(Debug)]
struct Slot {
    ansi: String,
    color: Option<Color>,
    dim: bool,
}

impl Slot {
    fn new(color: Option<Color>, dim: bool, bg: bool, mode: TerminalColorMode) -> Self {
        let mut ansi = match (color, bg) {
            (None, false) => "\x1b[39m".into(),
            (None, true) => "\x1b[49m".into(),
            (Some(color), false) => foreground_ansi(color, mode),
            (Some(color), true) => background_ansi(color, mode),
        };
        if dim {
            ansi.push_str("\x1b[2m");
        }
        Self { ansi, color, dim }
    }
}

#[derive(Debug)]
pub struct Theme {
    name: String,
    own_appearance: Option<Appearance>,
    options: ThemeOptions,
    foreground: Vec<Slot>,
    background: Vec<Slot>,
    canvas: Option<String>,
}

impl Theme {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn mode(&self) -> TerminalColorMode {
        self.options.mode
    }
    pub fn appearance(&self, terminal: Appearance) -> Appearance {
        self.own_appearance.unwrap_or(terminal)
    }
    pub fn fg_ansi(&self, token: ThemeColor) -> &str {
        &self.foreground[token as usize].ansi
    }
    pub fn bg_ansi(&self, token: ThemeBg) -> &str {
        &self.background[token as usize].ansi
    }
    pub fn fg(&self, token: ThemeColor, text: &str) -> String {
        let slot = &self.foreground[token as usize];
        let close = if slot.dim { "\x1b[22;39m" } else { "\x1b[39m" };
        format!("{}{text}{close}", slot.ansi)
    }
    pub fn bg(&self, token: ThemeBg, text: &str) -> String {
        format!("{}{text}\x1b[49m", self.bg_ansi(token))
    }
    pub fn bold(&self, text: &str) -> String {
        self.attribute(text, "\x1b[1m", "\x1b[22m")
    }
    pub fn italic(&self, text: &str) -> String {
        self.attribute(text, "\x1b[3m", "\x1b[23m")
    }
    pub fn underline(&self, text: &str) -> String {
        self.attribute(text, "\x1b[4m", "\x1b[24m")
    }
    pub fn inverse(&self, text: &str) -> String {
        self.attribute(text, "\x1b[7m", "\x1b[27m")
    }
    pub fn strikethrough(&self, text: &str) -> String {
        self.attribute(text, "\x1b[9m", "\x1b[29m")
    }

    fn attribute(&self, text: &str, open: &str, close: &str) -> String {
        if text.is_empty() || !self.options.attributes {
            return text.into();
        }
        let mut out = String::with_capacity(open.len() + text.len() + close.len());
        out.push_str(open);
        let mut rest = text;
        while let Some(index) = rest.find('\n') {
            let (line, ending) = rest[..index]
                .strip_suffix('\r')
                .map_or((&rest[..index], "\n"), |line| (line, "\r\n"));
            append_reopened(&mut out, line, open, close);
            out.push_str(close);
            out.push_str(ending);
            out.push_str(open);
            rest = &rest[index + 1..];
        }
        append_reopened(&mut out, rest, open, close);
        out.push_str(close);
        out
    }

    pub fn terminal_write(&self, text: &str) -> String {
        static SGR: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\x1b\[([0-9;]*)m").expect("valid SGR pattern"));
        let fg = self.fg_ansi(ThemeColor::Text);
        let bg = self
            .canvas
            .as_deref()
            .unwrap_or_else(|| self.bg_ansi(ThemeBg::CustomMessageBg));
        let mut out = String::with_capacity(fg.len() + bg.len() + text.len());
        out.push_str(fg);
        out.push_str(bg);
        let mut end = 0;
        for entry in SGR.captures_iter(text) {
            let matched = entry.get(0).expect("whole SGR match");
            out.push_str(&text[end..matched.start()]);
            end = matched.end();
            let mut codes = entry[1].split(';').peekable();
            while let Some(code) = codes.next() {
                let number = code.trim_start_matches('0');
                out.push_str("\x1b[");
                out.push_str(code);
                if matches!(number, "38" | "48" | "58") {
                    let count = match codes.peek() {
                        Some(&"2") => 4,
                        Some(&"5") => 2,
                        _ => 0,
                    };
                    for part in codes.by_ref().take(count) {
                        out.push(';');
                        out.push_str(part);
                    }
                }
                out.push('m');
                match number {
                    "" => {
                        out.push_str(fg);
                        out.push_str(bg);
                    }
                    "39" => out.push_str(fg),
                    "49" => out.push_str(bg),
                    _ => (),
                }
            }
        }
        out.push_str(&text[end..]);
        out
    }
}

fn append_reopened(out: &mut String, mut text: &str, open: &str, close: &str) {
    while let Some((before, after)) = text.split_once(close) {
        out.push_str(before);
        out.push_str(close);
        out.push_str(open);
        text = after;
    }
    out.push_str(text);
}

pub fn theme_name(value: &str) -> Result<&str, String> {
    if value.is_empty()
        || value.len() > 128
        || matches!(value, "." | "..")
        || value
            .bytes()
            .any(|b| matches!(b, b'/' | b'\\' | 0..=31 | 127))
        || value.trim_matches(whitespace) != value
    {
        return Err("Invalid client theme name.".into());
    }
    Ok(value)
}

pub fn theme_setting(value: &str) -> Result<&str, String> {
    if value.len() > 257 {
        return Err("Invalid client theme setting.".into());
    }
    if value.split('/').count() > 2 {
        return Err("Use a theme name or a light/dark theme pair.".into());
    }
    for name in value.split('/') {
        theme_name(name)?;
    }
    Ok(value)
}

fn whitespace(c: char) -> bool {
    is_whitespace_char(c.encode_utf8(&mut [0; 4]))
}

fn record(value: &Value) -> Result<&Map<String, Value>, String> {
    let object = value.as_object().ok_or("Invalid client theme object.")?;
    if ["__proto__", "constructor", "prototype"]
        .iter()
        .any(|key| object.contains_key(*key))
    {
        return Err("Invalid client theme key.".into());
    }
    Ok(object)
}

fn resolve_color<'a>(
    mut value: &'a Value,
    vars: Option<&'a Map<String, Value>>,
) -> Result<Option<Color>, String> {
    let mut depth = 0;
    loop {
        match value {
            Value::Number(number) => {
                if let Some(n) = number
                    .as_f64()
                    .filter(|n| n.trunc() == *n && (0.0..=255.0).contains(n))
                {
                    return Ok(Some(Color::Indexed(n as u8)));
                }
                return Err("Invalid client theme color.".into());
            }
            Value::String(name) => {
                if let Some(next) = vars.and_then(|vars| vars.get(name)) {
                    if depth == 64 {
                        return Err("Cyclic client theme color.".into());
                    }
                    depth += 1;
                    value = next;
                } else if name.is_empty() {
                    return Ok(None);
                } else {
                    return parse_color(name.as_str()).map(Some);
                }
            }
            _ => return Err("Invalid client theme color.".into()),
        }
    }
}

pub fn parse_client_theme(
    text: &str,
    expected_name: Option<&str>,
    options: ThemeOptions,
) -> Result<Theme, String> {
    if text.len() > THEME_BYTES {
        return Err("Client theme exceeds 128 KiB.".into());
    }
    let data = felan_json::parse(text).map_err(|error| error.to_string())?;
    let object = record(&data)?;
    let name = theme_name(
        object
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    )?;
    if expected_name.is_some_and(|expected| expected != name) {
        return Err("Client theme name does not match its file.".into());
    }
    let colors = record(object.get("colors").unwrap_or(&Value::Null))?;
    let vars = object.get("vars").map(record).transpose()?;
    let fg = ThemeColor::ALL
        .iter()
        .map(|&token| match colors.get(token.name()) {
            Some(value) => resolve_color(value, vars).map(Some),
            None if token.fallback().is_some() => Ok(None),
            None => Err("Invalid client theme color.".into()),
        })
        .collect::<Result<Vec<_>, String>>()?;
    let bg = ThemeBg::ALL
        .iter()
        .map(|&token| match colors.get(token.name()) {
            Some(value) => resolve_color(value, vars).map(Some),
            None if token == ThemeBg::SearchMatchBg => Ok(None),
            None => Err("Invalid client theme color.".into()),
        })
        .collect::<Result<Vec<_>, String>>()?;
    if colors
        .keys()
        .any(|token| ThemeColor::from_name(token).is_none() && ThemeBg::from_name(token).is_none())
    {
        return Err("Unknown client theme token.".into());
    }
    let appearance = match object.get("appearance") {
        None => None,
        Some(value) if value == "light" => Some(Appearance::Light),
        Some(value) if value == "dark" => Some(Appearance::Dark),
        _ => return Err("Invalid client theme appearance.".into()),
    };
    let mut dim = [false; ThemeColor::ALL.len()];
    if let Some(value) = object.get("dim") {
        for token in value
            .as_array()
            .filter(|values| values.len() <= dim.len())
            .ok_or("Invalid client theme dim tokens.")?
        {
            let token = token
                .as_str()
                .and_then(ThemeColor::from_name)
                .ok_or("Invalid client theme dim tokens.")?;
            dim[token as usize] = true;
        }
    }
    let foreground = ThemeColor::ALL
        .iter()
        .map(|&token| {
            let color = fg[token as usize]
                .or_else(|| token.fallback().and_then(|token| fg[token as usize]))
                .flatten();
            Slot::new(color, dim[token as usize], false, options.mode)
        })
        .collect();
    let background = ThemeBg::ALL
        .iter()
        .map(|&token| {
            let color = bg[token as usize].unwrap_or(bg[ThemeBg::SelectedBg as usize].flatten());
            Slot::new(color, false, true, options.mode)
        })
        .collect();
    let canvas = vars
        .and_then(|vars| vars.get("bg"))
        .map(|color| {
            resolve_color(color, vars).map(|color| Slot::new(color, false, true, options.mode).ansi)
        })
        .transpose()?;
    Ok(Theme::new(
        name, appearance, options, foreground, background, canvas,
    ))
}

impl Theme {
    fn new(
        name: &str,
        appearance: Option<Appearance>,
        options: ThemeOptions,
        foreground: Vec<Slot>,
        background: Vec<Slot>,
        canvas: Option<String>,
    ) -> Self {
        let own_appearance = appearance.or_else(|| detect_appearance(&foreground, &background));
        Self {
            name: name.into(),
            own_appearance,
            options,
            foreground,
            background,
            canvas,
        }
    }
}

fn detect_appearance(fg: &[Slot], bg: &[Slot]) -> Option<Appearance> {
    fn average(slots: &[Slot]) -> Option<f64> {
        let (sum, n) = slots
            .iter()
            .filter_map(|slot| slot.color)
            .filter(|color| !matches!(color, Color::Indexed(0..=15)))
            .fold((0., 0), |(sum, n), color| {
                (sum + color_to_oklch(color).l, n + 1)
            });
        (n > 0).then(|| sum / f64::from(n))
    }
    let dark = match (average(fg), average(bg)) {
        (Some(fg), Some(bg)) => bg < fg,
        (None, Some(bg)) => bg < 0.5,
        (Some(fg), None) => fg > 0.5,
        (None, None) => return None,
    };
    Some(if dark {
        Appearance::Dark
    } else {
        Appearance::Light
    })
}

pub fn bundled_client_themes(options: ThemeOptions) -> Result<HashMap<String, Rc<Theme>>, String> {
    let mut themes = [
        ("felan-dark", include_str!("../themes/felan-dark.json")),
        ("felan-light", include_str!("../themes/felan-light.json")),
        ("dark", include_str!("../themes/dark.json")),
        ("light", include_str!("../themes/light.json")),
    ]
    .into_iter()
    .map(|(name, input)| {
        parse_client_theme(input, Some(name), options).map(|theme| (name.into(), Rc::new(theme)))
    })
    .collect::<Result<HashMap<_, _>, String>>()?;
    themes.insert(
        "system".into(),
        Rc::new(system_client_theme(
            &Default::default(),
            Appearance::Dark,
            options,
        )),
    );
    Ok(themes)
}

pub fn default_client_theme(options: ThemeOptions) -> Result<Theme, String> {
    parse_client_theme(
        include_str!("../themes/felan-dark.json"),
        Some("felan-dark"),
        options,
    )
}

pub fn client_markdown_theme(theme: impl Fn() -> Rc<Theme> + 'static) -> MarkdownTheme {
    use ThemeColor::*;
    let theme: Rc<dyn Fn() -> Rc<Theme>> = Rc::new(theme);
    let attribute = |style: fn(&Theme, &str) -> String| -> Style {
        let theme = theme.clone();
        Rc::new(move |text| style(&theme(), text))
    };
    let color = |token| fg_style(&theme, token);
    MarkdownTheme {
        heading: color(MdHeading),
        link: color(MdLink),
        link_url: color(MdLinkUrl),
        code: color(MdCode),
        code_block: color(MdCodeBlock),
        code_block_border: color(MdCodeBlockBorder),
        quote: color(MdQuote),
        quote_border: color(MdQuoteBorder),
        hr: color(MdHr),
        list_bullet: color(MdListBullet),
        bold: attribute(Theme::bold),
        italic: attribute(Theme::italic),
        strikethrough: attribute(Theme::strikethrough),
        underline: attribute(Theme::underline),
        highlight_code: None,
        code_block_indent: None,
    }
}

pub fn client_select_list_theme(theme: impl Fn() -> Rc<Theme> + 'static) -> SelectListTheme {
    use ThemeColor::*;
    let theme: Rc<dyn Fn() -> Rc<Theme>> = Rc::new(theme);
    SelectListTheme {
        selected_prefix: fg_style(&theme, Accent),
        selected_text: fg_style(&theme, Accent),
        description: fg_style(&theme, Muted),
        scroll_info: fg_style(&theme, Dim),
        no_match: fg_style(&theme, Warning),
    }
}

fn fg_style(theme: &Rc<dyn Fn() -> Rc<Theme>>, token: ThemeColor) -> Style {
    let theme = theme.clone();
    Rc::new(move |text| theme().fg(token, text))
}

pub fn format_key_text(key: &str, darwin: bool) -> String {
    key.split('/')
        .map(|alternative| {
            alternative
                .split('+')
                .map(|part| {
                    if darwin && part.eq_ignore_ascii_case("alt") {
                        "option"
                    } else {
                        part
                    }
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub fn key_text(keys: &KeybindingsManager, binding: &str, darwin: bool) -> String {
    format_key_text(&keys.get_keys(binding).join("/"), darwin)
}

pub fn key_hint(
    theme: &Theme,
    keys: &KeybindingsManager,
    binding: &str,
    description: &str,
    darwin: bool,
) -> String {
    format!(
        "{}{}",
        theme.fg(ThemeColor::Dim, &key_text(keys, binding, darwin)),
        theme.fg(ThemeColor::Muted, &format!(" {description}"))
    )
}

mod system;
pub use system::{system_client_theme, terminal_appearance};

pub mod config;
