use felan_engine::tiers::*;
use serde_json::Value;
fn candidate(v: &Value) -> Candidate<'_> {
    Candidate {
        provider: v["provider"].as_str().unwrap(),
        id: v["id"].as_str().unwrap(),
        name: v["name"].as_str(),
    }
}
#[test]
fn model_tiers() {
    let f = felan_json::parse(include_str!("tiers.json")).unwrap();
    let models: Vec<_> = f["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            let c = candidate(m);
            assert_eq!(family(c), m["family"]);
            assert_eq!(strength(c).as_str(), m["strength"]);
            c
        })
        .collect();
    for c in f["choices"].as_array().unwrap() {
        let selected = select(
            Tier::parse(c["tier"].as_str().unwrap()).unwrap(),
            &models,
            c.get("preferredModel").map(candidate),
            |m| Some(strength(m)),
        );
        assert_eq!(
            selected.map(format_reference),
            c.get("model").map(candidate).map(format_reference)
        );
    }
}
