use serde_json::Value;
use std::sync::LazyLock;

const SCRIPT: &[u8] = include_bytes!("../assets/report.js");
const STYLE: &[u8] = include_bytes!("../assets/report.css");
const FAVICON: &[u8] = include_bytes!("../assets/favicon.txt");
const THEME: &str = "(()=>{const key='felan-insights-theme';let theme;try{theme=localStorage.getItem(key)}catch{}if(theme!=='light'&&theme!=='dark')theme=matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light';document.documentElement.dataset.theme=theme})()";

pub(crate) fn render_report(analytics: &Value) -> String {
    let data = felan_json::to_string(analytics)
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026");
    static ESCAPED_SCRIPT: LazyLock<String> = LazyLock::new(|| {
        std::str::from_utf8(SCRIPT)
            .expect("report bundle is UTF-8")
            .replace("</", "<\\/")
    });
    let script = &*ESCAPED_SCRIPT;
    let style = std::str::from_utf8(STYLE).expect("report style is UTF-8");
    let favicon = std::str::from_utf8(FAVICON).expect("report favicon is UTF-8");
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light dark\"><meta name=\"theme-color\" content=\"#255f44\"><link rel=\"icon\" type=\"image/svg+xml\" href=\"{favicon}\"><title>Felan Code Insights</title><style>{style}</style><script>{THEME}</script></head><body><div id=\"root\"></div><script>window.__FELAN_INSIGHTS_DATA__={data};</script><script>{script}</script></body></html>"
    )
}
