use std::{borrow::Cow, cell::RefCell, path::Path, rc::Rc, sync::LazyLock};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use indexmap::IndexMap;
use regex::Regex;
use url::Url;

use crate::{
    colors::TerminalColorMode,
    utils::{replace_control_characters, visible_width},
};

const KITTY: &str = "\x1b_G";
const ITERM2: &str = "\x1b]1337;File=";
const ST: &str = "\x1b\\";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageProtocol {
    Kitty,
    ITerm2,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TerminalCapabilities {
    pub images: Option<ImageProtocol>,
    pub true_color: bool,
    pub hyperlinks: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CapabilityOverrides {
    pub images: Option<Option<ImageProtocol>>,
    pub true_color: Option<bool>,
    pub hyperlinks: Option<bool>,
}

pub trait TerminalEnvironment {
    fn env(&self, name: &str) -> Option<&str>;
    fn is_windows(&self) -> bool;
    fn tmux_forwards_hyperlinks(&self) -> bool;
}

pub fn detect_capabilities(env: &impl TerminalEnvironment) -> TerminalCapabilities {
    detect_with_tmux(env, || env.tmux_forwards_hyperlinks())
}

fn boolean(value: Option<&str>) -> Option<bool> {
    match value {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

fn detect_with_tmux(
    env: &impl TerminalEnvironment,
    tmux_hyperlinks: impl FnOnce() -> bool,
) -> TerminalCapabilities {
    let lower = |name| env.env(name).unwrap_or_default().to_lowercase();
    let exists = |name| env.env(name).is_some_and(|s| !s.is_empty());
    let program = lower("TERM_PROGRAM");
    let emulator = lower("TERMINAL_EMULATOR");
    let term = lower("TERM");
    let color = lower("COLORTERM");
    let direct_color = term.ends_with("-direct");
    let hinted = matches!(color.as_str(), "truecolor" | "24bit") || direct_color;
    let hyperlink_override = boolean(env.env("PI_HYPERLINKS"));
    let (mut images, mut true_color, mut hyperlinks) = if exists("TMUX") || term.starts_with("tmux")
    {
        (
            None,
            hinted,
            hyperlink_override.unwrap_or_else(tmux_hyperlinks),
        )
    } else if term.starts_with("screen") {
        (None, direct_color, false)
    } else if program == "herdr" {
        (Some(ImageProtocol::Kitty), hinted, true)
    } else if matches!(
        program.as_str(),
        "rex" | "kitty" | "ghostty" | "wezterm" | "warpterminal"
    ) || (program == "orca" && env.env("ORCA_IMAGE_PROTOCOL") == Some("kitty"))
        || term.contains("ghostty")
        || [
            "KITTY_WINDOW_ID",
            "GHOSTTY_RESOURCES_DIR",
            "WEZTERM_PANE",
            "WARP_SESSION_ID",
            "WARP_TERMINAL_SESSION_UUID",
        ]
        .into_iter()
        .any(exists)
    {
        (Some(ImageProtocol::Kitty), true, true)
    } else if program == "iterm.app" || exists("ITERM_SESSION_ID") {
        (Some(ImageProtocol::ITerm2), true, true)
    } else if exists("WT_SESSION")
        || term.starts_with("alacritty")
        || exists("ALACRITTY_WINDOW_ID")
        || matches!(program.as_str(), "alacritty" | "vscode" | "zed")
    {
        (None, true, true)
    } else if emulator == "jetbrains-jediterm" || env.is_windows() {
        (None, true, false)
    } else {
        (None, hinted, false)
    };
    match lower("PI_IMAGE_PROTOCOL").as_str() {
        "kitty" => images = Some(ImageProtocol::Kitty),
        "iterm2" => images = Some(ImageProtocol::ITerm2),
        "none" | "0" => images = None,
        _ => {}
    }
    if let Some(value) = boolean(env.env("PI_TRUE_COLOR")) {
        true_color = value;
    }
    if let Some(value) = hyperlink_override {
        hyperlinks = value;
    }
    TerminalCapabilities {
        images,
        true_color,
        hyperlinks,
    }
}

pub fn get_terminal_color_mode(caps: TerminalCapabilities) -> TerminalColorMode {
    if caps.true_color {
        TerminalColorMode::TrueColor
    } else {
        TerminalColorMode::Ansi256
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageDimensions {
    pub width_px: u32,
    pub height_px: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellDimensions {
    pub width_px: u32,
    pub height_px: u32,
}
impl Default for CellDimensions {
    fn default() -> Self {
        Self {
            width_px: 9,
            height_px: 18,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageCellSize {
    pub columns: usize,
    pub rows: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KittyImageMetadata {
    pub image_id: u32,
    pub columns: usize,
    pub rows: usize,
    pub width_px: u32,
    pub height_px: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KittyImagePlacement {
    pub image_id: u32,
    pub transmission_generation: usize,
    pub transmission_bytes: usize,
    pub estimated_decoded_bytes: u64,
    pub rows: usize,
    pub sequence: String,
    pub replacement_line: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageLineExtent {
    pub first_row: isize,
    pub last_row: isize,
    pub start_col: usize,
    pub end_col: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ImageRenderOptions {
    pub max_width_cells: Option<f64>,
    pub max_height_cells: Option<f64>,
    pub preserve_aspect_ratio: Option<bool>,
    pub image_id: Option<u32>,
    pub move_cursor: Option<bool>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenderedImage {
    pub sequence: String,
    pub columns: usize,
    pub rows: usize,
    pub image_id: Option<u32>,
}

#[derive(Default)]
pub struct TerminalImages {
    capabilities: Option<TerminalCapabilities>,
    overrides: CapabilityOverrides,
    cell_dimensions: CellDimensions,
    metadata: IndexMap<u32, (KittyImageMetadata, usize)>,
    transmission_generation: usize,
    max_rows: usize,
}

pub type TerminalImagesHandle = Rc<RefCell<TerminalImages>>;

impl TerminalImages {
    pub fn get_cell_dimensions(&self) -> CellDimensions {
        self.cell_dimensions
    }
    pub fn set_cell_dimensions(&mut self, dimensions: CellDimensions) {
        self.cell_dimensions = dimensions;
    }

    pub fn get_capabilities(&mut self, env: &impl TerminalEnvironment) -> TerminalCapabilities {
        *self.capabilities.get_or_insert_with(|| {
            let detected = detect_with_tmux(env, || {
                self.overrides
                    .hyperlinks
                    .unwrap_or_else(|| env.tmux_forwards_hyperlinks())
            });
            TerminalCapabilities {
                images: self.overrides.images.unwrap_or(detected.images),
                true_color: self.overrides.true_color.unwrap_or(detected.true_color),
                hyperlinks: self.overrides.hyperlinks.unwrap_or(detected.hyperlinks),
            }
        })
    }

    /// The capabilities in use, once they were detected or set.
    pub fn capabilities(&self) -> Option<TerminalCapabilities> {
        self.capabilities
    }

    pub fn reset_capabilities_cache(&mut self) {
        self.capabilities = None;
    }
    pub fn set_capability_overrides(&mut self, overrides: CapabilityOverrides) {
        if self.overrides != overrides {
            self.overrides = overrides;
            self.reset_capabilities_cache();
        }
    }
    pub fn set_capabilities(&mut self, caps: TerminalCapabilities) {
        self.capabilities = Some(caps);
    }

    pub fn register_kitty_image_metadata(&mut self, metadata: KittyImageMetadata) {
        self.transmission_generation += 1;
        self.max_rows = self.max_rows.max(metadata.rows);
        self.metadata.shift_remove(&metadata.image_id);
        self.metadata
            .insert(metadata.image_id, (metadata, self.transmission_generation));
        if self.metadata.len() > 1000 {
            self.metadata.shift_remove_index(0);
        }
    }

    pub fn get_max_kitty_image_rows(&self) -> usize {
        self.max_rows
    }

    fn registered(&self, controls: &str) -> Option<(KittyImageMetadata, usize)> {
        self.metadata
            .get(&kitty_number::<u32>(controls, "i=")?)
            .copied()
    }

    pub fn get_kitty_image_metadata(&self, line: &str) -> Option<KittyImageMetadata> {
        self.registered(kitty_controls(line)?.1)
            .map(|(metadata, _)| metadata)
    }

    pub fn get_kitty_image_placement_rows(&self, line: &str) -> Option<usize> {
        let (_, controls, _) = kitty_controls(line)?;
        kitty_rows(controls)
            .or_else(|| self.registered(controls).map(|(metadata, _)| metadata.rows))
    }

    pub fn get_kitty_image_placement(&self, line: &str) -> Option<KittyImagePlacement> {
        let (start, controls, _) = kitty_controls(line)?;
        let (metadata, generation) = self.registered(controls)?;
        let (mut command_start, mut command_controls) = (start, controls);
        let end = loop {
            let end = command_start
                + KITTY.len()
                + line[command_start + KITTY.len()..].find(ST)?
                + ST.len();
            if !command_controls.split(',').any(|control| control == "m=1") {
                break end;
            }
            command_start = end;
            command_controls = line[command_start..]
                .strip_prefix(KITTY)?
                .split_once(';')?
                .0;
        };
        let params = controls
            .split(',')
            .filter(|control| {
                matches!(
                    control.split('=').next(),
                    Some(
                        "i" | "p"
                            | "x"
                            | "y"
                            | "w"
                            | "h"
                            | "X"
                            | "Y"
                            | "c"
                            | "r"
                            | "C"
                            | "U"
                            | "z"
                            | "P"
                            | "Q"
                            | "H"
                            | "V"
                    )
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let sequence = format!("{KITTY}a=p,q=2,{params}{ST}");
        let replacement_line = format!("{}{sequence}{}", &line[..start], &line[end..]);
        Some(KittyImagePlacement {
            image_id: metadata.image_id,
            transmission_generation: generation,
            transmission_bytes: line[start..end].encode_utf16().count(),
            estimated_decoded_bytes: (u64::from(metadata.width_px) * u64::from(metadata.height_px))
                .saturating_mul(4),
            rows: kitty_rows(controls).unwrap_or(metadata.rows),
            sequence,
            replacement_line,
        })
    }

    pub fn crop_kitty_image_line<'a>(
        &self,
        line: &'a str,
        hidden_rows: isize,
        visible_rows: isize,
    ) -> Cow<'a, str> {
        let Some((start, controls, end)) = kitty_controls(line) else {
            return Cow::Borrowed(line);
        };
        let Some((metadata, _)) = self.registered(controls) else {
            return Cow::Borrowed(line);
        };
        if hidden_rows < 0 || hidden_rows as usize >= metadata.rows || visible_rows <= 0 {
            return Cow::Borrowed(line);
        }
        let hidden_rows = hidden_rows as usize;
        let rows = (visible_rows as usize).min(metadata.rows - hidden_rows);
        if hidden_rows == 0 && rows == metadata.rows {
            return Cow::Borrowed(line);
        }
        let y = (f64::from(metadata.height_px) * hidden_rows as f64 / metadata.rows as f64).floor()
            as u32;
        let source_end = (f64::from(metadata.height_px) * (hidden_rows + rows) as f64
            / metadata.rows as f64)
            .ceil() as u32;
        let height = metadata.height_px.min(source_end).saturating_sub(y).max(1);
        let remaining = controls
            .split(',')
            .filter(|s| !s.starts_with("y=") && !s.starts_with("h=") && !s.starts_with("r="))
            .collect::<Vec<_>>()
            .join(",");
        Cow::Owned(format!(
            "{}{KITTY}{remaining},y={y},h={height},r={rows};{}",
            &line[..start],
            &line[end..]
        ))
    }

    pub fn get_image_line_extent(&self, line: &str) -> Option<ImageLineExtent> {
        if let Some(start) = line.find(KITTY) {
            let controls = kitty_controls(line).map_or("", |(_, controls, _)| controls);
            let columns = kitty_number(controls, "c=").or_else(|| {
                self.registered(controls)
                    .map(|(metadata, _)| metadata.columns)
            });
            let start_col = visible_width(&line[..start]);
            let rows = self.get_kitty_image_placement_rows(line).unwrap_or(1);
            return Some(ImageLineExtent {
                first_row: 0,
                last_row: isize::try_from(rows.saturating_sub(1)).unwrap_or(isize::MAX)
                    - isize::from(rows == 0),
                start_col,
                end_col: columns.and_then(|n| start_col.checked_add(n)),
            });
        }
        let start = line.find(ITERM2)?;
        let before = &line[..start];
        let move_up = CURSOR_UP.captures(before).and_then(|captures| {
            Some((captures.get(0)?.start(), captures[1].parse::<isize>().ok()?))
        });
        let columns = ITERM_WIDTH
            .captures(&line[start..])
            .and_then(|c| c[1].parse().ok());
        let start_col = visible_width(move_up.map_or(before, |(start, _)| &before[..start]));
        Some(ImageLineExtent {
            first_row: move_up.map_or(0, |(_, rows)| -rows),
            last_row: 0,
            start_col,
            end_col: columns.and_then(|n| start_col.checked_add(n)),
        })
    }

    pub fn render_image(
        &mut self,
        payload: &str,
        dimensions: ImageDimensions,
        options: ImageRenderOptions,
        capabilities: TerminalCapabilities,
    ) -> Option<RenderedImage> {
        let protocol = capabilities.images?;
        let ImageCellSize { columns, rows } = calculate_image_cell_size(
            dimensions,
            options.max_width_cells.unwrap_or(80.0),
            options.max_height_cells,
            self.cell_dimensions,
            protocol == ImageProtocol::Kitty,
        );
        let (sequence, image_id) = match protocol {
            ImageProtocol::Kitty => {
                if let Some(image_id) = options.image_id {
                    self.register_kitty_image_metadata(KittyImageMetadata {
                        image_id,
                        columns,
                        rows,
                        width_px: dimensions.width_px,
                        height_px: dimensions.height_px,
                    });
                }
                (
                    encode_kitty(
                        payload,
                        KittyOptions {
                            columns: Some(columns),
                            rows: Some(rows),
                            image_id: options.image_id,
                            move_cursor: options.move_cursor,
                        },
                    ),
                    options.image_id,
                )
            }
            ImageProtocol::ITerm2 => (
                encode_iterm2(
                    payload,
                    ITerm2Options {
                        width: Some(&columns.to_string()),
                        height: Some("auto"),
                        preserve_aspect_ratio: options.preserve_aspect_ratio,
                        ..Default::default()
                    },
                ),
                None,
            ),
        };
        Some(RenderedImage {
            sequence,
            columns,
            rows,
            image_id,
        })
    }
}

fn kitty_controls(line: &str) -> Option<(usize, &str, usize)> {
    let start = line.find(KITTY)?;
    let body_start = start + KITTY.len();
    let (controls, _) = line[body_start..].split_once(';')?;
    Some((start, controls, body_start + controls.len() + 1))
}

fn kitty_number<T: std::str::FromStr>(controls: &str, key: &str) -> Option<T> {
    controls.split(',').find_map(|s| {
        let digits = s.strip_prefix(key)?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse().ok()
    })
}

fn kitty_rows(controls: &str) -> Option<usize> {
    kitty_number(controls, "r=").filter(|&n| n > 0)
}

pub fn is_image_line(line: &str) -> bool {
    line.contains(KITTY) || line.contains(ITERM2)
}

static KITTY_SEQUENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b_G[^\x1b]*\x1b\\").expect("fixed Kitty pattern"));
static ITERM_SEQUENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\x1b\[[0-9]+A)?\x1b\]1337;File=[^\x07]*\x07").expect("fixed iTerm2 pattern")
});
static CURSOR_UP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[([0-9]+)A$").expect("fixed cursor movement pattern"));
static ITERM_WIDTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[;=]width=([0-9]+)[;:]").expect("fixed iTerm2 width pattern"));

pub fn strip_image_sequences(line: &str) -> Cow<'_, str> {
    if !is_image_line(line) {
        return Cow::Borrowed(line);
    }
    let kitty = KITTY_SEQUENCE.replace_all(line, "");
    match kitty {
        Cow::Borrowed(line) => ITERM_SEQUENCE.replace_all(line, ""),
        Cow::Owned(line) => Cow::Owned(match ITERM_SEQUENCE.replace_all(&line, "") {
            Cow::Borrowed(_) => line,
            Cow::Owned(s) => s,
        }),
    }
}

pub fn allocate_image_id() -> u32 {
    rand::random_range(1..=0x7fff_ffff)
}

pub fn allocate_image_id_from_sample(sample: f64) -> u32 {
    (sample * f64::from(0x7fff_ffff)).floor() as u32 + 1
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KittyOptions {
    pub columns: Option<usize>,
    pub rows: Option<usize>,
    pub image_id: Option<u32>,
    pub move_cursor: Option<bool>,
}

pub fn encode_kitty(payload: &str, options: KittyOptions) -> String {
    const CHUNK_SIZE: usize = 4096;
    use std::fmt::Write as _;
    let mut result = String::with_capacity(payload.len().saturating_add(100));
    result.push_str(KITTY);
    result.push_str("a=T,f=100,q=2");
    if options.move_cursor == Some(false) {
        result.push_str(",C=1");
    }
    for (key, value) in [
        ("c", options.columns),
        ("r", options.rows),
        ("i", options.image_id.map(|n| n as usize)),
    ] {
        if let Some(value) = value.filter(|&n| n != 0) {
            let _ = write!(result, ",{key}={value}");
        }
    }
    let payload = if payload.contains(unsafe_terminal_control) {
        Cow::Owned(
            payload
                .chars()
                .filter(|&c| !unsafe_terminal_control(c))
                .collect(),
        )
    } else {
        Cow::Borrowed(payload)
    };
    let ascii = payload.is_ascii();
    let mut rest = payload.as_ref();
    let mut first = true;
    loop {
        let chunk = if ascii {
            rest.len().min(CHUNK_SIZE)
        } else {
            split_chunk(rest, CHUNK_SIZE)
        };
        let last = chunk == rest.len();
        if !first {
            result.push_str(KITTY);
        }
        if !(first && last) {
            if first {
                result.push(',');
            }
            result.push_str(if last { "m=0" } else { "m=1" });
        }
        result.push(';');
        result.push_str(&rest[..chunk]);
        result.push_str(ST);
        if last {
            return result;
        }
        rest = &rest[chunk..];
        first = false;
    }
}

fn split_chunk(text: &str, units: usize) -> usize {
    let mut count = 0;
    for (i, ch) in text.char_indices() {
        count += ch.len_utf16();
        if count > units {
            return i;
        }
    }
    text.len()
}

pub fn delete_kitty_image(id: u32) -> String {
    format!("{KITTY}a=d,d=I,i={id},q=2{ST}")
}
pub fn delete_all_kitty_images() -> &'static str {
    "\x1b_Ga=d,d=A,q=2\x1b\\"
}
pub fn delete_all_kitty_placements() -> &'static str {
    "\x1b_Ga=d,d=a,q=2\x1b\\"
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ITerm2Options<'a> {
    pub width: Option<&'a str>,
    pub height: Option<&'a str>,
    pub name: Option<&'a str>,
    pub preserve_aspect_ratio: Option<bool>,
    pub inline: Option<bool>,
}

fn unsafe_terminal_control(c: char) -> bool {
    matches!(c, '\x07' | '\x1b' | '\u{80}'..='\u{9f}')
}

pub fn encode_iterm2(payload: &str, options: ITerm2Options<'_>) -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(payload.len().saturating_add(100));
    let inline = usize::from(options.inline != Some(false));
    let n = payload.encode_utf16().count().saturating_sub(
        payload
            .as_bytes()
            .iter()
            .rev()
            .take(2)
            .take_while(|&&b| b == b'=')
            .count(),
    ) * 3
        / 4;
    let _ = write!(result, "{ITERM2}inline={inline};size={n}");
    for (key, value) in [("width", options.width), ("height", options.height)] {
        if let Some(value) = value.filter(|s| !s.contains(unsafe_terminal_control)) {
            let _ = write!(result, ";{key}={value}");
        }
    }
    if let Some(name) = options.name.filter(|s| !s.is_empty()) {
        let _ = write!(result, ";name={}", STANDARD.encode(name));
    }
    if options.preserve_aspect_ratio == Some(false) {
        result.push_str(";preserveAspectRatio=0");
    }
    result.push(':');
    result.extend(payload.chars().filter(|&c| !unsafe_terminal_control(c)));
    result.push('\x07');
    result
}

fn less_distorted(upper: usize, ideal: f64) -> usize {
    if upper <= 1 {
        return upper;
    }
    let error = |n: usize| (n as f64 / ideal).max(ideal / n as f64);
    if error(upper - 1) < error(upper) {
        upper - 1
    } else {
        upper
    }
}

pub fn calculate_image_cell_size(
    dimensions: ImageDimensions,
    max_width: f64,
    max_height: Option<f64>,
    cells: CellDimensions,
    optimize_aspect: bool,
) -> ImageCellSize {
    let max_width = max_width.floor().max(1.0);
    let max_height = max_height.map(|n| n.floor().max(1.0));
    let width_px = f64::from(dimensions.width_px.max(1));
    let height_px = f64::from(dimensions.height_px.max(1));
    let cell_w = f64::from(cells.width_px);
    let cell_h = f64::from(cells.height_px);
    let width_scale = max_width * cell_w / width_px;
    let height_scale = max_height.map_or(width_scale, |max| max * cell_h / height_px);
    let scale = width_scale.min(height_scale);
    let mut columns = (width_px * scale / cell_w).ceil().min(max_width).max(1.0) as usize;
    let mut rows = (height_px * scale / cell_h)
        .ceil()
        .max(1.0)
        .min(max_height.unwrap_or(f64::INFINITY)) as usize;
    if optimize_aspect {
        if width_scale <= height_scale {
            rows = less_distorted(
                rows,
                columns as f64 * cell_w * height_px / (width_px * cell_h),
            );
        } else {
            columns = less_distorted(
                columns,
                rows as f64 * cell_h * width_px / (height_px * cell_w),
            );
        }
    }
    ImageCellSize { columns, rows }
}

pub fn calculate_image_rows(
    dimensions: ImageDimensions,
    target_width_cells: f64,
    cells: CellDimensions,
) -> usize {
    calculate_image_cell_size(dimensions, target_width_cells, None, cells, false).rows
}

fn base64_bytes(base64: &str) -> impl Iterator<Item = u8> {
    let mut buffer = 0u16;
    let mut bits = 0;
    base64
        .encode_utf16()
        .map(|unit| unit as u8)
        .take_while(|&b| b != b'=')
        .filter_map(move |b| {
            let digit = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' | b'-' => 62,
                b'/' | b'_' => 63,
                _ => return None,
            };
            buffer = (buffer << 6) | u16::from(digit);
            bits += 6;
            if bits < 8 {
                return None;
            }
            bits -= 8;
            Some((buffer >> bits) as u8)
        })
}

fn header<const N: usize>(data: &str) -> Option<[u8; N]> {
    let mut result = [0; N];
    let mut bytes = base64_bytes(data);
    for b in &mut result {
        *b = bytes.next()?;
    }
    Some(result)
}

fn dimensions(width_px: u32, height_px: u32) -> Option<ImageDimensions> {
    Some(ImageDimensions {
        width_px,
        height_px,
    })
}

pub fn get_png_dimensions(data: &str) -> Option<ImageDimensions> {
    let bytes = header::<24>(data)?;
    if &bytes[..4] != b"\x89PNG" {
        return None;
    }
    dimensions(
        u32::from_be_bytes(bytes[16..20].try_into().ok()?),
        u32::from_be_bytes(bytes[20..24].try_into().ok()?),
    )
}

pub fn get_jpeg_dimensions(data: &str) -> Option<ImageDimensions> {
    let bytes = base64_bytes(data).collect::<Vec<_>>();
    if !bytes.starts_with(b"\xff\xd8") {
        return None;
    }
    let mut offset = 2;
    while offset < bytes.len().saturating_sub(9) {
        if bytes[offset] != 0xff {
            offset += 1;
            continue;
        }
        if matches!(bytes[offset + 1], 0xc0..=0xc2) {
            let height = u16::from_be_bytes(bytes[offset + 5..offset + 7].try_into().ok()?);
            let width = u16::from_be_bytes(bytes[offset + 7..offset + 9].try_into().ok()?);
            return dimensions(width.into(), height.into());
        }
        let len = u16::from_be_bytes(bytes[offset + 2..offset + 4].try_into().ok()?);
        if len < 2 {
            return None;
        }
        offset += 2 + usize::from(len);
    }
    None
}

fn ascii_equals(bytes: &[u8], expected: &[u8]) -> bool {
    bytes.iter().map(|b| b & 0x7f).eq(expected.iter().copied())
}

pub fn get_gif_dimensions(data: &str) -> Option<ImageDimensions> {
    let bytes = header::<10>(data)?;
    if !ascii_equals(&bytes[..6], b"GIF87a") && !ascii_equals(&bytes[..6], b"GIF89a") {
        return None;
    }
    dimensions(
        u16::from_le_bytes(bytes[6..8].try_into().ok()?).into(),
        u16::from_le_bytes(bytes[8..10].try_into().ok()?).into(),
    )
}

pub fn get_webp_dimensions(data: &str) -> Option<ImageDimensions> {
    let bytes = header::<30>(data)?;
    if !ascii_equals(&bytes[..4], b"RIFF") || !ascii_equals(&bytes[8..12], b"WEBP") {
        return None;
    }
    let chunk: [u8; 4] = std::array::from_fn(|i| bytes[12 + i] & 0x7f);
    match &chunk {
        b"VP8 " => {
            let w = u16::from_le_bytes(bytes[26..28].try_into().ok()?) & 0x3fff;
            let h = u16::from_le_bytes(bytes[28..30].try_into().ok()?) & 0x3fff;
            dimensions(w.into(), h.into())
        }
        b"VP8L" => {
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            dimensions((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
        }
        b"VP8X" => dimensions(
            u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]) + 1,
            u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]) + 1,
        ),
        _ => None,
    }
}

pub fn get_image_dimensions(data: &str, mime: &str) -> Option<ImageDimensions> {
    match mime {
        "image/png" => get_png_dimensions(data),
        "image/jpeg" => get_jpeg_dimensions(data),
        "image/gif" => get_gif_dimensions(data),
        "image/webp" => get_webp_dimensions(data),
        _ => None,
    }
}

pub fn hyperlink<'a>(text: &'a str, url: &str) -> Cow<'a, str> {
    if url.encode_utf16().count() > 8192 || url.contains(unsafe_terminal_control) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(format!("\x1b]8;;{url}{ST}{text}\x1b]8;;{ST}"))
}

pub fn image_fallback(
    mime: &str,
    dimensions: Option<ImageDimensions>,
    filename: Option<&str>,
    home: Option<&str>,
    caps: TerminalCapabilities,
) -> String {
    use std::fmt::Write as _;
    let mut result = String::from("[Image: ");
    if let Some(filename) = filename.filter(|s| !s.is_empty()) {
        let short = home
            .filter(|home| !home.is_empty())
            .and_then(|home| filename.strip_prefix(home))
            .filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']));
        let display = short.map_or(Cow::Borrowed(filename), |rest| {
            Cow::Owned(format!("~{rest}"))
        });
        let display = replace_control_characters(&display);
        let file = (caps.hyperlinks && Path::new(filename).is_absolute())
            .then(|| Url::from_file_path(filename).ok())
            .flatten();
        if let Some(url) = file {
            result.push_str(&hyperlink(&display, url.as_str()));
        } else {
            result.push_str(&display);
        }
        result.push(' ');
    }
    let _ = write!(result, "[{}]", replace_control_characters(mime));
    if let Some(dim) = dimensions {
        let _ = write!(result, " {}x{}", dim.width_px, dim.height_px);
    }
    result.push(']');
    result
}
