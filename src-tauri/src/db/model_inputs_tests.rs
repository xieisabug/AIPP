use super::*;
use serde_json::json;

#[test]
fn model_inputs_match_the_offer_not_price_output_or_alias() {
    let catalog = parse(&json!({"a":{
        "endpoints":["https://api.example.org/v1/"],
        "models":{
            "model-A":{"model":"canonical","input":3, "inputs":["text","image"]},
            "model-B":{"input":2,"output":["image"]},
            "model-C":{"inputs":["audio","video"],"endpoint":"https://other.example.org/v2"}
        }
    }}));
    let models = &catalog["https://api.example.org/v1"];
    assert_eq!(models.len(), 1);
    assert_eq!(models["model-A"], [true, false, false]);
    assert_eq!(catalog["https://other.example.org/v2"]["model-C"], [false, true, true]);
    for url in [
        "http://api.example.org/v1",
        "https://api.example.org/v1?test",
        "https://user@api.example.org/v1",
        "https://api.example.org/v2",
        "https://api.example.org.invalid/v1",
    ] {
        assert!(!catalog.contains_key(&endpoint_key(url).unwrap_or_default()));
    }
}

#[test]
fn model_inputs_conflicting_offers_only_keep_common_inputs() {
    let catalog = parse(&json!({
        "a":{"endpoints":["https://EXAMPLE.org"],"models":{"x":{"inputs":["image","audio"]}}},
        "b":{"endpoints":["https://example.org/"],"models":{"x":{"inputs":["audio"]}}}
    }));
    assert_eq!(catalog["https://example.org"]["x"], [false, true, false]);
    assert!(parse(
        &json!({"a":{"endpoints":["https://example.org"],"models":{"x":{"input":0.1}}}})
    )
    .is_empty());
}
