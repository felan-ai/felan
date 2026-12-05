# Port rules

Behavior the port must keep exactly, learned from corrections. Every agent prompt rust-anything writes includes these rules. Edit them by hand, or add one with `rust-anything rules --add`.

- JSON that is compared with the original (frames, transcripts, stored rows, model requests) must equal JSON.stringify output byte for byte: insertion key order, ECMAScript number formatting, the same escapes. Write it with the JSON writer in felan-protocol, never with serde_json::to_string.
- Keep the unit each text limit uses. Protocol limits count UTF-8 bytes and stream offsets count Unicode code points, while TypeScript length, slice and indexOf count UTF-16 code units. Port each offset with the unit the original used.
- Regexes keep JavaScript semantics. Without the u flag, \w, \d, \b and case-insensitive matching are ASCII-only, so use (?-u) classes in the regex crate, and fancy-regex for lookaround or backreferences.
- Never start, stop, restart or attach to the production daemon and never read or write ~/.felan. Every daemon or client runs with an explicit isolated runtime directory under a fresh /tmp directory with isolated HOME and FELAN_AGENT_DIR.
- Match the original by default. A difference is allowed only when it fixes a bug in the original, makes the Rust build faster, or removes dependence on JavaScript runtime behavior (ADR-021). Report every difference under an "Incompatibilities" heading in the task result. Do not edit INCOMPATIBILITIES.md and do not widen a comparison rule.
- Error codes and messages that reach the wire or the command line must match the original exactly.
- Use indexmap where the order of a Map, Set or object reaches output. JavaScript puts integer-like object keys first in ascending numeric order.
- Timestamps are milliseconds since the epoch as in the original. Do not parse or format dates in local time unless the original does.
- Parse compared JSON with felan_json::parse and write it with felan_json::to_string. serde_json needs the float_roundtrip feature, which the workspace enables, or large numbers round differently from JSON.parse.
