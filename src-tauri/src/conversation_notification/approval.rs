//! Native callbacks carry an opaque ticket and a choice index. Only the live offer supplies
//! request IDs and decisions. Resolving in any window invalidates every button on that offer.
use super::NativeButton;
use crate::api::ai::acp::{AcpPermissionRequestEvent, AcpPermissionState};
use crate::api::ai::agent_driver::approval::{AgentRequestScope, AgentReplyTarget, AgentInteractionReply, AgentPermissionReply};
use crate::api::operation_api::{self, ACP_PERMISSION_REQUEST_EVENT, OPERATION_PERMISSION_REQUEST_EVENT};
use crate::vault::approval::{Decision, VaultUseRequest};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use tauri::{AppHandle, Manager};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Operation(String), Agent(String), Tool(i64), Vault(String), Input(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Reply {
    Operation(&'static str), Agent(Option<String>), Tool(bool), Vault(Decision), DeclineInput, Open,
}

#[derive(Debug)]
pub(crate) struct Offer {
    pub target: Target,
    choices: Vec<(String, Reply)>,
}

impl Offer {
    pub fn permission(event: &str, payload: &serde_json::Value) -> Option<Self> {
        if event == OPERATION_PERMISSION_REQUEST_EVENT {
            let id = payload["request_id"].as_str()?;
            let mut choices = vec![("允许一次", "allow"), ("拒绝", "deny")];
            if payload["operation"].as_str()? != "superadmin_execute" {
                choices.extend([("本会话允许", "allow_for_conversation"), ("添加到助手工作区", "allow_for_assistant"), ("加入全局白名单", "allow_and_save")]);
            }
            return Some(Self { target: Target::Operation(id.into()), choices: choices.into_iter()
                .map(|(label, decision)| (label.into(), Reply::Operation(decision))).collect() });
        }
        if event != ACP_PERMISSION_REQUEST_EVENT { return None; }
        let req: AcpPermissionRequestEvent = serde_json::from_value(payload.clone()).ok()?;
        let agent = req.agent_kind.as_deref();
        let mut has_cancel = false;
        let mut choices = Vec::new();
        for opt in req.options {
            let id = opt.option_id.as_str();
            let label = if matches!(agent, Some("kiro" | "antigravity")) && id == "__aipp_cancel_permission__" {
                has_cancel = true;
                "取消请求"
            } else if agent == Some("codex_app_server") {
                has_cancel |= id == "cancel";
                match id { "accept" => "允许一次", "acceptForSession" => "本会话允许", _ => &opt.name }
            } else {
                match opt.kind.as_str() {
                    "allow_once" => "允许一次", "reject_once" => "拒绝",
                    "allow_always" if agent == Some("opencode") && id == "always" => "允许并记住规则",
                    "allow_always" => "始终允许", "reject_always" => "始终拒绝",
                    _ if opt.name.is_empty() => "未知选项", _ => &opt.name,
                }
            };
            choices.push((label.to_string(), Reply::Agent(Some(opt.option_id))));
        }
        if !has_cancel { choices.push(("取消请求".into(), Reply::Agent(None))); }
        Some(Self { target: Target::Agent(req.request_id), choices })
    }

    pub fn tool(call: i64) -> Self {
        Self { target: Target::Tool(call), choices: vec![("允许一次".into(), Reply::Tool(true)), ("拒绝".into(), Reply::Tool(false))] }
    }

    pub fn vault(req: &VaultUseRequest) -> Self {
        let mut choices = vec![("允许一次".into(), Reply::Vault(Decision::Once)), ("拒绝".into(), Reply::Vault(Decision::Deny))];
        if req.can_allow_conversation { choices.push(("本会话允许".into(), Reply::Vault(Decision::Conversation))); }
        if let Some(origin) = req.destination.origin.as_ref().filter(|_| req.can_always) {
            let host = origin.split_once("://").map_or(origin.as_str(), |(_, host)| host);
            choices.push((format!("始终允许用于 {host}"), Reply::Vault(Decision::Always)));
        }
        Self { target: Target::Vault(req.request_id.clone()), choices }
    }

    pub fn input(id: String) -> Self {
        Self { target: Target::Input(id), choices: vec![("前往填写".into(), Reply::Open), ("拒绝".into(), Reply::DeclineInput)] }
    }
}

pub(crate) struct Ticket {
    id: Uuid,
    offer: Offer,
    conversation: Option<i64>,
    text: OnceLock<(String, String)>,
    agent_scope: OnceLock<AgentRequestScope>,
}

type Tickets = HashMap<Uuid, Arc<Ticket>>;
static LIVE: LazyLock<Mutex<Tickets>> = LazyLock::new(Mutex::default);

pub(super) fn is_live(id: Uuid) -> bool {
    LIVE.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&id)
}

impl Ticket {
    fn register_in(tickets: &mut Tickets, conversation: Option<i64>, offer: Offer) -> Option<Arc<Self>> {
        if tickets.values().any(|t| t.offer.target == offer.target) { return None; }
        let ticket = Arc::new(Self { id: Uuid::new_v4(), conversation, offer, text: OnceLock::new(), agent_scope: OnceLock::new() });
        tickets.insert(ticket.id, ticket.clone());
        Some(ticket)
    }

    pub fn register(conversation: Option<i64>, offer: Offer) -> Option<Arc<Self>> {
        Self::register_in(&mut LIVE.lock().unwrap_or_else(|e| e.into_inner()), conversation, offer)
    }

    pub async fn show(&self, app: &AppHandle, title: String, body: String) {
        if let Target::Agent(id) = &self.offer.target {
            let Some(state) = app.try_state::<AcpPermissionState>() else { return; };
            let Some(scope) = state.request_scope(id).await else { return; };
            if scope.conversation_id != self.conversation { return; }
            let _ = self.agent_scope.set(scope);
        }
        if !is_live(self.id) { return; }
        let _ = self.text.set((title, body));
        self.show_page(app, 0);
    }

    fn buttons(&self, start: usize, limit: usize) -> Vec<NativeButton> {
        let choices = &self.offer.choices;
        let paged = choices.len() > limit;
        let size = if paged { limit - 1 } else { limit };
        let mut buttons: Vec<_> = choices.iter().enumerate().skip(start).take(size).map(|(index, (label, _))|
            NativeButton { key: format!("{}:{index}", self.id), label: label.clone() }).collect();
        if paged {
            let next = if start + size < choices.len() { start + size } else { 0 };
            buttons.push(NativeButton { key: format!("{}:page-{next}", self.id),
                label: if next == 0 { "返回首组" } else { "更多操作" }.into() });
        }
        buttons
    }

    fn show_page(&self, app: &AppHandle, start: usize) {
        let Some((title, body)) = self.text.get() else { return; };
        let limit = if cfg!(target_os = "windows") { 5 } else if cfg!(target_os = "macos") { 4 } else { usize::MAX };
        super::show_buttons(app, self.conversation, title.clone(), body.clone(), false, self.buttons(start, limit));
    }
}

pub(crate) fn forget(target: Target) {
    LIVE.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, ticket| {
        if ticket.offer.target != target { return true; }
        #[cfg(target_os = "macos")]
        super::macos::forget_category(ticket.id);
        false
    });
}

fn lookup<'a>(tickets: &Tickets, key: &'a str) -> Option<(Arc<Ticket>, &'a str)> {
    let (id, action) = key.split_once(':')?;
    Some((tickets.get(&Uuid::parse_str(id).ok()?)?.clone(), action))
}

#[cfg(desktop)]
pub(super) fn clicked(app: &AppHandle, conversation: Option<i64>, key: &str) {
    let Some((ticket, action)) = lookup(&LIVE.lock().unwrap_or_else(|e| e.into_inner()), key) else {
        if key.split_once(':').is_some_and(|(id, _)| Uuid::parse_str(id).is_ok()) {
            super::show(app, conversation, "这条审批通知已失效".into(), "点击通知查看原会话。".into(), false);
        }
        return;
    };
    if let Some(page) = action.strip_prefix("page-") {
        if let Ok(start) = page.parse::<usize>() {
            if start < ticket.offer.choices.len() { ticket.show_page(app, start); }
        }
        return;
    }
    let Some((_, reply)) = action.parse::<usize>().ok().and_then(|i| ticket.offer.choices.get(i)) else { return; };
    if *reply == Reply::Open {
        super::activate(app, ticket.conversation);
        return;
    }
    let app = app.clone();
    let reply = reply.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = submit(&app, &ticket, reply).await {
            tracing::warn!(%error, "notification approval could not be applied");
            super::show(&app, ticket.conversation, "审批操作未完成".into(), "点击通知打开原会话，查看当前请求状态。".into(), false);
        }
    });
}

#[cfg(desktop)]
async fn submit(app: &AppHandle, ticket: &Ticket, reply: Reply) -> Result<(), String> {
    use crate::mcp::execution_api;
    match (&ticket.offer.target, reply) {
        (Target::Operation(id), Reply::Operation(choice)) =>
            operation_api::confirm_operation_permission(app.clone(), id.clone(), choice.into()).await.map(|_| ()),
        (Target::Agent(id), Reply::Agent(choice)) => {
            let scope = ticket.agent_scope.get().ok_or("审批请求已失效")?.clone();
            let decision = match choice {
                Some(option_id) => AgentPermissionReply::Select { option_id },
                None => AgentPermissionReply::Cancel,
            };
            operation_api::resolve_agent_interaction_response(app, AgentReplyTarget { request_id: id.clone(), scope },
                AgentInteractionReply::Permission(decision)).await.map(|_| ())
        }
        (Target::Vault(id), Reply::Vault(choice)) => crate::vault::approval::vault_respond_use_request(id.clone(), choice).await,
        (Target::Input(id), Reply::DeclineInput) => crate::vault::input::vault_decline_input(id.clone()).await,
        (Target::Tool(call), Reply::Tool(allow)) => {
            let kind = crate::mcp::butler_tools::conversation_kind(app, ticket.conversation).map_err(|e| e.to_string())?;
            let window = if kind.starts_with("butler_") {
                crate::api::butler_api::resolve_or_create_butler_execution_window(app)?
            } else {
                if app.get_webview_window("chat_ui").is_none() {
                    crate::window::create_chat_ui_window_hidden(app);
                }
                app.get_webview_window("chat_ui").ok_or("无法获取 Chat 执行窗口")?.as_ref().window()
            };
            if allow {
                execution_api::execute_mcp_tool_call(app.clone(), window, *call, true, Some(true)).await.map(|_| ())
            } else {
                execution_api::reject_mcp_tool_call(app.clone(), app.state(), app.state(), window, *call).await
            }
        }
        _ => Err("审批请求与选项不匹配".into()),
    }
}

#[cfg(test)]
#[path = "approval_tests.rs"]
mod tests;
