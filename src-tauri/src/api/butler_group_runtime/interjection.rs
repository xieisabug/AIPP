use super::*;
use crate::api::ai::agent_driver::lifecycle;
use crate::api::{ai_api::native_queue, butler_peer};
use crate::db::assistant_db::AssistantDatabase;

pub(super) async fn deliver(app: &AppHandle, turn: &group::Turn) -> anyhow::Result<()> {
    let Some(input) = turn.input_message_id else { return Ok(()) };
    if turn.pending_interjection.is_none() { return Ok(()); }
    let (id, member_id) = (turn.id, turn.member_id);
    let member = database(app, "读取插话接收人", move |conn| group::member(conn, member_id))
        .await.map_err(anyhow::Error::msg)?;
    let conversation = member.conversation_id;
    // ask_ai publishes its cancellable task or native actor under this same lock.
    let _admission = butler_peer::admit_turn(conversation).await;
    let _gate = lifecycle::lock_conversation(app, conversation).await?;
    let current = database(app, "读取插话", move |conn| group::turn(conn, id))
        .await.map_err(anyhow::Error::msg)?;
    let Some(seq) = current.pending_interjection else { return Ok(()) };
    if current.state != "running" || current.input_message_id != Some(input) { return Ok(()); }

    let native = AssistantDatabase::new(app)?.get_assistant(member.assistant_id)?.assistant_type == Some(4);
    if !native {
        if crate::mcp::execution_api::skip_group_tool_proposals(app, conversation, input).await? {
            // The running API-model tool batch has a continuation that consumes the post.
            return Ok(());
        }
        // Claim this input before a simultaneous tool completion can consume the
        // same post. A replacement cannot enter ask_ai until admission is released.
        if !continue_interrupted(app, id, input).await? { return Ok(()); }
        halt(app, &member, id).await?;
        changed(app, member.group_id);
        return Ok(());
    }

    let Some(session) = lifecycle::lookup_session(app, conversation).await? else { return Ok(()) };
    if !native_queue::active(&session)? { return Ok(()); }
    let target = session.snapshot["current_turn_id"].as_str();
    let text = if target.is_some() && !native_queue::pi_permission_changed(app, &session)? {
        let snapshot = current.clone();
        database(app, "准备插话", move |conn| group::interjection::live_text(conn, &snapshot, seq))
            .await.map_err(anyhow::Error::msg)?
    } else { None };

    if let (Some(target), Some(text)) = (target, text) {
        // A receipt can arrive after a long tool call. Stop and admission must
        // remain available while this member's serialized delivery is pending.
        drop(_gate);
        drop(_admission);
        match session.handle.steer(target.to_owned(), text.clone(), Vec::new()).await {
            Ok(()) => {
                database(app, "记录插话", move |conn| group::interjection::record_live_text(conn, &current, seq, &text))
                    .await.map_err(anyhow::Error::msg)?;
                return Ok(());
            }
            Err(error) => tracing::debug!(turn=id, %error, "native turn rejected group steering"),
        }
        let _admission = butler_peer::admit_turn(conversation).await;
        let _gate = lifecycle::lock_conversation(app, conversation).await?;
        let pending = database(app, "确认插话归属", move |conn| group::interjection::pending(conn, id))
            .await.map_err(anyhow::Error::msg)?;
        if pending.is_none() { return Ok(()); }
        if let Some(now) = lifecycle::lookup_session(app, conversation).await? {
            if now.run_id == session.run_id && now.snapshot["current_turn_id"] == target && native_queue::active(&now)? {
                halt(app, &member, id).await?;
            }
        }
        // A replacement cannot enter ask_ai until this admission guard is released.
        continue_interrupted(app, id, input).await?;
    } else {
        halt(app, &member, id).await?;
        continue_interrupted(app, id, input).await?;
    }
    changed(app, member.group_id);
    Ok(())
}

async fn halt(app: &AppHandle, member: &group::Member, id: i64) -> anyhow::Result<()> {
    let group_id = member.group_id;
    let result = butler_peer::halt_turn_for_delivery(app, member.conversation_id, member.name.clone(), Some(&format!("群回复 #{id}"))).await;
    if let Err(error) = result {
        let reason = format!("{} 的执行未能确认停止。插话已保留，等待会话空闲后继续。详情：{error:#}", member.name);
        database(app, "记录中断结果", move |conn| group::post_notice(conn, group_id, "error", &reason))
            .await.map_err(anyhow::Error::msg)?;
    }
    Ok(())
}

async fn continue_interrupted(app: &AppHandle, id: i64, input: i64) -> anyhow::Result<bool> {
    database(app, "接续插话", move |conn| group::interjection::after_interrupt(conn, id, input))
        .await.map_err(anyhow::Error::msg)
}
