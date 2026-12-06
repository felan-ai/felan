pub const PROVIDER_ID: &str = "antigravity";
pub(crate) const AGENT_NAME: &str = "felan";
pub(crate) const MCP_TOOL_PREFIX: &str = "mcp_felan_";
pub(crate) const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

pub(crate) fn js_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' |
        '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}
