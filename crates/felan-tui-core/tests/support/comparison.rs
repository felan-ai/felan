use std::collections::BTreeMap;

use felan_json::{parse, to_string};
use serde_json::{Value, json};

pub struct Comparison<'a> {
    name: &'a str,
    known: BTreeMap<(String, String), Value>,
    errors: Vec<String>,
    exact: usize,
    reported: usize,
}

impl<'a> Comparison<'a> {
    pub fn new(name: &'a str, differences: &str) -> Self {
        let mut known = BTreeMap::new();
        for line in differences.lines() {
            let row = parse(line).unwrap();
            let id = row[0].as_str().unwrap().to_string();
            let key = row[1].as_str().unwrap().to_string();
            assert!(known.insert((id, key), row[2].clone()).is_none());
        }
        Self {
            name,
            known,
            errors: Vec::new(),
            exact: 0,
            reported: 0,
        }
    }

    pub fn check(&mut self, id: &str, key: &str, result: &Value, expected: &Value) -> bool {
        let actual = to_string(result);
        let expected = to_string(expected);
        if actual == expected {
            self.exact += 1;
            return true;
        }
        if std::env::var_os("FELAN_TUI_CORE_REPORT_DIFFS").is_some() {
            println!(
                "difference {} {}",
                self.name,
                to_string(&json!([id, key, result]))
            );
        }
        let known = self.known.remove(&(id.to_string(), key.to_string()));
        if known
            .as_ref()
            .is_some_and(|value| to_string(value) == actual)
        {
            self.reported += 1;
        } else {
            self.errors.push(format!(
                "{}#{id} {key} returned {actual}, expected {expected}",
                self.name
            ));
        }
        false
    }

    pub fn finish(self) {
        println!(
            "{}: {} exact comparisons, {} reported differences",
            self.name, self.exact, self.reported
        );
        assert!(
            self.errors.is_empty(),
            "{} unexpected differences. First 12:\n{}",
            self.errors.len(),
            self.errors
                .into_iter()
                .take(12)
                .collect::<Vec<_>>()
                .join("\n")
        );
        assert!(
            self.known.is_empty(),
            "{} has stale reported differences: {:?}",
            self.name,
            self.known.keys()
        );
    }
}
