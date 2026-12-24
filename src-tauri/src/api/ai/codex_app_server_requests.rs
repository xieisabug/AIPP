//! Codex server-initiated calls. Keep unsupported features local to their RPC.
use super::*;

pub(super) const EXEC: &str = "execCommandApproval";
pub(super) const PATCH: &str = "applyPatchApproval";
pub(super) const DYNAMIC: &str = "item/tool/call";

#[derive(Default)]
pub(super) struct Session {
    pub thread: Option<String>,
    pub turn: Option<String>,
    pub dynamic_tools: Vec<Value>,
}

impl Session {
    pub fn foreign_request(&self, frame: &Value) -> bool {
        let Some(thread) = &self.thread else { return false };
        !codex_notification_matches_turn(frame, thread, self.turn.as_deref())
            || frame["params"]["conversationId"].as_str().is_some_and(|id| id != thread)
    }
}

pub(super) fn dynamic_specs(
    config: &CodexAppServerConfig,
    bridge_ready: bool,
) -> Result<Vec<Value>, String> {
    let Some(names) = config.env_vars.get("AIPP_CODEX_DYNAMIC_TOOLS").filter(|_| bridge_ready)
    else {
        return Ok(Vec::new());
    };
    crate::acp_mcp_bridge::codex_dynamic_specs(&config.selected_mcp_tools_payload, names)
}

pub(super) fn can_prompt(app: &tauri::AppHandle, conversation: i64) -> bool {
    crate::mcp::butler_tools::conversation_kind(app, Some(conversation)).is_ok_and(|kind| {
        super::super::agent_driver::unattended::UnattendedKind::of(&kind).is_none()
    })
}

pub(super) async fn reply(
    stdin: &mut tokio::process::ChildStdin,
    id: &Value,
    result: Value,
) -> Result<bool, String> {
    write_frame(stdin, &json!({"jsonrpc":"2.0","id":id,"result":result})).await?;
    Ok(true)
}

// These callbacks are opt-in. AIPP uses Codex-managed login and has no
// attestation issuer. Never read credentials or manufacture a successful reply.
pub(super) fn unavailable(frame: &Value) -> Option<Value> {
    let message = match frame["method"].as_str()? {
        "account/chatgptAuthTokens/refresh" => {
            "AIPP uses Codex-managed login. Sign in again using Codex."
        }
        "attestation/generate" => "AIPP has no client attestation provider.",
        _ => return None,
    };
    Some(json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32000,"message":message}}))
}

pub(super) fn legacy_response(selected: &str) -> Value {
    let decision = match selected {
        "accept" => json!("approved"),
        "acceptForSession" => json!("approved_for_session"),
        "decline" => json!({"denied":{"rejection":"User declined this request"}}),
        _ => json!("abort"),
    };
    json!({"decision":decision})
}

pub(super) fn explicit_user(params: &Value) -> bool {
    params["kind"] == "humanCommand"
}

pub(super) fn extra_options(
    method: &str,
    params: &Value,
    options: &mut Vec<AcpPermissionOptionPayload>,
) {
    let mut add = |id: &str, name: String, kind: &str| {
        options.push(AcpPermissionOptionPayload { option_id: id.into(), name, kind: kind.into() });
    };
    if method == "item/permissions/requestApproval" {
        let profile = &params["permissions"];
        if profile["network"].is_object() && profile["fileSystem"].is_object() {
            add("only:network", "本轮仅允许网络访问".into(), "allow_once");
            add("only:fileSystem", "本轮仅允许文件访问".into(), "allow_once");
        }
        add("strict", "本轮允许，后续命令逐条审核".into(), "allow_once");
    }
    if method != "item/commandExecution/requestApproval" {
        return;
    }
    if explicit_user(params) || params["kind"] == "writeStdin" {
        options.retain(|o| matches!(o.option_id.as_str(), "accept" | "decline" | "cancel"));
        return;
    }
    for (index, option) in params["availableDecisions"].as_array().into_iter().flatten().enumerate()
    {
        let rule = &option["applyNetworkPolicyAmendment"]["network_policy_amendment"];
        let Some(host) = rule["host"].as_str().filter(|host| !host.trim().is_empty()) else {
            continue;
        };
        let action = match rule["action"].as_str() {
            Some("allow") => "允许",
            Some("deny") => "拒绝",
            _ => continue,
        };
        // Both choices change policy, so neither is a plain rejection or a one-time approval.
        add(
            &format!("network:{index}"),
            format!("保存网络规则，{action}访问 {host}"),
            "allow_always",
        );
    }
}

pub(super) fn permission_response(params: &Value, selected: &str) -> Value {
    let profile = &params["permissions"];
    match selected {
        "accept" | "acceptForSession" | "strict" => {
            let mut result = json!({
                "permissions":params.get("permissions").cloned().unwrap_or_else(||json!({})),
                "scope":if selected == "acceptForSession" { "session" } else { "turn" }
            });
            if selected == "strict" {
                result["strictAutoReview"] = json!(true);
            }
            result
        }
        "only:network" | "only:fileSystem"
            if profile["network"].is_object() && profile["fileSystem"].is_object() =>
        {
            let key = selected.trim_start_matches("only:");
            json!({"scope":"turn","permissions":{(key):profile[key].clone()}})
        }
        _ => json!({"permissions":{}}),
    }
}

pub(super) fn dynamic_result(success: bool, text: &str) -> Value {
    json!({"success":success,"contentItems":[{"type":"inputText","text":text}]})
}

fn dynamic_output(result: &Value) -> Value {
    let items: Vec<_> = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            match (item["type"].as_str(), item["mimeType"].as_str(), item["data"].as_str()) {
                (Some("image"), Some(mime), Some(data)) if mime.starts_with("image/") => {
                    json!({"type":"inputImage","imageUrl":format!("data:{mime};base64,{data}")})
                }
                (Some("audio"), Some(mime), Some(data)) if mime.starts_with("audio/") => {
                    json!({"type":"inputAudio","audioUrl":format!("data:{mime};base64,{data}")})
                }
                _ => {
                    let text = item["text"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| item.get("json").unwrap_or(item).to_string());
                    json!({"type":"inputText","text":text})
                }
            }
        })
        .collect();
    json!({"success":result["isError"] != true, "contentItems":items})
}

pub(super) async fn dynamic_call(
    app: &tauri::AppHandle,
    conversation: i64,
    frame: &Value,
    cancellation: Option<&CodexRequestCancellation>,
) -> Result<Value, String> {
    let context = cancellation.ok_or("No active Codex turn")?;
    let prompt = context.mcp_prompt.as_ref().ok_or("No active AIPP tool scope")?;
    prompt.ensure_active()?;
    let params = &frame["params"];
    let name = params["tool"].as_str().ok_or("Missing dynamic tool name")?;
    let args = &params["arguments"];
    let session = &context.session;
    if !params["namespace"].is_null()
        || !args.is_object()
        || !session.dynamic_tools.iter().any(|tool| tool["name"] == name)
        || params["threadId"].as_str() != session.thread.as_deref()
        || session.thread.is_none()
        || !params["turnId"].is_string()
        || !params["callId"].is_string()
    {
        return Err("Dynamic tool is not registered for this request".into());
    }
    // Use the same guarded permission and scoped transport as the MCP bridge.
    let approval = json!({"method":elicitation::METHOD,"id":frame["id"],"params":{
        "mode":"form","serverName":"aipp","message":format!("允许调用 {name}？"),
        "_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":name,"tool_params":args}
    }});
    let decision = resolve_approval(app, conversation, &approval, cancellation, None).await?;
    if decision["action"] != "accept" {
        return Err("Dynamic tool was not approved".into());
    }
    let result = crate::acp_mcp_bridge::execute_codex_tool(app, prompt, name, args.clone()).await?;
    Ok(dynamic_output(&result))
}

#[cfg(test)]
#[path = "codex_app_server_requests_tests.rs"]
mod tests;
