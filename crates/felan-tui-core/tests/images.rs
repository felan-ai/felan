mod support;

use std::cell::Cell;

use felan_tui_core::{colors::TerminalColorMode, terminal_image::*};
use serde_json::{Value, json};
use support::{boolean, number, replay, string, unsigned};

fn protocol(v: &Value) -> Option<ImageProtocol> {
    match v.as_str() {
        Some("kitty") => Some(ImageProtocol::Kitty),
        Some("iterm2") => Some(ImageProtocol::ITerm2),
        _ => None,
    }
}
fn caps(v: &Value) -> TerminalCapabilities {
    TerminalCapabilities {
        images: protocol(&v["images"]),
        true_color: v["trueColor"].as_bool().unwrap(),
        hyperlinks: v["hyperlinks"].as_bool().unwrap(),
    }
}
fn encode_caps(v: TerminalCapabilities) -> Value {
    let images = v.images.map(|p| match p {
        ImageProtocol::Kitty => "kitty",
        ImageProtocol::ITerm2 => "iterm2",
    });
    json!({"images": images, "trueColor": v.true_color, "hyperlinks": v.hyperlinks})
}
fn dim(v: &Value) -> ImageDimensions {
    ImageDimensions {
        width_px: unsigned(&v["widthPx"]) as u32,
        height_px: unsigned(&v["heightPx"]) as u32,
    }
}
fn cells(v: &Value) -> CellDimensions {
    let d = dim(v);
    CellDimensions {
        width_px: d.width_px,
        height_px: d.height_px,
    }
}
fn opt_usize(v: &Value) -> Option<usize> {
    v.as_u64().map(|n| n as usize)
}
fn opt_u32(v: &Value) -> Option<u32> {
    v.as_u64().map(|n| n as u32)
}
fn num_or_string(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::to_string)
        .or_else(|| v.as_u64().map(|n| n.to_string()))
}

struct Environment<'a> {
    variables: &'a Value,
    win32: bool,
    answer: bool,
    probes: Cell<usize>,
}
impl TerminalEnvironment for Environment<'_> {
    fn env(&self, name: &str) -> Option<&str> {
        self.variables[name].as_str()
    }
    fn is_windows(&self) -> bool {
        self.win32
    }
    fn tmux_forwards_hyperlinks(&self) -> bool {
        self.probes.set(self.probes.get() + 1);
        self.answer
    }
}

fn encode_dim(d: Option<ImageDimensions>) -> Value {
    d.map_or(
        Value::Null,
        |v| json!({"widthPx": v.width_px, "heightPx": v.height_px}),
    )
}

#[test]
fn replay_images() {
    let mut images = TerminalImages::default();
    let mut last_caps = TerminalCapabilities::default();
    replay(
        "images",
        include_str!("../cases/images.jsonl"),
        include_str!("../cases/images.differences.jsonl"),
        |operation, a| {
            match operation {
            "detectCapabilities" => {
                let env = Environment { variables: &a[0], win32: string(&a[1]) == "win32", answer: a[2].as_bool().unwrap(), probes: Cell::new(0) };
                let caps = detect_capabilities(&env);
                json!({"caps": encode_caps(caps), "probes": env.probes.get()})
            }
            "getCapabilities" => {
                let env = Environment { variables: &a[0], win32: false, answer: false, probes: Cell::new(0) };
                encode_caps(images.get_capabilities(&env))
            }
            "getTerminalColorMode" => json!(match get_terminal_color_mode(caps(&a[0])) { TerminalColorMode::Ansi256 => "256color", TerminalColorMode::TrueColor => "truecolor" }),
            "resetCapabilitiesCache" => { images.reset_capabilities_cache(); Value::Null }
            "setCapabilities" => { last_caps = caps(&a[0]); images.set_capabilities(last_caps); Value::Null }
            "setCapabilityOverrides" => {
                images.set_capability_overrides(CapabilityOverrides {
                    images: a[0].get("images").map(protocol), true_color: a[0]["trueColor"].as_bool(), hyperlinks: a[0]["hyperlinks"].as_bool(),
                });
                Value::Null
            }
            "setCellDimensions" => { images.set_cell_dimensions(cells(&a[0])); Value::Null }
            "getCellDimensions" => { let v = images.get_cell_dimensions(); json!({"widthPx": v.width_px, "heightPx": v.height_px}) }
            "allocateImageId" => json!(allocate_image_id_from_sample(number(&a[0]))),
            "calculateImageRows" => json!(calculate_image_rows(dim(&a[0]), number(&a[1]), cells(&a[2]))),
            "calculateImageCellSize" => {
                let v = calculate_image_cell_size(dim(&a[0]), number(&a[1]), a[2].as_f64(), cells(&a[3]), boolean(&a[4]));
                json!({"columns": v.columns, "rows": v.rows})
            }
            "encodeKitty" => json!(encode_kitty(string(&a[0]), KittyOptions {
                columns: opt_usize(&a[1]["columns"]), rows: opt_usize(&a[1]["rows"]), image_id: opt_u32(&a[1]["imageId"]), move_cursor: a[1]["moveCursor"].as_bool(),
            })),
            "encodeITerm2" => json!(encode_iterm2(string(&a[0]), ITerm2Options {
                width: num_or_string(&a[1]["width"]).as_deref(), height: num_or_string(&a[1]["height"]).as_deref(), name: a[1]["name"].as_str(),
                preserve_aspect_ratio: a[1]["preserveAspectRatio"].as_bool(), inline: a[1]["inline"].as_bool(),
            })),
            "deleteKittyImage" => json!(delete_kitty_image(unsigned(&a[0]) as u32)),
            "deleteAllKittyImages" => json!(delete_all_kitty_images()),
            "deleteAllKittyPlacements" => json!(delete_all_kitty_placements()),
            "getPngDimensions" => encode_dim(get_png_dimensions(string(&a[0]))),
            "getJpegDimensions" => encode_dim(get_jpeg_dimensions(string(&a[0]))),
            "getGifDimensions" => encode_dim(get_gif_dimensions(string(&a[0]))),
            "getWebpDimensions" => encode_dim(get_webp_dimensions(string(&a[0]))),
            "getImageDimensions" => encode_dim(get_image_dimensions(string(&a[0]), string(&a[1]))),
            "renderImage" => images.render_image(string(&a[0]), dim(&a[1]), ImageRenderOptions {
                max_width_cells: a[2]["maxWidthCells"].as_f64(), max_height_cells: a[2]["maxHeightCells"].as_f64(),
                preserve_aspect_ratio: a[2]["preserveAspectRatio"].as_bool(), image_id: opt_u32(&a[2]["imageId"]), move_cursor: a[2]["moveCursor"].as_bool(),
            }, last_caps).map_or(Value::Null, |v| {
                let mut out = json!({"sequence": v.sequence, "columns": v.columns, "rows": v.rows});
                if let Some(id) = v.image_id { out["imageId"] = json!(id); }
                out
            }),
            "imageFallback" => json!(image_fallback(string(&a[0]), Some(dim(&a[1])), a[2].as_str(), a[3].as_str(), last_caps)),
            "hyperlink" => json!(hyperlink(string(&a[0]), string(&a[1]))),
            "getMaxKittyImageRows" => json!(images.get_max_kitty_image_rows()),
            "registerKittyImageMetadata" => {
                images.register_kitty_image_metadata(KittyImageMetadata {
                    image_id: unsigned(&a[0]["imageId"]) as u32, columns: unsigned(&a[0]["columns"]), rows: unsigned(&a[0]["rows"]),
                    width_px: unsigned(&a[0]["widthPx"]) as u32, height_px: unsigned(&a[0]["heightPx"]) as u32,
                });
                Value::Null
            }
            "getKittyImageMetadata" => images.get_kitty_image_metadata(string(&a[0])).map_or(Value::Null, |m| json!({
                "imageId": m.image_id, "columns": m.columns, "rows": m.rows, "widthPx": m.width_px, "heightPx": m.height_px,
            })),
            "getKittyImagePlacementRows" => json!(images.get_kitty_image_placement_rows(string(&a[0]))),
            "getKittyImagePlacement" => images.get_kitty_image_placement(string(&a[0])).map_or(Value::Null, |p| json!({
                "imageId": p.image_id, "transmissionGeneration": p.transmission_generation, "transmissionBytes": p.transmission_bytes,
                "estimatedDecodedBytes": p.estimated_decoded_bytes, "rows": p.rows, "sequence": p.sequence, "replacementLine": p.replacement_line,
            })),
            "isImageLine" => json!(is_image_line(string(&a[0]))),
            "getImageLineExtent" => images.get_image_line_extent(string(&a[0])).map_or(Value::Null, |e| json!({
                "firstRow": e.first_row, "lastRow": e.last_row, "startCol": e.start_col, "endCol": e.end_col,
            })),
            "stripImageSequences" => json!(strip_image_sequences(string(&a[0]))),
            "cropKittyImageLine" => json!(images.crop_kitty_image_line(string(&a[0]), a[1].as_i64().unwrap() as isize, a[2].as_i64().unwrap() as isize)),
            unknown => panic!("unknown operation {unknown}"),
        }
        },
    );
}

#[test]
fn generated_ids_fit_kitty_protocol() {
    for _ in 0..1024 {
        assert!((1..=0x7fff_ffff).contains(&allocate_image_id()));
    }
}
