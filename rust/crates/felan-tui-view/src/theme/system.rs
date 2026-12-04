use std::{collections::HashMap, sync::LazyLock};

use felan_tui_core::{
    colors::{Color, color_to_oklch, color_to_rgb},
    oklab::{OkhslChannels, RgbColor, okhsl_to_rgb, oklab_to_okhsl_lightness, rgb_to_okhsl},
    terminal_colors::TerminalColors,
};
use serde::Deserialize;

use super::{Appearance, Slot, Theme, ThemeBg, ThemeColor, ThemeOptions};

#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
struct SystemRules {
    families: HashMap<String, Family>,
    token_families: HashMap<String, String>,
    token_slots: HashMap<String, u8>,
    levels: HashMap<String, ByAppearance<Curve>>,
    panels: Vec<String>,
    rules: Vec<Rule>,
    solve_order: Vec<String>,
    readable_floor: ByAppearance<String>,
    foreground_level: String,
    foreground_tokens: Vec<String>,
    text_minimum_wcag_contrast: f64,
}

#[derive(Deserialize)]
struct Family {
    hue: f64,
    saturation: Saturation,
    slot: u8,
}

#[derive(Deserialize)]
struct Saturation {
    min: f64,
    max: f64,
}

#[derive(Deserialize)]
struct Curve {
    coefficients: [f64; 6],
    reachable: [f64; 2],
}

#[derive(Deserialize)]
struct Rule {
    token: String,
    on: Vec<String>,
    level: String,
}

#[derive(Deserialize)]
struct ByAppearance<T> {
    dark: T,
    light: T,
}

impl<T> ByAppearance<T> {
    fn get(&self, appearance: Appearance) -> &T {
        match appearance {
            Appearance::Dark => &self.dark,
            Appearance::Light => &self.light,
        }
    }
}

static RULES: LazyLock<SystemRules> = LazyLock::new(|| {
    let input = felan_json::parse(include_str!("../../themes/system.json"))
        .expect("bundled system theme JSON");
    serde_json::from_value(input).expect("bundled system theme rules")
});

fn oklab_lightness(color: RgbColor) -> f64 {
    color_to_oklch(Color::Rgb(color)).l
}

fn relative_luminance(RgbColor { r, g, b }: RgbColor) -> f64 {
    let linear = |channel: f64| {
        let v = channel / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn contrast(a: RgbColor, b: RgbColor) -> f64 {
    let (a, b) = (relative_luminance(a), relative_luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn gray(n: f64) -> RgbColor {
    RgbColor { r: n, g: n, b: n }
}

pub fn terminal_appearance(background: RgbColor, foreground: Option<RgbColor>) -> Appearance {
    let white = contrast(gray(255.), background);
    let black = contrast(gray(0.), background);
    if let Some(fg) = foreground {
        let fg = oklab_lightness(fg);
        let bg = oklab_lightness(background);
        if (fg - bg).abs() > 0.05 {
            let best = if fg > bg { white } else { black };
            if best >= RULES.text_minimum_wcag_contrast {
                return if fg > bg {
                    Appearance::Dark
                } else {
                    Appearance::Light
                };
            }
        }
    }
    if white >= black {
        Appearance::Dark
    } else {
        Appearance::Light
    }
}

fn bell_weight(lightness: f64) -> f64 {
    let gaussian = |x: f64| (-(x - 0.5).powi(2) / (2. * 0.25_f64.powi(2))).exp();
    (gaussian(lightness) - gaussian(0.)) / (1. - gaussian(0.))
}

fn saturation_curve(family: &Family, lightness: f64) -> f64 {
    let Saturation { min, max } = family.saturation;
    let floor = if max > 0. { min / max } else { 1. };
    floor + (1. - floor) * bell_weight(lightness)
}

struct Source {
    hsl: OkhslChannels,
    chroma: f64,
}

impl From<RgbColor> for Source {
    fn from(color: RgbColor) -> Self {
        Self {
            hsl: rgb_to_okhsl(color),
            chroma: color_to_oklch(Color::Rgb(color)).c,
        }
    }
}

fn anchored(source: &Source, family: &Family, lightness: f64) -> RgbColor {
    let anchor = saturation_curve(family, source.hsl.l);
    let falloff = if anchor > 0. {
        (saturation_curve(family, lightness) / anchor).min(1.)
    } else {
        1.
    };
    let color = okhsl_to_rgb(source.hsl.h, source.hsl.s * falloff, lightness);
    let cap = source.chroma * falloff;
    let mut lch = color_to_oklch(Color::Rgb(color));
    if lch.c <= cap {
        return color;
    }
    lch.c = cap;
    lch.h = source.hsl.h;
    color_to_rgb(Color::Oklch(lch))
}

struct Solver {
    appearance: Appearance,
    background: RgbColor,
    background_l: f64,
    palette: Option<[Source; 16]>,
}

impl Solver {
    fn lighter(&self) -> bool {
        self.appearance == Appearance::Dark
    }
    fn extreme(&self) -> f64 {
        if self.lighter() { 1. } else { 0. }
    }

    fn target(&self, level: &str, surface_l: f64, t: f64) -> Option<f64> {
        let target = |level: &str| {
            let curve = RULES.levels[level].get(self.appearance);
            let [low, high] = curve.reachable;
            (low..=high).contains(&surface_l).then(|| {
                curve
                    .coefficients
                    .iter()
                    .enumerate()
                    .map(|(power, coefficient)| coefficient * surface_l.powi(power as i32))
                    .sum::<f64>()
            })
        };
        let reached = target(level);
        if reached.is_none() && t == 0. {
            return None;
        }
        let distance = reached.unwrap_or_else(|| self.extreme()) - surface_l;
        let floor = target(RULES.readable_floor.get(self.appearance))
            .unwrap_or_else(|| self.extreme())
            - surface_l;
        let compressed = if distance.abs() > floor.abs() {
            distance - (distance - floor) * t.min(1.)
        } else {
            distance
        };
        let result = surface_l + compressed * (1. - (t - 1.).max(0.));
        (0. ..=1.).contains(&result).then_some(result)
    }

    fn paint(&self, token: &str, oklab_l: f64) -> RgbColor {
        let lightness = oklab_to_okhsl_lightness(oklab_l);
        let family = &RULES.families[&RULES.token_families[token]];
        match &self.palette {
            Some(palette) => anchored(
                &palette[usize::from(RULES.token_slots.get(token).copied().unwrap_or(family.slot))],
                family,
                lightness,
            ),
            None => {
                let Saturation { min, max } = family.saturation;
                okhsl_to_rgb(
                    family.hue,
                    min + (max - min) * bell_weight(lightness),
                    lightness,
                )
            }
        }
    }

    fn limit_panel(&self, token: &str, l: f64) -> RgbColor {
        let extreme_text = gray(self.extreme() * 255.);
        let readable = |color| contrast(extreme_text, color) >= RULES.text_minimum_wcag_contrast;
        let color = self.paint(token, l);
        if readable(color) {
            return color;
        }
        let (mut low, mut high) = (self.background_l, l);
        for _ in 0..20 {
            let middle = (low + high) / 2.;
            if readable(self.paint(token, middle)) {
                low = middle;
            } else {
                high = middle;
            }
        }
        self.paint(token, low)
    }

    fn choose(&self, left: f64, right: f64) -> f64 {
        if self.lighter() {
            left.max(right)
        } else {
            left.min(right)
        }
    }

    fn solve(&self, t: f64) -> Option<HashMap<&'static str, RgbColor>> {
        let mut colors = HashMap::new();
        for token in &RULES.solve_order {
            let mut l = 1. - self.extreme();
            for rule in RULES.rules.iter().filter(|rule| rule.token == *token) {
                for surface in &rule.on {
                    let surface_l = oklab_lightness(
                        colors
                            .get(surface.as_str())
                            .copied()
                            .unwrap_or(self.background),
                    );
                    l = self.choose(l, self.target(&rule.level, surface_l, t)?);
                }
            }
            let color = if RULES.panels.contains(token) {
                self.limit_panel(token, l)
            } else {
                self.paint(token, l)
            };
            colors.insert(token.as_str(), color);
        }
        Some(colors)
    }

    fn relaxed_colors(&self) -> (f64, HashMap<&'static str, RgbColor>) {
        if let Some(colors) = self.solve(0.) {
            return (0., colors);
        }
        let (mut low, mut high) = (0., 2.);
        let mut colors = self.solve(high).unwrap_or_default();
        for _ in 0..20 {
            let middle = (low + high) / 2.;
            if let Some(attempt) = self.solve(middle) {
                high = middle;
                colors = attempt;
            } else {
                low = middle;
            }
        }
        (high, colors)
    }

    fn with_text_contrast(&self, color: RgbColor, surfaces: &[RgbColor]) -> RgbColor {
        let meets = |candidate| {
            surfaces
                .iter()
                .all(|&surface| contrast(candidate, surface) >= RULES.text_minimum_wcag_contrast)
        };
        if meets(color) {
            return color;
        }
        let OkhslChannels { h, s, l } = rgb_to_okhsl(color);
        let at = |lightness| okhsl_to_rgb(h, s, lightness);
        let extreme = self.extreme();
        if !meets(at(extreme)) {
            return at(extreme);
        }
        let (mut low, mut high) = (l, extreme);
        for _ in 0..20 {
            let middle = (low + high) / 2.;
            if meets(at(middle)) {
                high = middle;
            } else {
                low = middle;
            }
        }
        at(high)
    }

    fn colors(&self, terminal_fg: Option<RgbColor>) -> HashMap<&'static str, RgbColor> {
        let (relaxation, mut colors) = self.relaxed_colors();
        for token in &RULES.foreground_tokens {
            let surfaces: Vec<_> = RULES
                .rules
                .iter()
                .filter(|rule| rule.token == *token)
                .flat_map(|rule| {
                    rule.on.iter().map(|name| {
                        colors
                            .get(name.as_str())
                            .copied()
                            .unwrap_or(self.background)
                    })
                })
                .collect();
            let mut text = colors.get(token.as_str()).copied();
            if let Some(fg) = terminal_fg {
                let needed = surfaces
                    .iter()
                    .try_fold(1. - self.extreme(), |needed, &surface| {
                        let value = self.target(
                            &RULES.foreground_level,
                            oklab_lightness(surface),
                            relaxation,
                        )?;
                        Some(self.choose(needed, value))
                    });
                if let Some(needed) = needed {
                    let fg_l = oklab_lightness(fg);
                    if if self.lighter() {
                        fg_l >= needed
                    } else {
                        fg_l <= needed
                    } {
                        colors.remove(token.as_str());
                        continue;
                    }
                    text = Some(anchored(
                        &Source::from(fg),
                        &RULES.families["neutral"],
                        oklab_to_okhsl_lightness(needed),
                    ));
                }
            }
            if let Some(text) = text {
                colors.insert(token, self.with_text_contrast(text, &surfaces));
            }
        }
        colors
    }
}

pub fn system_client_theme(
    colors: &TerminalColors,
    hint: Appearance,
    options: ThemeOptions,
) -> Theme {
    let (appearance, rgb) = if let Some(background) = colors.background {
        let solver = Solver {
            appearance: terminal_appearance(background, colors.foreground),
            background,
            background_l: oklab_lightness(background),
            palette: colors.palette.map(|palette| palette.map(Source::from)),
        };
        (solver.appearance, Some(solver.colors(colors.foreground)))
    } else {
        (hint, None)
    };
    let slot = |name: &str, bg: bool| {
        if let Some(rgb) = &rgb {
            let color = rgb.get(name).map(|c| {
                Color::Rgb(RgbColor {
                    r: c.r.round(),
                    g: c.g.round(),
                    b: c.b.round(),
                })
            });
            return Slot::new(color, false, bg, options.mode);
        }
        let family = &RULES.token_families[name];
        let neutral = family == "neutral";
        let color = (!neutral && !bg).then(|| {
            Color::Indexed(
                RULES
                    .token_slots
                    .get(name)
                    .copied()
                    .unwrap_or(RULES.families[family].slot),
            )
        });
        let dim = !bg && neutral && !RULES.foreground_tokens.iter().any(|token| token == name);
        Slot::new(color, dim, bg, options.mode)
    };
    let foreground = ThemeColor::ALL
        .iter()
        .map(|token| slot(token.name(), false))
        .collect();
    let background = ThemeBg::ALL
        .iter()
        .map(|token| slot(token.name(), true))
        .collect();
    Theme::new(
        "system",
        Some(appearance),
        options,
        foreground,
        background,
        None,
    )
}
