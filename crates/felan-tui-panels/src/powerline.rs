mod config;
mod segments;
mod symbols;

use std::rc::Rc;

use felan_tui_core::{
    Component, Lines, lines,
    utils::{truncate_to_width, visible_width},
};
use felan_tui_view::{
    client::powerline_presenter::PowerlineInputs,
    theme::{Theme, ThemeColor},
};

pub use config::{Charset, Config, Display, Style};
pub use segments::{RenderedSegment, render_segments};
use symbols::{Symbols, symbols};

#[derive(Default)]
pub struct PowerlineFooter {
    revision: Option<u64>,
    frame: Option<Frame>,
    cached: Option<(usize, Lines)>,
}

struct Frame {
    display: Display,
    segments: Vec<Vec<RenderedSegment>>,
    theme: Rc<Theme>,
    extra_rows: Lines,
}

impl PowerlineFooter {
    pub fn update(
        &mut self,
        revision: u64,
        config: &Config,
        inputs: Option<&PowerlineInputs>,
        theme: Rc<Theme>,
        now_ms: i64,
        extra_rows: Lines,
    ) {
        if self.revision == Some(revision) {
            return;
        }
        self.revision = Some(revision);
        self.frame = inputs.map(|inputs| Frame {
            display: config.display,
            segments: render_segments(config, inputs, now_ms),
            theme,
            extra_rows,
        });
        self.invalidate();
    }
}

impl Component for PowerlineFooter {
    fn render(&mut self, width: usize) -> Lines {
        if let Some((cached_width, result)) = &self.cached
            && *cached_width == width
        {
            return result.clone();
        }
        let result = self.frame.as_ref().map_or_else(
            || lines([""]),
            |frame| {
                render_powerline(
                    frame.display,
                    &frame.segments,
                    &frame.theme,
                    width,
                    &frame.extra_rows,
                )
            },
        );
        self.cached = Some((width, result.clone()));
        result
    }

    fn invalidate(&mut self) {
        self.cached = None;
    }
}

pub fn render_powerline(
    display: Display,
    segments: &[Vec<RenderedSegment>],
    theme: &Theme,
    width: usize,
    extra_rows: &[Rc<str>],
) -> Lines {
    if width == 0 {
        return lines([""]);
    }
    let row = Row {
        display: Display {
            padding: display.padding.min(4096),
            ..display
        },
        theme,
        symbols: symbols(display.charset),
    };
    let mut output = Vec::new();
    for line in segments.iter().filter(|line| !line.is_empty()) {
        row.render(line, width, &mut output);
    }
    if output.is_empty() {
        output.push(Rc::from(""));
    }
    output.extend(extra_rows.iter().map(|line| {
        if visible_width(line) <= width {
            line.clone()
        } else {
            Rc::from(truncate_to_width(line, width, "…", false))
        }
    }));
    output.into()
}

struct Row<'a> {
    display: Display,
    theme: &'a Theme,
    symbols: &'a Symbols,
}

fn color(key: &str) -> ThemeColor {
    use ThemeColor::*;
    match key {
        "directory" | "savings" | "extensionStatus1" => Accent,
        "git" | "session" => Text,
        "extensionStatus3" => Success,
        "warning" | "extensionStatus4" => Warning,
        "critical" => Error,
        _ => Muted,
    }
}

fn fit(line: String, width: usize) -> String {
    if visible_width(&line) <= width {
        line
    } else {
        truncate_to_width(&line, width, "…", false)
    }
}

impl Row<'_> {
    fn write_color(&self, out: &mut String, role: ThemeColor, text: &str, padding: usize) {
        out.push_str(self.theme.fg_ansi(role));
        out.extend(std::iter::repeat_n(' ', padding));
        out.push_str(text);
        out.extend(std::iter::repeat_n(' ', padding));
        out.push_str("\x1b[39m");
    }

    fn separator(&self) -> usize {
        match self.display.style {
            Style::Minimal => 2 + visible_width(self.symbols.thin),
            Style::Capsule => 1,
            Style::Powerline => 0,
        }
    }

    fn segment_chrome(&self) -> usize {
        let symbols = match self.display.style {
            Style::Minimal => 0,
            Style::Capsule => visible_width(self.symbols.left) + visible_width(self.symbols.right),
            Style::Powerline => visible_width(self.symbols.separator),
        };
        self.display.padding * 2 + symbols
    }

    fn styled<'a>(&self, segments: impl IntoIterator<Item = &'a RenderedSegment>) -> String {
        let mut out = String::new();
        for (index, segment) in segments.into_iter().enumerate() {
            let role = color(&segment.color_key);
            let padding = self.display.padding;
            match self.display.style {
                Style::Minimal => {
                    if index != 0 {
                        self.write_color(&mut out, ThemeColor::Muted, self.symbols.thin, 1);
                    }
                    self.write_color(&mut out, role, &segment.text, padding);
                }
                Style::Capsule => {
                    if index != 0 {
                        out.push(' ');
                    }
                    self.write_color(&mut out, role, self.symbols.left, 0);
                    self.write_color(&mut out, role, &segment.text, padding);
                    self.write_color(&mut out, role, self.symbols.right, 0);
                }
                Style::Powerline => {
                    self.write_color(&mut out, role, &segment.text, padding);
                    self.write_color(&mut out, role, self.symbols.separator, 0);
                }
            }
        }
        out
    }

    fn render(&self, segments: &[RenderedSegment], width: usize, output: &mut Vec<Rc<str>>) {
        if segments.iter().any(|segment| segment.right) {
            let right = fit(self.styled(segments.iter().filter(|s| s.right)), width);
            let right_width = visible_width(&right);
            let has_left = segments.iter().any(|segment| !segment.right);
            let available = width.saturating_sub(right_width + usize::from(has_left));
            let mut line = if available == 0 {
                String::new()
            } else {
                fit(self.styled(segments.iter().filter(|s| !s.right)), available)
            };
            let spaces = width
                .saturating_sub(visible_width(&line) + right_width)
                .max(usize::from(!line.is_empty()));
            line.extend(std::iter::repeat_n(' ', spaces));
            line.push_str(&right);
            output.push(Rc::from(fit(line, width)));
        } else if !self.display.auto_wrap {
            output.push(Rc::from(fit(self.styled(segments), width)));
        } else {
            let mut start = 0;
            let mut used = 0;
            let separator = self.separator();
            let chrome = self.segment_chrome();
            for (index, segment) in segments.iter().enumerate() {
                let size = visible_width(&segment.text) + chrome;
                if index > start && used + separator + size > width {
                    output.push(Rc::from(fit(self.styled(&segments[start..index]), width)));
                    start = index;
                }
                used = if index == start {
                    size
                } else {
                    used + separator + size
                };
            }
            output.push(Rc::from(fit(self.styled(&segments[start..]), width)));
        }
    }
}
