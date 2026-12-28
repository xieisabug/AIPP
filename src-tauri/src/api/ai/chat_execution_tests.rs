use super::*;
use crate::api::ai::config::get_retry_attempts_from_config;

#[test]
fn test_chat_execution_keeps_explicit_notification_and_retry_policy() {
    let entry = |feature: &str, key: &str, value: &str| FeatureConfig {
        id: None, feature_code: feature.into(), key: key.into(), value: value.into(),
        data_type: "string".into(), description: None,
    };
    let features = HashMap::from([
        ("network_config".into(), HashMap::from([("retry_attempts".into(), entry("network_config", "retry_attempts", "0"))])),
        ("display".into(), HashMap::from([
            ("notification_on_completion".into(), entry("display", "notification_on_completion", "true")),
            ("notification_on_butler_reply".into(), entry("display", "notification_on_butler_reply", "false")),
        ])),
    ]);
    assert_eq!(get_retry_attempts_from_config(&features), 0);
    assert!(notification_enabled(&features));
    assert!(!butler_reply_notifications_enabled(&features));
}

#[test]
fn test_stream_options_cover_native_reasoning_and_responses() {
    for (stream, provider, mode, tools, effort, expected) in [
        (true, "OpenAI", "chat", true, true, (true, true)),
        (true, "openai_api", "chat", true, false, (false, true)),
        (true, "openai", "responses", false, true, (false, true)),
        (true, "anthropic", "chat", true, true, (false, true)),
        (false, "openai", "responses", false, true, (false, false)),
    ] {
        let options = super::super::config::stream_capture(stream, provider, mode, tools, effort);
        assert_eq!((options.reasoning, options.accumulate), expected);
    }
}
