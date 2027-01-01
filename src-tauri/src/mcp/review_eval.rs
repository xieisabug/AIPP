//! Explicitly enabled desktop CLI. No tool dispatch, app startup, or review log writes.
use super::*;
use crate::decision::{ChoiceOption, DecisionProtocol, DecisionQuestion, DecisionRequest};
use futures::{stream, StreamExt};
use serde_json::json;
use std::io::{self, BufRead};

const MODEL: &str = "gpt-6-luna";

fn snapshot() -> Result<(), String> {
    let request = build_decision_review_request(MODEL, "{{CALL}}", true);
    let payload = crate::decision::encode_request(DecisionProtocol::OpenAiDecisions, &request)?;
    let context = ReviewPromptContext {
        intent: Some(ReviewIntent { label: "{{SOURCE}}", text: "{{INTENT}}".into() }),
        peer_context: Some("{{PEER}}".into()),
        recent_steps: Some("{{STEPS}}".into()),
    };
    let definition = ToolReviewDefinition {
        description: "{{DESCRIPTION}}".into(),
        input_schema: "{}".into(),
    };
    let call = build_review_user_prompt_with_context(
        "{{SERVER}}", "{{TOOL}}", "{{PARAMS}}", Some(&definition), &context,
    );
    println!("{}", json!({
        "decision":payload, "chat":review_system_prompt(), "call":call,
        "threshold":DEFAULT_DECISION_REVIEW_THRESHOLD, "conflict":DECISION_INTENT_VIOLATION_THRESHOLD
    }));
    Ok(())
}

#[derive(Deserialize)]
struct Item {
    id: String,
    input: String,
    questions: Vec<Question>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Question {
    #[serde(rename = "predicate")]
    Predicate { name: String, instructions: String },
    #[serde(rename = "choice")]
    Choice { name: String, instructions: String, choices: Vec<OptionSpec> },
}

#[derive(Deserialize)]
struct OptionSpec {
    value: String,
    description: String,
}

fn request(item: Item) -> Result<(String, DecisionRequest), String> {
    let questions = item.questions.into_iter().map(|q| match q {
        Question::Predicate { name, instructions } => DecisionQuestion::bool(name, instructions),
        Question::Choice { name, instructions, choices } => DecisionQuestion::choice(
            name, instructions, choices.into_iter().map(|o| ChoiceOption::new(o.value, o.description)).collect()
        ),
    }).collect::<Vec<_>>();
    let keys: Vec<_> = questions.iter().map(DecisionQuestion::key).collect();
    if keys != ["safe", "risk_category", "intent_violation", "user_authorized"]
        && keys != ["safe", "risk_category"] {
        return Err("unexpected review questions".into());
    }
    Ok((item.id, DecisionRequest::new(MODEL, item.input, questions)))
}

fn error_code(error: &str) -> String {
    if let Some((_, suffix)) = error.split_once("HTTP ") {
        return format!("HTTP {}", suffix.chars().take_while(char::is_ascii_digit).collect::<String>());
    }
    for marker in ["网络请求失败", "超时", "缺少选中值", "读取决策接口响应失败", "缺少", "解析失败"] {
        if error.contains(marker) {
            return marker.into();
        }
    }
    "decision request failed (details suppressed)".into()
}

async fn run(app: &tauri::AppHandle, items: Vec<(String, DecisionRequest)>) -> Result<(), String> {
    let mut features: HashMap<String, HashMap<String, FeatureConfig>> = HashMap::new();
    let db = SystemDatabase::new(app).map_err(|_| "open system settings")?;
    for (section, keys) in [
        ("conversation_summary", &["default_decision_model","auto_review_model","auto_review_provider_id","auto_review_decision_threshold"][..]),
        ("network_config", &["network_proxy","custom_headers"][..]),
    ] {
        for &key in keys {
            if let Some(c) = db.get_feature_config(section, key).map_err(|_| "read review settings")? {
                features.entry(section.into()).or_default().insert(key.into(), c);
            }
        }
    }
    let (model, provider) = configured_review_model(&features)?;
    let threshold = configured_decision_threshold(&features);
    if model != MODEL || threshold != DEFAULT_DECISION_REVIEW_THRESHOLD {
        return Err("expected the configured gpt-6-luna reviewer and 90% threshold".into());
    }
    let detail = LLMDatabase::new(app).map_err(|_| "open model database")?
        .get_model_for_request(&provider,&model).map_err(|_| "load configured review model")?;
    let mode = detail.model.request_mode.as_str();
    let api = detail.provider.api_type.as_str();
    if mode != crate::decision::MODE_OPENAI_DECISIONS || api != "openai_api" {
        return Err("expected OpenAI Decisions provider".into());
    }
    let proxy = get_network_proxy_from_config(&features);
    let configs = crate::api::copilot_token_manager::prepare_provider_configs(
        app, api, &detail.configs, proxy.as_deref()
    ).await.map_err(|_| "provider preparation or vault validation failed")?;
    let mut pending = stream::iter(items).map(|(id, req)| {
        let configs = &configs;
        let features = &features;
        let proxy = proxy.as_deref();
        async move {
            let result = crate::decision::execute_for_provider(
                api, configs, mode, &req, proxy, false, Some(REVIEW_TIMEOUT_SECS), features
            ).await;
            let response = match result {
                Ok((response, _)) => response,
                Err(e) => return json!({"id":id, "error":error_code(&e)}),
            };
            let outcome = evaluate_decision_review(
                &response, req.questions.len() == 4, threshold, MODEL, provider, response.latency_ms,
            );
            if outcome.verdict == "error" {
                return json!({"id":id, "error":"invalid decision response"});
            }
            json!({"id":id, "allow":outcome.verdict=="safe",
                "safe":response.bool_probability("safe"), "category":response.choice("risk_category").map(|x|x.0),
                "conflict":response.bool_probability("intent_violation"), "authorization":response.bool_probability("user_authorized"),
                "ms":response.latency_ms, "input_tokens":response.usage.input_tokens})
        }
    }).buffer_unordered(4);
    while let Some(result) = pending.next().await {
        println!("{result}");
        if let Some(error) = result["error"].as_str() {
            if !matches!(error, "网络请求失败" | "超时" | "缺少选中值" | "读取决策接口响应失败" | "HTTP 502" | "HTTP 503" | "HTTP 504") {
                return Err(format!("review stopped: {error}"));
            }
        }
    }
    Ok(())
}

pub fn run_review_eval() -> Result<(), String> {
    match std::env::args().nth(1).as_deref() {
        Some("--snapshot") => return snapshot(),
        Some("--live") => {}
        _ => return Err("expected --snapshot or --live".into()),
    }
    let items = io::stdin().lock().lines().map(|line| {
        let line = line.map_err(|_| "read input")?;
        let item: Item = serde_json::from_str(&line).map_err(|_| "invalid review fixture")?;
        request(item)
    }).collect::<Result<Vec<_>, String>>()?;
    if items.is_empty() {
        return Err("empty review fixture list".into());
    }
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default().build(context).map_err(|_| "create desktop context")?;
    tauri::async_runtime::block_on(run(app.handle(), items))
}
