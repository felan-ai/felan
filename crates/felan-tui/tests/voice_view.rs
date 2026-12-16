use felan_tui::voice_view::render_voice;
use felan_tui_core::colors::TerminalColorMode;
use felan_tui_view::theme::{ThemeOptions, bundled_client_themes};
use felan_voice_protocol::VoiceStatus;
use serde_json::json;

#[test]
fn original_voice_view_recordings() {
    let records = felan_json::parse(include_str!("voice-view-cases.json")).unwrap();
    let themes = bundled_client_themes(ThemeOptions {
        mode: TerminalColorMode::TrueColor,
        attributes: true,
    })
    .unwrap();
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let mut matched = 0;
    for (index, record) in records.as_array().unwrap().iter().enumerate() {
        if record["platform"]
            .as_str()
            .is_some_and(|value| value != platform)
        {
            continue;
        }
        let status: VoiceStatus = serde_json::from_value(record["status"].clone()).unwrap();
        let width = record["width"].as_u64().unwrap() as usize;
        let rows = record["rows"].as_u64().unwrap() as usize;
        let kitty = record["kitty"].as_bool().unwrap();
        let theme = record["theme"].as_str().unwrap();
        let actual = render_voice(&status, width, rows, kitty, &themes[theme]);
        assert_eq!(
            felan_json::to_string(&json!(actual)),
            felan_json::to_string(&record["expected"]),
            "case {index}, {} with {theme}, {width} columns, {rows} rows, kitty {kitty}",
            record["name"].as_str().unwrap(),
        );
        matched += 1;
    }
    assert_eq!(matched, 3092);
    println!("{matched} original voice render cases matched");
}
