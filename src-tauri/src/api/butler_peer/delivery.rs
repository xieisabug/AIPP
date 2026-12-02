//! A peer input keeps its exchange provenance even when it takes over a busy turn.
use super::*;
use crate::api::ai::{agent_driver::events::AgentEventIdentity, events::ConversationEvent};
use crate::errors::AppError;
use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex};

#[derive(Clone)]
pub(super) enum Point {
    Interrupt,
    ModelTool(i64),
    NativeTool { run: String, response: i64 },
}

tokio::task_local! { static POINT: Option<Point>; }
pub(super) async fn at<T>(point: Option<Point>, work: impl std::future::Future<Output=T>) -> T {
    POINT.scope(point, work).await
}
pub(super) fn current_point() -> Option<Point> {
    POINT.try_with(Clone::clone).ok().flatten()
}

// Only pending steer deliveries need tool events. The database owns the work;
// an event grants a single, process-local opportunity on its originating turn.
static ARMED: LazyLock<Mutex<BTreeMap<(i64, i64), Option<Point>>>> = LazyLock::new(Default::default);

fn steer_key(ex: &Exchange) -> Option<(i64, i64)> {
    let (dest, mode) = ex.delivery();
    (mode == DeliveryMode::Steer && matches!(ex.state.as_str(), "queued" | "returning")).then_some((dest, ex.id))
}
pub(super) fn arm(ex: &Exchange) {
    if let Some(key) = steer_key(ex) { ARMED.lock().unwrap().entry(key).or_default(); }
}
pub(super) fn refresh(conn: &Connection, exchanges: &[Exchange]) -> anyhow::Result<()> {
    let mut armed = ARMED.lock().unwrap();
    // Enqueues can race the worker snapshot. Check missing entries against the
    // committed exchange before retiring them.
    let mut live = std::collections::HashSet::new();
    for ex in exchanges {
        if let Some(key) = steer_key(ex) { live.insert(key); armed.entry(key).or_default(); }
    }
    let missing: Vec<_> = armed.keys().filter(|key| !live.contains(*key)).copied().collect();
    for key in missing {
        if peer::get(conn, key.1)?.as_ref().and_then(steer_key) != Some(key) { armed.remove(&key); }
    }
    Ok(())
}

fn tool_finished(event: &ConversationEvent) -> bool {
    matches!(event.data["status"].as_str(), Some("success" | "failed" | "error" | "completed"))
        && match event.r#type.as_str() {
            "mcp_tool_call_update" => true,
            "agent_activity" => matches!(event.data["kind"].as_str(), Some("tool" | "command" | "patch" | "file_read" | "file_write" | "file_search" | "file_delete" | "sub_agent" | "webSearch" | "imageGeneration" | "imageView" | "tool_use")),
            _ => false,
        }
}

pub(crate) fn observe_native_tool(identity: &AgentEventIdentity, event: &ConversationEvent) {
    if !tool_finished(event) { return; }
    let Some(response) = event.data["response_message_id"].as_i64().or(identity.response_message_id) else { return };
    let Some(run) = identity.run_id.as_ref() else { return };
    let dest = identity.conversation_id;
    let mut armed = ARMED.lock().unwrap();
    if let Some((_, edge)) = armed.range_mut((dest, 0)..=(dest, i64::MAX)).next() {
        *edge = Some(Point::NativeTool { run: run.clone(), response });
        wake();
    }
}

pub(super) fn point_for(ex: &Exchange) -> Option<Point> {
    let (dest, mode) = ex.delivery();
    match mode {
        DeliveryMode::Interrupt => Some(Point::Interrupt),
        DeliveryMode::Steer => ARMED.lock().unwrap().get_mut(&(dest, ex.id)).and_then(Option::take),
        DeliveryMode::Queue => None,
    }
}

/// Called after user priority messages get their chance and before the old model
/// continuation starts. A failed or deferred peer admission leaves it runnable.
pub(crate) fn after_model_tools(app: &AppHandle, dest: i64, source: Option<i64>) -> futures::future::BoxFuture<'_, Result<bool, AppError>> {
    let id = ARMED.lock().unwrap().range((dest, 0)..=(dest, i64::MAX)).next().map(|(key, _)| key.1);
    Box::pin(async move {
        let Some(id) = id else { return Ok(false) };
        // Ownership of a claimed delivery must survive cancellation of the model
        // task that reported this tool result.
        let app = app.clone();
        tokio::spawn(async move { deliver_after_model_tools(&app, id, dest, source).await })
            .await.map_err(|e| AppError::UnknownError(format!("会话 {dest} 协作 #{id} 投递任务结束异常：{e}")))?
            .map_err(|e| AppError::UnknownError(format!("会话 {dest} 工具结束后投递协作 #{id}：{e:#}")))
    })
}

async fn deliver_after_model_tools(app: &AppHandle, id: i64, dest: i64, source: Option<i64>) -> anyhow::Result<bool> {
    let conn = connection(app)?;
    let Some(ex) = peer::get(&conn, id)? else { return Ok(false) };
    if steer_key(&ex) != Some((dest, id)) || ensure_butler_enabled(app).await.is_err() { return Ok(false); }
    if ex.state == "queued" && !crate::api::butler_capabilities::enabled(app,
        crate::api::butler_capabilities::ButlerCapability::PeerCollaboration).await { return Ok(false); }
    let input = latest_input(&conn, dest)?;
    if source.is_some_and(|source| source < input) { return Ok(false); }
    if !peer::claim(&conn, &ex)? { return Ok(false); }
    let result = at(Some(Point::ModelTool(input)), deliver(app, &ex)).await;
    let latest = peer::get(&conn, id)?.context("插队后协作记录已删除")?;
    // Once written, a startup failure must not resume the old model under the new input.
    let written = if ex.state == "queued" { latest.input_id.is_some() } else { latest.state == "delivered" };
    if written { ARMED.lock().unwrap().remove(&(dest, id)); }
    if let Err(error) = result {
        peer::fail(&conn, id, &format!("协作 #{id} 工具结束后插队失败：{error:#}"))?;
    }
    updated(app);
    Ok(written)
}

fn latest_input(conn: &Connection, dest: i64) -> rusqlite::Result<i64> {
    conn.query_row("SELECT coalesce(max(id),0) FROM message WHERE conversation_id=?1 AND message_type='user'", [dest], |r| r.get(0))
}

/// Inside the recipient's admission lock. Recheck ownership and controls before
/// stopping anything, since a cancellation or user input can race model setup.
pub(super) async fn admit(app: &AppHandle, dest: i64, id: i64, leg: &str, point: Point) -> anyhow::Result<bool> {
    let conn = connection(app)?;
    let ex = peer::get(&conn, id)?.context("待投递协作已删除")?;
    if ensure_butler_enabled(app).await.is_err() { return Ok(false); }
    if leg == "request" && !crate::api::butler_capabilities::enabled(app,
        crate::api::butler_capabilities::ButlerCapability::PeerCollaboration).await { return Ok(false); }
    let mode = match leg {
        "request" if ex.state == "sending" && ex.target == dest => {
            crate::db::butler_control::ensure_delegation(&conn, ex.owner)?;
            ex.delivery_mode
        }
        "reply" if ex.state == "reply_sending" && ex.owner == dest => ex.reply_mode,
        _ => anyhow::bail!("协作 #{id} 已停止或投递归属不符"),
    };
    ensure!(!ex.stop_requested, "协作 #{id} 已停止");
    crate::db::butler_control::ensure_turn(&conn, dest)?;
    let anchor = conn.query_row("SELECT anchor FROM butler_peer_post WHERE exchange_id=?1 AND leg='request' AND outgoing=1",
        [id], |r| r.get(0))?;
    crate::db::butler_goal::assert_message_current(&conn, ex.owner, Some(anchor))?;
    let input = latest_input(&conn, dest)?;
    match point {
        Point::ModelTool(original) => {
            let token = app.state::<crate::state::message_token::MessageTokenManager>().get_cancel_token(dest).await;
            return Ok(mode == DeliveryMode::Steer && original == input && !token.is_some_and(|token| token.is_cancelled()));
        }
        Point::NativeTool { run, response } => {
            if mode != DeliveryMode::Steer || input > response { return Ok(false); }
            let binding = crate::api::ai::agent_driver::lifecycle::session_binding(app, dest)?;
            if !binding.is_some_and(|binding| binding.run_id == run) { return Ok(false); }
        }
        Point::Interrupt => ensure!(mode == DeliveryMode::Interrupt, "协作 #{id} 未指定打断"),
    }
    if busy(app, dest).await? {
        // finish_pending_messages can finalize partial prose. A completion watch
        // on the displaced input must never report that prose as the result.
        let displaced: Option<i64> = conn.query_row("SELECT max(id) FROM butler_peer_exchange WHERE target=?1 AND input_id=?2 AND state='waiting'",
            rusqlite::params![dest,input], |r| r.get(0))?;
        halt_turn_for_delivery(app, dest, if leg == "request" { ex.recipient } else { ex.sender }, Some(&format!("协作 #{id}"))).await?;
        if let Some(old) = displaced.filter(|old| !(leg == "reply" && Some(*old) == ex.parent)) {
            peer::fail_if_state(&conn, old, &format!("协作 #{id} 接手了当前回合，原请求未完成"), Some("waiting"))?;
        }
    }
    Ok(true)
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod tests;
