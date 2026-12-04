use super::*;

/// Resolve the execution that actually produced this event, even after another
/// input has taken over the same member conversation.
fn source_turn(conn: &Connection, conversation: i64, source: i64) -> Result<Option<i64>> {
    Ok(conn.query_row("SELECT t.id FROM butler_chat_group_member m
        JOIN butler_chat_group_turn t ON t.member_id=m.id
        JOIN message s ON s.conversation_id=m.conversation_id AND s.id=?2
        WHERE m.conversation_id=?1 AND t.input_message_id<=s.id
        ORDER BY t.input_message_id DESC LIMIT 1", params![conversation, source], |r| r.get(0)).optional()?)
}

pub fn pending(conn: &Connection, id: i64) -> Result<Option<i64>> {
    Ok(conn.query_row("SELECT pending_interjection FROM butler_chat_group_turn WHERE id=?1 AND state='running'",
        [id], |r| r.get(0)).optional()?.flatten())
}

/// A late tool request from the superseded input must also remain stopped.
pub fn tool_displaced(conn: &Connection, conversation: i64, source: Option<i64>) -> Result<bool> {
    let Some(source) = source else { return Ok(false) };
    let Some(id) = source_turn(conn, conversation, source)? else { return Ok(false) };
    Ok(conn.query_row("SELECT pending_interjection IS NOT NULL FROM butler_chat_group_turn WHERE id=?1",
        [id], |r| r.get(0))?)
}

/// Called inside the same write transaction as final publication, or after a
/// complete tool batch. Keep the earlier input and results for timeline/replay.
pub(super) fn handoff(tx: &Connection, t: &Turn) -> Result<bool> {
    let Some(seq) = pending(tx, t.id)? else { return Ok(false) };
    ensure!(t.input_message_id.is_some(), "群回复 #{} 尚未写入执行输入", t.id);
    confirm_delivery(tx, t)?;
    queue_continuation(tx, t, seq)?;
    Ok(true)
}

fn queue_continuation(tx: &Connection, t: &Turn, seq: i64) -> Result<()> {
    tx.execute("UPDATE butler_chat_group_turn SET state='done',updated_at=?2 WHERE id=?1", params![t.id, now()])?;
    let next = insert_turn(tx, NewTurn { group: t.group_id, member: t.member_id, trigger: seq,
        origin: t.origin_seq, round: t.round, rounds: t.rounds, depth: t.depth })?;
    tx.execute("UPDATE butler_chat_group_turn SET interjection_of=?2 WHERE id=?1", params![next, t.id])?;
    Ok(())
}

/// The caller already has all tool results. Yield the old continuation only
/// if the post won the race, or if another checkpoint already took it over.
pub fn after_tools(conn: &mut Connection, conversation: i64, source: Option<i64>) -> Result<bool> {
    let Some(source) = source else { return Ok(false) };
    if !tool_displaced(conn, conversation, Some(source))? { return Ok(false); }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some(id) = source_turn(&tx, conversation, source)? else { return Ok(false) };
    let t = turn(&tx, id)?;
    let mut displaced = true;
    if let Some(seq) = pending(&tx, id)? {
        if let Some(text) = live_text(&tx, &t, seq)? {
            write_live_text(&tx, &t, seq, &text)?;
            displaced = false;
        } else {
            handoff(&tx, &t)?;
        }
    } else if t.state == "running" {
        displaced = false;
    }
    tx.commit()?;
    Ok(displaced)
}

/// Use the latest pending post after cancellation. A group stop or removal wins
/// even when the original actor acknowledges its interruption late.
pub fn after_interrupt(conn: &mut Connection, id: i64, input: i64) -> Result<bool> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let t = turn(&tx, id)?;
    let Some(seq) = t.pending_interjection else { return Ok(false) };
    if t.state != "running" || t.input_message_id != Some(input) { return Ok(false); }
    let m = member(&tx, t.member_id)?;
    if !m.active { return Ok(false); }
    if received_input(&tx, &t, &m)? { confirm_delivery(&tx, &t)?; }
    queue_continuation(&tx, &t, seq)?;
    tx.commit()?;
    Ok(true)
}

pub fn resume_idle_tools(conn: &mut Connection, id: i64) -> Result<bool> {
    if pending(conn, id)?.is_none() { return Ok(false); }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let t = turn(&tx, id)?;
    if !received_input(&tx, &t, &member(&tx, t.member_id)?)? { return Ok(false); }
    let resumed = handoff(&tx, &t)?;
    tx.commit()?;
    Ok(resumed)
}

/// A live native steer can deliver text without ending the actor's current
/// turn. Attachments use normal group dispatch with its file preparation.
pub fn live_text(conn: &Connection, t: &Turn, seq: i64) -> Result<Option<String>> {
    let through = t.input_through.context("群回复缺少输入位置")?;
    if seq <= through || pending(conn, t.id)?.is_none_or(|last| last < seq) { return Ok(None); }
    let m = member(conn, t.member_id)?;
    let delta = messages_between(conn, t.group_id, through, seq)?.into_iter()
        .filter(|message| message.sender_member != Some(m.id)).collect::<Vec<_>>();
    let (text, files, _) = format_input(conn, &get(conn, t.group_id)?, &delta, seq, None, m.joined_after, Some(through))?;
    Ok(files.is_empty().then_some(text))
}

pub fn record_live_text(conn: &mut Connection, t: &Turn, seq: i64, text: &str) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    write_live_text(&tx, t, seq, text)?;
    tx.commit()?;
    Ok(())
}

fn write_live_text(tx: &Connection, t: &Turn, seq: i64, text: &str) -> Result<()> {
    let changed = tx.execute("UPDATE butler_chat_group_turn SET input_through=?2,
        pending_interjection=CASE WHEN pending_interjection>?2 THEN pending_interjection END
        WHERE id=?1 AND state='running' AND input_through=?3 AND pending_interjection>=?2",
        params![t.id, seq, t.input_through])?;
    if changed == 1 {
        confirm_delivery(tx, t)?;
        let m = member(tx, t.member_id)?;
        let metadata = serde_json::json!({"origin":"butler_group_interjection","turn_id":t.id,"group_id":t.group_id,
            "member_id":m.id,"through_seq":seq});
        tx.execute("INSERT INTO message(conversation_id,message_type,content,created_time,token_count,input_token_count,output_token_count,metadata_json)
            VALUES(?1,'user',?2,?3,0,0,0,?4)", params![m.conversation_id,text,Utc::now(),metadata.to_string()])?;
        let input = tx.last_insert_rowid();
        tx.execute("UPDATE butler_chat_group_turn SET interjection_input_id=?2 WHERE id=?1", params![t.id, input])?;
        let through = t.input_through.context("群回复缺少输入位置")?;
        let delta = messages_between(tx,t.group_id,through,seq)?.into_iter()
            .filter(|message|message.sender_member!=Some(m.id)).collect::<Vec<_>>();
        let (_,_,included) = format_input(tx,&get(tx,t.group_id)?,&delta,seq,None,m.joined_after,Some(through))?;
        crate::db::group_apps::remember_input(tx,t.id,t.group_id,&included,input)?;
    }
    Ok(())
}
