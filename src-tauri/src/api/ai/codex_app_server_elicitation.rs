//! Codex MCP approval and form requests share one native RPC, but approvals
//! must use the guarded permission store rather than the general question UI.
use super::*;
use crate::api::ai::acp::{
    AcpElicitationDecision, AcpElicitationRequestEvent, AcpElicitationState,
};

pub(super) const METHOD: &str = "mcpServer/elicitation/request";

pub(super) fn is_tool_approval(frame: &Value) -> bool {
    let params = &frame["params"];
    frame["method"] == METHOD
        && (params.get("mode").is_none()
            || matches!(params["mode"].as_str(), Some("form" | "openai/form" | "openaiForm")))
        && params["_meta"]["codex_approval_kind"] == "mcp_tool_call"
}

fn interactive_request(
    params: &Value,
    id: String,
    conversation: i64,
) -> Result<(AcpElicitationRequestEvent, Option<tauri::Url>), &'static str> {
    match params.get("mode").map(Value::as_str).unwrap_or(Some("form")) {
        Some("url") => {
            let raw = params["url"].as_str().ok_or("网页交互缺少地址")?;
            let url = tauri::Url::parse(raw)
                .ok()
                .filter(|url| {
                    url.scheme() == "https"
                        && url.has_host()
                        && url.username().is_empty()
                        && url.password().is_none()
                })
                .ok_or("网页交互需要有效的 HTTPS 地址")?;
            let message = params["message"].as_str().ok_or("网页交互缺少说明")?;
            let server = params["serverName"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("网页交互缺少服务名")?;
            if !params["elicitationId"].as_str().is_some_and(|s| !s.is_empty()) {
                return Err("网页交互缺少请求标识");
            }
            // Keep the full URL (including any temporary token) out of all UI payloads.
            let event = AcpElicitationRequestEvent {
                request_id: id,
                conversation_id: Some(conversation),
                agent_kind: CODEX_APP_SERVER_API_TYPE.into(),
                message: message.replace(raw, &url.origin().ascii_serialization()),
                schema: json!({"type":"url", "origin":url.origin().ascii_serialization(), "server": server}),
            };
            Ok((event, Some(url)))
        }
        Some("form" | "openai/form" | "openaiForm") => form_event(params, id, conversation)
            .map(|event| (event, None))
            .map_err(|_| "无法显示此表单"),
        Some("openai/userVerification") => Err("当前 Codex 通道未启用本机身份验证"),
        _ => Err("暂不支持此交互方式"),
    }
}

pub(super) fn approval_response(decision: AcpPermissionDecision) -> Value {
    let action = match decision {
        AcpPermissionDecision::Selected(value) if value == "accept" => "accept",
        AcpPermissionDecision::Selected(value) if value == "decline" => "decline",
        _ => "cancel",
    };
    // No persistence metadata: accepting this request authorizes this call only.
    json!({"action": action, "content": null})
}

fn form_event(
    params: &Value,
    id: String,
    conversation: i64,
) -> Result<AcpElicitationRequestEvent, String> {
    let message = params["message"].as_str().ok_or("Codex elicitation omitted message")?;
    let mut schema = params["requestedSchema"].clone();
    if !schema.is_object() || schema.get("type").is_some_and(|kind| kind != "object") {
        return Err("Unsupported form shape".into());
    }
    if let Some(required) = schema.get("required") {
        let keys = required.as_array().ok_or("Invalid required fields")?;
        for key in keys {
            if schema["properties"].get(key.as_str().ok_or("Invalid field name")?).is_none() {
                return Err("Required field is missing".into());
            }
        }
    }
    if !schema["properties"].is_object() {
        return Err("Unsupported form shape".into());
    }
    schema["type"] = json!("object");
    let properties = schema
        .get_mut("properties")
        .and_then(Value::as_object_mut)
        .ok_or("Codex elicitation requestedSchema must contain object properties")?;
    // MCP uses const; the shared ACP form UI uses value for titled choices.
    for field in properties.values_mut() {
        if ["title", "description"]
            .iter()
            .any(|key| field.get(*key).is_some_and(|value| !value.is_string()))
        {
            return Err("Invalid form label".into());
        }
        if !matches!(
            field["type"].as_str(),
            Some("string" | "number" | "integer" | "boolean" | "array")
        ) {
            return Err("Unsupported form field".into());
        }
        if field["type"] == "array"
            && !field["items"]["enum"].is_array()
            && !field["items"]["anyOf"].is_array()
        {
            return Err("Unsupported array field".into());
        }
        for pointer in ["/enum", "/items/enum", "/enumNames"] {
            if let Some(values) = field.pointer(pointer) {
                if !values.as_array().is_some_and(|items| items.iter().all(Value::is_string)) {
                    return Err("Unsupported form choices".into());
                }
            }
        }
        for pointer in ["/oneOf", "/items/anyOf"] {
            if field.pointer(pointer).is_some_and(|options| !options.is_array()) {
                return Err("Invalid choice list".into());
            }
            if let Some(options) = field.pointer_mut(pointer).and_then(Value::as_array_mut) {
                for option in options {
                    if !option["title"].is_string()
                        || !option
                            .get("const")
                            .or_else(|| option.get("value"))
                            .is_some_and(Value::is_string)
                    {
                        return Err("Invalid form choice".into());
                    }
                    if let Some(value) = option.get("const").cloned() {
                        option
                            .as_object_mut()
                            .ok_or("Invalid Codex elicitation choice")?
                            .insert("value".into(), value);
                    }
                }
            }
        }
        if let Some(names) = field.get("enumNames").and_then(Value::as_array).cloned() {
            if let Some(values) = field.get("enum").and_then(Value::as_array) {
                let options = values
                    .iter()
                    .enumerate()
                    .map(|(index, value)| {
                        json!({
                            "value": value, "title": names.get(index).unwrap_or(value)
                        })
                    })
                    .collect::<Vec<_>>();
                field.as_object_mut().unwrap().insert("oneOf".into(), json!(options));
            }
        }
    }
    Ok(AcpElicitationRequestEvent {
        request_id: id,
        conversation_id: Some(conversation),
        agent_kind: CODEX_APP_SERVER_API_TYPE.into(),
        message: message.into(),
        schema,
    })
}

fn form_response(decision: AcpElicitationDecision) -> Value {
    match decision {
        AcpElicitationDecision::Accepted(content) => {
            json!({"action": "accept", "content": content})
        }
        AcpElicitationDecision::Declined => json!({"action": "decline", "content": null}),
        AcpElicitationDecision::Cancelled => json!({"action": "cancel", "content": null}),
    }
}

async fn wait_form(
    state: &AcpElicitationState,
    id: &str,
    receiver: oneshot::Receiver<AcpElicitationDecision>,
    cancellation: Option<&CodexRequestCancellation>,
) -> (Value, Option<crate::api::ai::acp::AcpPermissionResolution>) {
    match wait_codex_interaction(
        async { Ok(receiver.await.unwrap_or(AcpElicitationDecision::Cancelled)) },
        cancellation,
    )
    .await
    {
        Ok(decision) => (form_response(decision), None),
        Err(_) => (
            form_response(AcpElicitationDecision::Cancelled),
            state.resolve_request(id, AcpElicitationDecision::Cancelled).await,
        ),
    }
}

fn warn_user(app: &tauri::AppHandle, conversation: i64, reason: &'static str) {
    warn!(conversation, reason, "Declining Codex interaction");
    let _ = emit_permission_request_event(
        app,
        "codex-interaction-warning",
        Some(conversation),
        &json!({"conversation_id":conversation,"reason":reason}),
    );
}

fn navigate(result: Value, stopped: bool, open: impl FnOnce() -> bool) -> Value {
    if stopped {
        return json!({"action":"cancel","content":null});
    }
    if result["action"] != "accept" {
        return result;
    }
    let action = if open() { "accept" } else { "decline" };
    json!({"action":action,"content":null})
}

pub(super) async fn handle_form(
    app: &tauri::AppHandle,
    conversation: i64,
    stdin: &mut tokio::process::ChildStdin,
    frame: &Value,
    cancellation: Option<&CodexRequestCancellation>,
) -> Result<bool, String> {
    if frame["method"] != METHOD || is_tool_approval(frame) {
        return Ok(false);
    }
    let rpc_id = frame.get("id").ok_or("Codex elicitation missing request id")?;
    let id = format!(
        "codex:elicitation:{conversation}:{}:{}",
        cancellation.map(|context| context.run_id.as_str()).unwrap_or("startup"),
        rpc_id_key(rpc_id)
    );
    let interaction = interactive_request(&frame["params"], id.clone(), conversation);
    let (event, destination) = match interaction {
        Ok(request) if super::requests::can_prompt(app, conversation) => request,
        other => {
            let reason = other.err().unwrap_or("无人值守时不能等待用户操作");
            warn_user(app, conversation, reason);
            return super::requests::reply(
                stdin,
                rpc_id,
                form_response(AcpElicitationDecision::Declined),
            )
            .await;
        }
    };
    let scope = crate::api::ai::agent_driver::approval::AgentRequestScope {
        driver_id: Some(CODEX_APP_SERVER_API_TYPE.into()),
        instance_id: cancellation.and_then(|context| context.instance_id),
        conversation_id: Some(conversation),
        run_id: cancellation.map(|context| context.run_id.clone()),
    };
    let state = app.state::<AcpElicitationState>();
    let (sender, receiver) = oneshot::channel();
    let declined = form_response(AcpElicitationDecision::Declined);
    if state.store_request_scoped(id.clone(), Some(conversation), sender, scope).await.is_err() {
        return super::requests::reply(stdin, rpc_id, declined).await;
    }
    if state.attach_form(event.clone()).await.is_err()
        || emit_permission_request_event(
            app,
            crate::api::operation_api::ACP_ELICITATION_REQUEST_EVENT,
            Some(conversation),
            &event,
        )
        .is_err()
    {
        state.remove_request(&id).await;
        warn_user(app, conversation, "无法显示 Codex 交互请求，已拒绝本次操作");
        return super::requests::reply(stdin, rpc_id, declined).await;
    }
    let (mut result, cancelled) = wait_form(&state, &id, receiver, cancellation).await;
    if let Some(resolution) = cancelled {
        crate::api::ai::acp::notify_cancelled_acp_elicitation_requests(app, vec![(id, resolution)])
            .await;
    }
    if let Some(url) = destination {
        use tauri_plugin_opener::OpenerExt;
        // Only the scoped decision winner can navigate. Accept is not proof of authorization.
        let stopped = cancellation.is_some_and(|c| *c.signal.borrow() != c.generation);
        result = navigate(result, stopped, || {
            if app.opener().open_url(url.as_str(), None::<&str>).is_ok() {
                return true;
            }
            warn_user(
                app,
                conversation,
                "无法打开浏览器，已拒绝本次操作。请检查默认浏览器设置后重试。",
            );
            false
        });
    }
    super::requests::reply(stdin, rpc_id, result).await
}

#[cfg(test)]
#[path = "codex_app_server_elicitation_tests.rs"]
mod tests;
