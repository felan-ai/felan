use std::io::Cursor;

use felan_acp::{ServeOptions, serve};

#[tokio::test]
async fn matches_recorded_stateless_exchanges() {
    let source = include_str!("../wire-cases.json");
    let recordings = felan_json::parse(source).expect("valid recordings");
    for (name, exchange) in recordings.as_object().expect("cases") {
        let exchange = exchange.as_array().expect("exchange");
        let wire = |side| {
            exchange
                .iter()
                .filter(|row| row["side"] == side)
                .map(|row| felan_json::to_string(&row["message"]) + "\n")
                .collect::<String>()
        };
        let version = exchange
            .iter()
            .find_map(|row| row["message"]["result"]["agentInfo"]["version"].as_str())
            .unwrap_or_default();
        let mut output = Vec::new();
        serve(
            ServeOptions::new("", version),
            Cursor::new(wire("editor").replace("<root>", "/tmp/felan-acp-cases")),
            &mut output,
        )
        .await
        .expect(name);
        assert_eq!(
            String::from_utf8(output).expect("valid UTF-8"),
            wire("agent"),
            "{name}"
        );
    }
}
