use super::*;
use rusqlite::Connection;

fn setup() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE conversation(id INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT NOT NULL,assistant_id INTEGER,
            created_time DATETIME,updated_time DATETIME,conversation_kind TEXT NOT NULL DEFAULT 'normal',
            parent_butler_conversation_id INTEGER,is_hidden_from_normal_chat_list INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE message_attachment(id INTEGER PRIMARY KEY, message_id INTEGER, attachment_type INTEGER, attachment_url TEXT, attachment_content TEXT, attachment_hash TEXT, use_vector INTEGER DEFAULT 0, token_count INTEGER);
        CREATE TABLE message(id INTEGER PRIMARY KEY AUTOINCREMENT,conversation_id INTEGER NOT NULL,message_type TEXT NOT NULL,
            content TEXT NOT NULL,llm_model_id INTEGER,llm_model_name TEXT,created_time DATETIME,token_count INTEGER,
            input_token_count INTEGER,output_token_count INTEGER,parent_id INTEGER,finish_time DATETIME,
            tool_calls_json TEXT,metadata_json TEXT);").unwrap();
    crate::db::conversation_db::create_assistant_revision_schema(&conn).unwrap();
    group::schema(&conn).unwrap();
    schema(&conn).unwrap();
    conn
}

fn room(conn: &mut Connection, name: &str) -> group::Group {
    group::create(conn, name, &[(10, "写作助手".into()), (11, "研究员".into())]).unwrap()
}

#[test]
fn test_bind_only_mirrors_messages_after_binding() {
    let mut conn = setup();
    let g = room(&mut conn, "周报小组");
    group::post_user(&mut conn, g.id, "old", "绑定前的话", None).unwrap();
    let binding = bind(&conn, "oc_1", g.id, "ou_owner").unwrap();
    assert!(pending_messages(&conn, g.id, binding.mirrored_through, 20).unwrap().is_empty());

    let fresh = group::post_user(&mut conn, g.id, "new", "绑定后的话", None).unwrap();
    let pending = pending_messages(&conn, g.id, binding.mirrored_through, 20).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].1.seq, fresh.seq);

    advance(&conn, g.id, pending[0].0).unwrap();
    advance(&conn, g.id, 0).unwrap();
    let after = binding_for_group(&conn, g.id).unwrap().unwrap();
    assert_eq!(after.mirrored_through, pending[0].0, "watermark never moves backwards");
}

#[test]
fn test_bind_rejects_second_chat_or_second_group() {
    let mut conn = setup();
    let first = room(&mut conn, "甲群");
    let second = room(&mut conn, "乙群");
    bind(&conn, "oc_1", first.id, "ou_owner").unwrap();
    assert_eq!(bind(&conn, "oc_1", first.id, "ou_owner").unwrap().group_id, first.id, "rebinding the same pair is idempotent");
    let chat_taken = bind(&conn, "oc_1", second.id, "ou_owner").unwrap_err().to_string();
    assert!(chat_taken.contains("甲群"), "{chat_taken}");
    let group_taken = bind(&conn, "oc_2", first.id, "ou_owner").unwrap_err().to_string();
    assert!(group_taken.contains("甲群"), "{group_taken}");
}

#[test]
fn test_message_mapping_round_trip_prefers_first_card() {
    let mut conn = setup();
    let g = room(&mut conn, "周报小组");
    bind(&conn, "oc_1", g.id, "ou_owner").unwrap();
    record_message(&conn, "om_a", g.id, 3, "outbound").unwrap();
    record_message(&conn, "om_b", g.id, 3, "outbound").unwrap();
    record_message(&conn, "om_a", g.id, 9, "outbound").unwrap();
    assert_eq!(external_for_seq(&conn, g.id, 3).unwrap().as_deref(), Some("om_a"));
    assert_eq!(seq_for_external(&conn, g.id, "om_a").unwrap(), Some(3), "duplicates are ignored");
    assert_eq!(seq_for_external(&conn, g.id, "om_missing").unwrap(), None);

    unbind_group(&conn, g.id).unwrap();
    assert_eq!(external_for_seq(&conn, g.id, 3).unwrap(), None, "unbinding clears mappings");
    assert!(binding_for_chat(&conn, "oc_1").unwrap().is_none());
}

#[test]
fn test_repeated_inbound_recovers_mapping_after_post() {
    let mut conn = setup();
    let g = room(&mut conn, "项目组");
    bind(&conn, "oc_1", g.id, "ou_owner").unwrap();
    let key = "feishu:om_asset";
    assert!(!already_received(&conn, g.id, "om_asset", key).unwrap());
    let message = group::post_user(&mut conn, g.id, key, "@研究员 请审阅", None).unwrap();
    assert!(already_received(&conn, g.id, "om_asset", key).unwrap());
    assert_eq!(seq_for_external(&conn, g.id, "om_asset").unwrap(), Some(message.seq));
}

#[test]
fn test_skip_backlog_keeps_latest_messages() {
    let mut conn = setup();
    let g = room(&mut conn, "周报小组");
    let binding = bind(&conn, "oc_1", g.id, "ou_owner").unwrap();
    for i in 0..5 {
        group::post_user(&mut conn, g.id, &format!("k{i}"), &format!("第 {i} 条"), None).unwrap();
    }
    assert_eq!(skip_backlog(&conn, g.id, binding.mirrored_through, 2).unwrap(), 3);
    let through = binding_for_group(&conn, g.id).unwrap().unwrap().mirrored_through;
    let left = pending_messages(&conn, g.id, through, 20).unwrap();
    assert_eq!(left.iter().map(|(_, m)| m.body.as_str()).collect::<Vec<_>>(), ["第 3 条", "第 4 条"]);
    assert_eq!(skip_backlog(&conn, g.id, through, 2).unwrap(), 0);
}

#[test]
fn test_activity_reports_running_queued_and_current_round() {
    let mut conn = setup();
    let g = room(&mut conn, "讨论组");
    let members = group::active_members(&conn, g.id).unwrap();
    let ask = group::post_user(&mut conn, g.id, "ask", "大家讨论一下", None).unwrap();
    assert!(activity(&conn, g.id).unwrap().routing);
    group::route(&mut conn, g.id, ask.seq, &[members[0].id, members[1].id], 3).unwrap();
    let now = activity(&conn, g.id).unwrap();
    assert!(!now.routing);
    assert_eq!(now.queued, ["写作助手", "研究员"]);
    assert_eq!(now.round, Some((1, 3)));
    assert!(now.busy() && now.crowded());
    assert_ne!(now.signature(), Activity::default().signature());

    group::stop(&mut conn, g.id).unwrap();
    let idle = activity(&conn, g.id).unwrap();
    assert!(!idle.busy());
}

#[test]
fn test_member_chat_and_cascade_on_group_delete() {
    let mut conn = setup();
    let bound = room(&mut conn, "已绑定");
    let free = room(&mut conn, "未绑定");
    bind(&conn, "oc_1", bound.id, "ou_owner").unwrap();
    let bound_member = group::active_members(&conn, bound.id).unwrap().remove(0);
    let free_member = group::active_members(&conn, free.id).unwrap().remove(0);
    let chat = |conversation| member_chat(&conn, conversation).unwrap().map(|m| (m.chat_id, m.name, m.assistant_id));
    assert_eq!(chat(bound_member.conversation_id), Some((Some("oc_1".into()), "写作助手".into(), 10)));
    assert_eq!(chat(free_member.conversation_id), Some((None, "写作助手".into(), 10)));
    assert_eq!(chat(999_999), None);

    conn.execute("DELETE FROM conversation WHERE id=?1", [bound.id]).unwrap();
    assert!(binding_for_chat(&conn, "oc_1").unwrap().is_none(), "deleting the group removes its binding");
    assert!(bound_groups(&conn).unwrap().is_empty());
}
