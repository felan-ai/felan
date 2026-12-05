use serde_json::Value;
use std::collections::HashSet;

// TypeBox checks uniqueItems by hash, not equality. Keep its markers, numeric bits
// and object key ordering, including collisions between differently shaped values.
struct Hash(u64);
impl Hash {
    fn byte(&mut self, byte: u8) {
        self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(1_099_511_628_211);
    }
    fn text(&mut self, s: &str) {
        self.byte(10);
        for b in s.bytes() {
            self.byte(b)
        }
    }
    fn visit(&mut self, value: &Value) {
        match value {
            Value::Null => self.byte(6),
            Value::Bool(b) => {
                self.byte(2);
                self.byte(u8::from(*b));
            }
            Value::Number(n) => {
                self.byte(7);
                for b in n.as_f64().expect("finite JSON number").to_le_bytes() {
                    self.byte(b);
                }
            }
            Value::String(s) => self.text(s),
            Value::Array(a) => {
                self.byte(0);
                for v in a {
                    self.visit(v);
                }
            }
            Value::Object(o) => {
                self.byte(8);
                let mut fields: Vec<_> = o.iter().filter(|(k, _)| *k != "constructor").collect();
                fields.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
                for (k, v) in fields {
                    self.text(k);
                    self.visit(v);
                }
            }
        }
    }
}
pub(super) fn check(items: &[Value]) -> bool {
    let mut seen = HashSet::new();
    items.iter().all(|v| {
        let mut h = Hash(14_695_981_039_346_656_037);
        h.visit(v);
        seen.insert(h.0)
    })
}
