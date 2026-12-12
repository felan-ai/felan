mod support;

use felan_tui_core::{colors::*, fuzzy::*, oklab::*, terminal_colors::*};
use serde_json::{Value, json};
use support::{boolean, number, replay, string, unsigned};

fn color(value: &Value) -> Color {
    match string(&value["kind"]) {
        "indexed" => Color::Indexed(unsigned(&value["index"]) as u8),
        "rgb" => Color::Rgb(rgb(value)),
        "oklch" => Color::Oklch(OklchChannels {
            l: number(&value["l"]),
            c: number(&value["c"]),
            h: number(&value["h"]),
        }),
        unexpected => panic!("unknown color {unexpected}"),
    }
}

fn encode_color(value: Result<Color, String>) -> Value {
    match value {
        Ok(Color::Indexed(index)) => json!({"kind": "indexed", "index": index}),
        Ok(Color::Rgb(RgbColor { r, g, b })) => json!({"kind": "rgb", "r": r, "g": g, "b": b}),
        Ok(Color::Oklch(OklchChannels { l, c, h })) => {
            json!({"kind": "oklch", "l": l, "c": c, "h": h})
        }
        Err(error) => json!({"error": error}),
    }
}

fn rgb(value: &Value) -> RgbColor {
    RgbColor {
        r: number(&value["r"]),
        g: number(&value["g"]),
        b: number(&value["b"]),
    }
}
fn encode_rgb(RgbColor { r, g, b }: RgbColor) -> Value {
    json!({"r": r, "g": g, "b": b})
}
fn encode_hsl(OkhslChannels { h, s, l }: OkhslChannels) -> Value {
    json!({"h": h, "s": s, "l": l})
}
fn triplet(value: &Value) -> [f64; 3] {
    [number(&value[0]), number(&value[1]), number(&value[2])]
}
fn mode(value: &Value) -> TerminalColorMode {
    match string(value) {
        "256color" => TerminalColorMode::Ansi256,
        "truecolor" => TerminalColorMode::TrueColor,
        unknown => panic!("unknown mode {unknown}"),
    }
}
fn attrs(v: &Value) -> TextAttributes {
    TextAttributes {
        bold: boolean(&v["bold"]),
        dim: boolean(&v["dim"]),
        italic: boolean(&v["italic"]),
        underline: boolean(&v["underline"]),
        inverse: boolean(&v["inverse"]),
        strikethrough: boolean(&v["strikethrough"]),
    }
}

#[test]
fn replay_colors() {
    replay(
        "colors",
        include_str!("../cases/colors.jsonl"),
        include_str!("../cases/colors.differences.jsonl"),
        |operation, a| match operation {
            "indexedColor" => encode_color(indexed_color(number(&a[0]))),
            "rgbColor" => encode_color(rgb_color(number(&a[0]), number(&a[1]), number(&a[2]))),
            "oklchColor" => encode_color(oklch_color(number(&a[0]), number(&a[1]), number(&a[2]))),
            "okhslColor" => encode_color(okhsl_color(number(&a[0]), number(&a[1]), number(&a[2]))),
            "parseColor" => encode_color(if let Some(n) = a[0].as_f64() {
                parse_color(n)
            } else {
                parse_color(string(&a[0]))
            }),
            "colorToRgb" => encode_rgb(color_to_rgb(color(&a[0]))),
            "colorToHex" => json!(color_to_hex(color(&a[0]))),
            "colorToOklch" => {
                let OklchChannels { l, c, h } = color_to_oklch(color(&a[0]));
                json!({"l": l, "c": c, "h": h})
            }
            "colorToOkhsl" => encode_hsl(color_to_okhsl(color(&a[0]))),
            "mixColors" => encode_color(mix_colors(
                color(&a[0]),
                color(&a[1]),
                number(&a[2]),
                if string(&a[3]) == "srgb" {
                    ColorMixSpace::Srgb
                } else {
                    ColorMixSpace::Oklch
                },
            )),
            "backgroundAnsi" => json!(background_ansi(color(&a[0]), mode(&a[1]))),
            "foregroundAnsi" => json!(foreground_ansi(color(&a[0]), mode(&a[1]))),
            "styleText" => json!(style_text(
                string(&a[0]),
                TextStyle {
                    fg: Some(color(&a[1]["fg"])),
                    bg: Some(color(&a[1]["bg"])),
                    attributes: attrs(&a[1])
                },
                mode(&a[2])
            )),
            "styleTextWithAnsi" => json!(style_text_with_ansi(
                string(&a[0]),
                a[1].as_str(),
                a[2].as_str(),
                attrs(&a[3])
            )),
            "oklabToOkhslLightness" => json!(oklab_to_okhsl_lightness(number(&a[0]))),
            "oklabToLinearSrgb" => json!(oklab_to_linear_srgb(triplet(&a[0]))),
            "rgbToOklab" => json!(rgb_to_oklab(rgb(&a[0]))),
            "linearSrgbToRgb" => encode_rgb(linear_srgb_to_rgb(triplet(&a[0]))),
            "okhslToRgb" => encode_rgb(okhsl_to_rgb(number(&a[0]), number(&a[1]), number(&a[2]))),
            "rgbToOkhsl" => encode_hsl(rgb_to_okhsl(rgb(&a[0]))),
            "parseOscColorResponse" => {
                parse_osc_color_response(string(&a[0])).map_or(Value::Null, |v| {
                    let target = match v.target {
                        OscColorTarget::Foreground => json!("foreground"),
                        OscColorTarget::Background => json!("background"),
                        OscColorTarget::Palette(i) => json!(i),
                    };
                    let mut object = json!({"target": target});
                    if let Some(rgb) = v.rgb {
                        object["rgb"] = encode_rgb(rgb);
                    }
                    object
                })
            }
            "parseTerminalColorSchemeReport" => json!(
                parse_terminal_color_scheme_report(string(&a[0])).map(|scheme| match scheme {
                    TerminalColorScheme::Dark => "dark",
                    TerminalColorScheme::Light => "light",
                })
            ),
            "fuzzyMatch" => {
                let FuzzyMatch { matches, score } = fuzzy_match(string(&a[0]), string(&a[1]));
                json!({"matches": matches, "score": score})
            }
            "fuzzyFilter" => {
                let items: Vec<_> = a[0].as_array().unwrap().iter().map(string).collect();
                json!(fuzzy_filter(&items, string(&a[1]), |item| item))
            }
            "fuzzyRank" => {
                let items: Vec<_> = a[0]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| (string(&item[0]), string(&item[1]), number(&item[2])))
                    .collect();
                let query = string(&a[1]);
                let mut calls = Vec::new();
                let result = if boolean(&a[2]) {
                    fuzzy_filter_with_penalty(
                        &items,
                        query,
                        |item| item.1,
                        |item| {
                            calls.push(item.0);
                            item.2
                        },
                    )
                } else {
                    fuzzy_filter(&items, query, |item| item.1)
                };
                json!({"items": result.iter().map(|item| item.0).collect::<Vec<_>>(), "calls": calls})
            }
            unknown => panic!("unknown operation {unknown}"),
        },
    );
}
