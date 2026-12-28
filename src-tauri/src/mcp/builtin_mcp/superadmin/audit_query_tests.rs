use super::preview;
use serde_json::json;

#[test]
fn test_audit_preview_preserves_short_json_and_bounds_multibyte_text() {
    for value in [json!({"a": true}), json!("a".repeat(198)), json!(null)] {
        assert_eq!(preview(value.clone()), value);
    }
    for value in [json!("a".repeat(199)), json!({"name":"中".repeat(70)}), json!("🛠".repeat(70))] {
        let compact = value.to_string();
        let output = preview(value);
        let text = output.as_str().unwrap();
        assert!(text.len() <= 200);
        assert!(compact.starts_with(text.strip_suffix("...").unwrap()));
        assert!(text.len() >= 197);
    }
}
