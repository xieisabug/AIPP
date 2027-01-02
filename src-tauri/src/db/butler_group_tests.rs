use super::*;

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
    schema(&conn).unwrap();
    conn
}

fn group_with(conn: &mut Connection, names: &[&str]) -> (Group, Vec<Member>) {
    let invited = names.iter().enumerate().map(|(i, n)| (i as i64 + 10, n.to_string())).collect::<Vec<_>>();
    let group = create(conn, "产品讨论", &invited).unwrap();
    let members = active_members(conn, group.id).unwrap();
    (group, members)
}

#[test]
fn test_group_reaction_keeps_assistant_identity_across_reset_and_rejects_removed_members() {
    use crate::db::butler_group_reactions as reactions;
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let first = post_user(&mut conn, room.id, "first", "方案", None).unwrap();
    let member = &members[0];
    let turn = route(&mut conn, room.id, first.seq, &[member.id], 1).unwrap()[0];
    let (started, _, _) = run(&mut conn, turn);
    let input = started.input_message_id.unwrap();
    let request = || reactions::MemberRequest { emoji:"❤️".into(), seq:Some(first.seq), active:None };
    assert!(reactions::set_member(&mut conn,member.conversation_id,input,member.assistant_id,"same-assistant",request()).unwrap().1);
    let fresh = reset_member_context(&mut conn,room.id,member.assistant_id).unwrap().new_member;
    assert!(reactions::set_member(&mut conn,member.conversation_id,input,member.assistant_id,"same-assistant",request()).is_err());
    let next = post_user(&mut conn,room.id,"follow","再看看",None).unwrap();
    let id = route(&mut conn,room.id,next.seq,&[fresh.id],1).unwrap()[0];
    let (started, _, _) = run(&mut conn,id);
    let input = started.input_message_id.unwrap();
    let again = reactions::set_member(&mut conn,fresh.conversation_id,input,fresh.assistant_id,"same-assistant",request()).unwrap();
    assert!(!again.1);
    assert_eq!(again.0.reactions.items[0].count,1);
    remove_member(&mut conn,room.id,fresh.id,"移出").unwrap();
    assert!(reactions::set_member(&mut conn,fresh.conversation_id,input,fresh.assistant_id,"same-assistant",request()).is_err());
    let rows = reactions::details(&conn,room.id,first.seq).unwrap();
    assert_eq!(rows[0].name,"甲");
}

#[test]
fn test_group_reaction_feedback_per_member_retry_and_withdrawal() {
    use crate::db::butler_group_reactions as reactions;
    let mut conn = setup();
    let (room,members) = group_with(&mut conn,&["甲","乙"]);
    let target = append(&conn,room.id,Sender::Member(&members[0]),"message","蓝色版本",None,None,false).unwrap();
    reactions::set_user(&mut conn,room.id,target.seq,"💪",true).unwrap();
    reactions::set_user(&mut conn,room.id,target.seq,"😭",true).unwrap();
    reactions::set_user(&mut conn,room.id,target.seq,"😭",false).unwrap();
    let next = post_user(&mut conn,room.id,"ask","接着聊",None).unwrap();
    let ids = route(&mut conn,room.id,next.seq,&[members[0].id,members[1].id],1).unwrap();
    for (i, id) in ids.into_iter().enumerate() {
        let (turn,member,_) = run(&mut conn,id);
        let block = reactions::feedback(&mut conn,turn.id,member.conversation_id).unwrap().unwrap();
        assert!(block.contains("💪") && block.contains("甲") && !block.contains("😭") && !block.contains("蓝色版本"));
        let text = crate::utils::turn_context::append("群消息", crate::utils::turn_context::wrap([block]).as_deref());
        assert_eq!(crate::utils::turn_context::visible(&text),"群消息");
        let original = read_history(&conn, member.conversation_id,serde_json::from_value(serde_json::json!({"seq":target.seq})).unwrap()).unwrap();
        assert_eq!(original["messages"][0]["body"],"蓝色版本");
        if i == 0 { finish_turn(&mut conn,id,Outcome::Silent).unwrap(); }
        else { finish_turn(&mut conn,id,Outcome::Failed("通道未启动".into())).unwrap(); }
    }
    let next = post_user(&mut conn,room.id,"ask2","再看看",None).unwrap();
    let ids = route(&mut conn,room.id,next.seq,&[members[0].id,members[1].id],1).unwrap();
    for id in ids {
        let (_,member,_) = run(&mut conn,id);
        let feedback = reactions::feedback(&mut conn,id,member.conversation_id).unwrap();
        assert_eq!(feedback.is_some(),member.id == members[1].id);
        finish_turn(&mut conn,id,Outcome::Silent).unwrap();
    }
    reactions::set_user(&mut conn,room.id,target.seq,"💪",false).unwrap();
    let next = post_user(&mut conn,room.id,"ask3","换一个",None).unwrap();
    let id = route(&mut conn,room.id,next.seq,&[members[0].id],1).unwrap()[0];
    run(&mut conn,id);
    assert!(reactions::feedback(&mut conn,id,members[0].conversation_id).unwrap().unwrap().contains("撤销"));
}

#[test]
fn test_group_reaction_custom_image_catalog_and_legacy_post() {
    use crate::db::butler_group_reactions as reactions;
    use base64::{engine::general_purpose::STANDARD, Engine};
    let mut conn = setup();
    let (room,members) = group_with(&mut conn,&["甲"]);
    let post = post_user(&mut conn,room.id,"p","原文",None).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(16,16).write_to(&mut png,image::ImageFormat::Png).unwrap();
    let image = format!("data:image/png;base64,{}",STANDARD.encode(png.into_inner()));
    assert!(reactions::save_asset(&mut conn,"损坏","data:image/png;base64,AAAA").is_err());
    let asset = reactions::save_asset(&mut conn,"小猫探头",&image).unwrap();
    assert_eq!(asset.key,reactions::save_asset(&mut conn,"小猫探头",&image).unwrap().key);
    let catalog = reactions::member_catalog(&conn,members[0].conversation_id).unwrap();
    assert_eq!(catalog["defaults"].as_array().unwrap().len(),15);
    assert_eq!(catalog["custom"][0]["emoji"],asset.key);
    assert!(!catalog.to_string().contains("base64"));
    assert!(reactions::set_user(&mut conn,room.id,post.seq,&asset.key,true).unwrap().1);
    assert!(reactions::set_user(&mut conn,room.id,post.seq,"🐝",true).is_err());
    conn.execute("INSERT INTO butler_group_reaction(operation_id,message_id,actor_key,name,emoji,active,revision,reacted_at)
        SELECT 'old',id,'user','我','🐝',1,1,'now' FROM butler_chat_group_message WHERE group_id=?1 AND seq=?2",params![room.id,post.seq]).unwrap();
    assert!(reactions::set_user(&mut conn,room.id,post.seq,"🐝",false).unwrap().1);
}

#[test]
fn test_group_reaction_user_and_members_share_one_badge_and_silent_turn() {
    use crate::db::butler_group_reactions as reactions;
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲", "乙"]);
    let group = room.id;
    let post = post_user(&mut conn, group, "emoji", "看看这一版", None).unwrap();
    let turns = route(&mut conn, group, post.seq, &[members[0].id, members[1].id], 1).unwrap();
    let tail = get(&conn, group).unwrap().seq;
    let (first, changed) = reactions::set_user(&mut conn, group, post.seq, "👍", true).unwrap();
    assert!(changed);
    let (same, repeated) = reactions::set_user(&mut conn, group, post.seq, "👍", true).unwrap();
    assert!(!repeated);
    assert_eq!(same.reactions, first.reactions);
    for id in turns {
        let (turn, member, _) = run(&mut conn, id);
        let input = turn.input_message_id.unwrap();
        let actor = format!("test-assistant-{}", member.assistant_id);
        let react = |conn: &mut Connection, seq| reactions::set_member(conn, member.conversation_id,
            input, member.assistant_id, &actor, reactions::MemberRequest { emoji: "👍".into(), seq, active: None });
        assert!(react(&mut conn, Some(post.seq + 1)).is_err());
        assert!(react(&mut conn, None).unwrap().1);
        reply(&conn, member.conversation_id, "[[NO_REPLY]]");
        assert_eq!(evidence(&conn, &turn).unwrap(), Evidence::Silent);
        assert!(finish_turn(&mut conn, id, Outcome::Silent).unwrap().unwrap().reply.is_none());
        assert!(react(&mut conn, None).is_err());
    }
    assert_eq!(get(&conn, group).unwrap().seq, tail);
    assert!(!has_pending_route(&conn, group).unwrap());
    let list = reactions::details(&conn, group, post.seq).unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list.iter().filter(|d| d.mine).count(), 1);
    assert!(list.iter().all(|d| !d.reacted_at.is_empty()));
    let page = messages_around(&conn, group, post.seq, 8).unwrap();
    assert_eq!(page.last().unwrap().reactions.as_ref().unwrap().items[0].count, 3);
    let (removed, _) = reactions::set_user(&mut conn, group, post.seq, "👍", false).unwrap();
    assert_eq!(removed.reactions.items[0].count, 2);
    assert!(!removed.reactions.items[0].mine);
    let (heart, _) = reactions::set_user(&mut conn, group, post.seq, "❤", true).unwrap();
    assert_eq!(heart.reactions.items[1].emoji, "❤️");
    assert!(reactions::set_user(&mut conn, group, post.seq, "两个👍", true).is_err());
    assert!(reactions::set_user(&mut conn, group, 1, "👍", true).is_err());
    conn.execute("DELETE FROM butler_chat_group_message WHERE group_id=?1 AND seq=?2",params![group,post.seq]).unwrap();
    assert_eq!(conn.query_row("SELECT count(*) FROM butler_group_reaction", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
}

fn reply(conn: &Connection, conversation: i64, body: &str) -> i64 {
    conn.execute("INSERT INTO message(conversation_id,message_type,content,finish_time) VALUES(?1,'response',?2,CURRENT_TIMESTAMP)",
        params![conversation, body]).unwrap();
    conn.last_insert_rowid()
}

fn run(conn: &mut Connection, id: i64) -> (Turn, Member, String) {
    match start_turn(conn, id).unwrap() {
        Start::Run { turn, member, input, .. } => {
            write_turn_input(conn, turn.id, member.conversation_id, &input, None, None, &mut []).unwrap();
            (super::turn(conn, turn.id).unwrap(), member, input)
        }
        Start::Skipped => panic!("turn {id} unexpectedly skipped"),
        Start::Review(_) => panic!("turn {id} still requires relay review"),
    }
}

#[test]
fn group_reading_opens_at_the_first_missing_receipt_and_pages_by_position() {
    let mut conn = setup();
    let (g, members) = group_with(&mut conn, &["甲"]);
    let post = |sender, body| append(&conn, g.id, sender, "message", body, None, None, false).unwrap().seq;
    post(Sender::User, "开场");
    assert_eq!(first_unread_reply(&conn, g.id).unwrap(), None);
    let first = post(Sender::Member(&members[0]), "第一条");
    let second = post(Sender::Member(&members[0]), "第二条");
    let third = post(Sender::Member(&members[0]), "第三条");
    let seen = |seq| conn.execute("INSERT INTO butler_read_group_reply(message_id)
        SELECT id FROM butler_chat_group_message WHERE group_id=?1 AND seq=?2", params![g.id,seq]).unwrap();
    seen(third);
    assert_eq!(first_unread_reply(&conn, g.id).unwrap(), Some(first));
    assert_eq!(messages_around(&conn, g.id, second, 3).unwrap().iter().map(|m| m.seq).collect::<Vec<_>>(), vec![first,second,third]);
    seen(first);
    assert_eq!(first_unread_reply(&conn, g.id).unwrap(), Some(second));
    seen(second);
    assert_eq!(first_unread_reply(&conn, g.id).unwrap(), None);
}

#[test]
fn test_group_create_gives_each_member_a_private_hidden_conversation() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    assert_eq!(members.len(), 2);
    let kinds: Vec<(String, i64, i64)> = collect(&conn, "SELECT conversation_kind,is_hidden_from_normal_chat_list,coalesce(parent_butler_conversation_id,0) FROM conversation ORDER BY id",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(kinds[0], (GROUP_KIND.to_string(), 1, 0));
    assert!(kinds[1..].iter().all(|(kind, hidden, parent)| kind == MEMBER_KIND && *hidden == 1 && *parent == group.id));
    let opening = last_message(&conn, group.id).unwrap().unwrap();
    assert_eq!(opening.kind, "notice");
    assert_eq!(opening.body, "你邀请 张三、李四 加入了群聊");
    // 成员只从加入后的消息开始接收
    assert!(members.iter().all(|m| m.joined_after == 0 && m.delivered_through == 0));
}

#[test]
fn test_group_rename_targets_id_and_preserves_members_history_context_and_memory() {
    let mut conn = setup();
    let (group,members_before) = group_with(&mut conn,&["张三","李四"]);
    let (other,_) = group_with(&mut conn,&["张三","李四"]);
    let message = post_user(&mut conn,group.id,"before-rename","保留历史",None).unwrap();
    reply(&conn,members_before[0].conversation_id,"保留成员上下文");
    crate::db::butler_memory::schema(&conn).unwrap();
    conn.execute("INSERT INTO butler_memory(content,scope_type,scope_id,created_at,updated_at) VALUES('群记忆','group',?1,1,1)",[group.id]).unwrap();
    rename(&mut conn,group.id,"新名称").unwrap();
    assert_eq!(get(&conn,group.id).unwrap().name,"新名称");
    assert_eq!(get(&conn,other.id).unwrap().name,"产品讨论");
    let visible_name:String = conn.query_row("SELECT name FROM conversation WHERE id=?1",[group.id],|r|r.get(0)).unwrap();
    assert_eq!(visible_name,"新名称");
    assert_eq!(serde_json::to_value(members(&conn,group.id).unwrap()).unwrap(),serde_json::to_value(members_before.clone()).unwrap());
    assert_eq!(super::message(&conn,group.id,message.seq).unwrap().body,"保留历史");
    assert_eq!(conn.query_row("SELECT content FROM message WHERE conversation_id=?1",[members_before[0].conversation_id],|r|r.get::<_,String>(0)).unwrap(),"保留成员上下文");
    assert_eq!(conn.query_row("SELECT content FROM butler_memory WHERE scope_id=?1",[group.id],|r|r.get::<_,String>(0)).unwrap(),"群记忆");
    assert!(rename(&mut conn,group.id,"  ").is_err());
    assert!(rename(&mut conn,group.id,&"字".repeat(MAX_NAME_CHARS+1)).is_err());
    assert!(rename(&mut conn,99999,"不存在").is_err());
    assert_eq!(get(&conn,group.id).unwrap().name,"新名称");
}

#[test]
fn test_group_reset_preserves_searchable_history_and_starts_fresh() {
    let mut conn = setup();
    let (group, roster) = group_with(&mut conn, &["甲", "乙", "丙"]);
    let (other, other_roster) = group_with(&mut conn, &["甲"]);
    let q = post_user(&mut conn, group.id, "old", "@甲 旧问题", None).unwrap();
    let t = route(&mut conn, group.id, q.seq, &[roster[0].id], 1).unwrap()[0];
    run(&mut conn, t);
    reply(&conn, roster[0].conversation_id, "旧答复");
    let published = finish_turn(&mut conn, t, Outcome::Reply("旧答复".into())).unwrap().unwrap().reply.unwrap();
    let followup = post_user(&mut conn, group.id, "follow", "@甲 继续", None).unwrap();
    let running = route(&mut conn, group.id, followup.seq, &[roster[0].id], 1).unwrap()[0];
    run(&mut conn, running);
    post_user(&mut conn, group.id, "pending", "待调度", None).unwrap();
    remove_member(&mut conn, group.id, roster[2].id, "移出了丙").unwrap();
    let expected = [roster[0].conversation_id, roster[1].conversation_id];
    let stopped = reset_context(&mut conn, group.id, &expected).unwrap();
    assert_eq!(stopped.iter().map(|t| t.id).collect::<Vec<_>>(), [running]);
    assert!(!has_pending_route(&conn, group.id).unwrap());
    assert!(finish_turn(&mut conn, running, Outcome::Reply("迟到的回复".into())).unwrap().is_none());
    assert!(reset_context(&mut conn, group.id, &expected).is_err());
    assert_eq!(message(&conn, group.id, published.seq).unwrap(), published);
    assert_eq!(active_members(&conn, other.id).unwrap()[0].conversation_id, other_roster[0].conversation_id);
    let current = active_members(&conn, group.id).unwrap();
    assert_eq!(current.len(), 2);
    for (new, old) in current.iter().zip(&roster) {
        assert_eq!(new.assistant_id, old.assistant_id);
        assert_ne!(new.conversation_id, old.conversation_id);
        let history = read_history(&conn, new.conversation_id, serde_json::from_value(serde_json::json!({"query":"旧答复"})).unwrap()).unwrap();
        assert_eq!(history["messages"][0]["seq"], published.seq);
    }
    conn.execute_batch("CREATE TABLE butler_main_state(butler_conversation_id INTEGER);").unwrap();
    let hits = crate::db::butler_history::ui_search(&conn, &Default::default(), "旧", 10, 0).unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0]["conversation_id"], group.id);
    assert_eq!(hits[0]["conversation_kind"], GROUP_KIND);
    assert_eq!(hits[0]["message_id"], published.seq);
    assert_eq!(hits[0]["speaker"], "甲");
    assert_eq!(hits[1]["message_id"], q.seq);
    let new = post_user(&mut conn, group.id, "new", "@甲 新问题", None).unwrap();
    let next = route(&mut conn, group.id, new.seq, &[current[0].id], 1).unwrap()[0];
    let (_, _, input) = run(&mut conn, next);
    assert!(input.contains("新问题") && !input.contains("旧问题") && !input.contains("旧答复"));
}

#[test]
fn test_group_reset_rolls_back_if_a_member_cannot_be_recreated() {
    let mut conn = setup();
    let (group, roster) = group_with(&mut conn, &["甲", "乙"]);
    let old = member_conversations(&conn, group.id).unwrap();
    let old_reply = reply(&conn, roster[0].conversation_id, "原始执行记录");
    conn.execute_batch("CREATE TRIGGER fail_replacement BEFORE INSERT ON butler_chat_group_member
        WHEN NEW.name='乙' BEGIN SELECT RAISE(ABORT, '模拟新会话写入失败'); END;").unwrap();
    let error = reset_context(&mut conn, group.id, &old).unwrap_err();
    assert!(error.to_string().contains("模拟新会话写入失败"));
    assert_eq!(member_conversations(&conn, group.id).unwrap(), old);
    assert_eq!(last_message(&conn, group.id).unwrap().unwrap().seq, group.seq);
    assert_eq!(conn.query_row("SELECT content FROM message WHERE id=?1", [old_reply], |r| r.get::<_, String>(0)).unwrap(), "原始执行记录");
}

#[test]
fn test_group_post_user_is_idempotent_and_waits_for_routing() {
    let mut conn = setup();
    let (group, _) = group_with(&mut conn, &["张三", "李四"]);
    let first = post_user(&mut conn, group.id, "k1", "  大家好  ", None).unwrap();
    let again = post_user(&mut conn, group.id, "k1", "大家好", None).unwrap();
    assert_eq!(first, again);
    assert_eq!(first.body, "大家好");
    assert_eq!(first.request_key.as_deref(), Some("k1"));
    assert_eq!(message(&conn, group.id, first.seq).unwrap().request_key, first.request_key);
    assert!(first.from_user());
    assert!(post_user(&mut conn, group.id, "k1", "别的内容", None).is_err());
    assert_eq!(pending_routes(&conn).unwrap().iter().map(|m| m.seq).collect::<Vec<_>>(), vec![first.seq]);
}

#[test]
fn test_group_multiple_responders_reply_concurrently_and_catch_up_later() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let question = post_user(&mut conn, group.id, "q", "@所有人 这个方案可行吗？", None).unwrap();
    let turns = route(&mut conn, group.id, question.seq, &[members[0].id, members[1].id], 1).unwrap();
    assert!(pending_routes(&conn).unwrap().is_empty());
    // 两位成员同时开始，各自只看到用户的问题
    assert_eq!(runnable_turns(&conn).unwrap().iter().map(|t| t.id).collect::<Vec<_>>(), turns);
    let Start::Run { turn: first, member: zhang, input, peers, .. } = start_turn(&mut conn, turns[0]).unwrap() else { panic!() };
    assert_eq!(peers, vec!["李四".to_string()]);
    write_turn_input(&mut conn, first.id, zhang.conversation_id, &input, None, None, &mut []).unwrap();
    let first = super::turn(&conn, first.id).unwrap();
    let (second, _, second_input) = run(&mut conn, turns[1]);
    assert_eq!(input, "群聊「产品讨论」的新消息：\n\n〔系统〕用户邀请 张三、李四 加入了群聊\n\n用户：@所有人 这个方案可行吗？");
    assert_eq!(second_input, input);
    let source = reply(&conn, zhang.conversation_id, "我看看。可行，但要先压测。");
    conn.execute("UPDATE message SET metadata_json=?1 WHERE id=?2", params![r#"{"agent_final":{"start":4}}"#, source]).unwrap();
    assert_eq!(evidence(&conn, &first).unwrap(), Evidence::Answer("可行，但要先压测。".into()));
    let published = finish_turn(&mut conn, first.id, Outcome::Reply("可行，但要先压测。".into())).unwrap().unwrap().reply.unwrap();
    // 群里的发言指回成员执行会话中的那条最终回复（界面用它显示消息信息、预览代码）
    let source: i64 = conn.query_row("SELECT max(id) FROM message WHERE conversation_id=?1 AND message_type='response'",
        [zhang.conversation_id], |r| r.get(0)).unwrap();
    assert_eq!((published.source_conversation_id, published.source_message_id), (Some(zhang.conversation_id), Some(source)));
    let timeline = interaction_turns(&conn, group.id).unwrap();
    assert!(timeline.iter().any(|t| t.reply_seq == Some(published.seq) && t.trigger_seq == question.seq && t.input_id == first.input_message_id.unwrap()));
    conn.execute("UPDATE butler_chat_group_message SET body=(SELECT content FROM message WHERE id=?1) WHERE group_id=?2 AND seq=?3",
        params![source, group.id, published.seq]).unwrap();
    assert_eq!(messages(&conn, group.id, None, 20).unwrap().last().unwrap().body, "可行，但要先压测。");
    conn.execute("UPDATE butler_chat_group_message SET body=?1 WHERE group_id=?2 AND seq=?3",
        params![published.body, group.id, published.seq]).unwrap();
    let finished = finish_turn(&mut conn, second.id, Outcome::Reply("我担心成本。".into())).unwrap().unwrap();
    assert!(finished.relayed.is_empty(), "一轮回复不会自动续聊");
    // 下次轮到张三时补上李四的回复；张三自己的发言不会送回给他
    let next = post_user(&mut conn, group.id, "q2", "@张三 压测要多久？", None).unwrap();
    let again = route(&mut conn, group.id, next.seq, &[zhang.id], 1).unwrap();
    let (_, _, follow_up) = run(&mut conn, again[0]);
    assert_eq!(follow_up, "群聊「产品讨论」的新消息：\n\n李四：我担心成本。\n\n用户：@张三 压测要多久？");
}

/// 同时开始一轮里的所有回复，再逐个结束；返回之后排队的回复（即下一轮）。
fn finish_round(conn: &mut Connection, turns: &[i64], replies: &[Option<&str>]) -> Vec<i64> {
    let mut running = Vec::new();
    for (id, reply) in turns.iter().zip(replies) {
        if let Start::Run { turn, member, input, .. } = start_turn(conn, *id).unwrap() {
            write_turn_input(conn, turn.id, member.conversation_id, &input, None, None, &mut []).unwrap();
            running.push((turn.id, *reply));
        }
    }
    for (id, reply) in running {
        let outcome = match reply { Some(body) => Outcome::Reply(body.to_string()), None => Outcome::Silent };
        finish_turn(conn, id, outcome).unwrap().unwrap();
    }
    collect(conn, "SELECT id FROM butler_chat_group_turn WHERE state='queued' ORDER BY id", [], |r| r.get(0)).unwrap()
}

#[test]
fn test_group_discussion_continues_rounds_until_quiet() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四", "王五"]);
    let question = post_user(&mut conn, group.id, "q", "你们讨论下用哪个数据库", None).unwrap();
    let ids = members.iter().map(|m| m.id).collect::<Vec<_>>();
    let round1 = route(&mut conn, group.id, question.seq, &ids, 3).unwrap();
    let round2 = finish_round(&mut conn, &round1, &[Some("PostgreSQL"), Some("SQLite 就够"), Some("看数据量")]);
    assert_eq!(round2.len(), 3, "所有人说完后进入第二轮");
    let second = super::turn(&conn, round2[0]).unwrap();
    assert_eq!((second.round, second.rounds), (2, 3));
    let Start::Run { input, .. } = start_turn(&mut conn, round2[0]).unwrap() else { panic!() };
    assert!(input.contains("李四：SQLite 就够") && input.contains("王五：看数据量") && !input.contains("张三：PostgreSQL"), "{input}");
    conn.execute("UPDATE butler_chat_group_turn SET state='queued' WHERE id=?1", [round2[0]]).unwrap();
    // 第二轮只有一人还有话说，仍进入第三轮
    let round3 = finish_round(&mut conn, &round2, &[None, Some("那就 SQLite"), None]);
    assert_eq!(round3.len(), 3);
    // 达到计划轮数后结束
    assert!(finish_round(&mut conn, &round3, &[Some("同意"), None, None]).is_empty());
}

#[test]
fn test_group_discussion_ends_when_everyone_passes_or_user_interjects() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let ids = members.iter().map(|m| m.id).collect::<Vec<_>>();
    let first = post_user(&mut conn, group.id, "a", "讨论下发布时间", None).unwrap();
    let round1 = route(&mut conn, group.id, first.seq, &ids, 4).unwrap();
    let round2 = finish_round(&mut conn, &round1, &[Some("周五"), Some("周一")]);
    assert!(finish_round(&mut conn, &round2, &[None, None]).is_empty(), "一轮里都没有新内容就结束");

    let second = post_user(&mut conn, group.id, "b", "再讨论下版本号", None).unwrap();
    let round1 = route(&mut conn, group.id, second.seq, &ids, 4).unwrap();
    let runs = round1.iter().map(|id| run(&mut conn, *id).0).collect::<Vec<_>>();
    post_user(&mut conn, group.id, "c", "先不讨论了", None).unwrap();
    for turn in runs {
        assert!(finish_turn(&mut conn, turn.id, Outcome::Reply("1.0".into())).unwrap().unwrap().relayed.is_empty(), "用户插话后不再续轮");
    }
    // 只有一位成员时没有讨论
    let single = post_user(&mut conn, group.id, "d", "@张三 你讨论下", None).unwrap();
    let only = route(&mut conn, group.id, single.seq, &[ids[0]], 3).unwrap();
    assert_eq!(super::turn(&conn, only[0]).unwrap().rounds, 1);
}

#[test]
fn test_group_turn_input_is_written_only_while_running_and_advances_cursor() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let question = post_user(&mut conn, group.id, "q", "你好", None).unwrap();
    let turns = route(&mut conn, group.id, question.seq, &[members[0].id], 1).unwrap();
    let Start::Run { turn: started, member, input, .. } = start_turn(&mut conn, turns[0]).unwrap() else { panic!() };
    // 用户在写入前停止：成员不会收到消息，读取位置也不前进
    stop(&mut conn, group.id).unwrap();
    assert!(write_turn_input(&mut conn, started.id, member.conversation_id, &input, None, None, &mut []).is_err());
    assert_eq!(super::member(&conn, member.id).unwrap().delivered_through, 0);
    let stopped = last_message(&conn, group.id).unwrap().unwrap();
    assert_eq!(stopped.body, "你停止了当前的回复");
}

#[test]
fn test_group_turn_for_already_delivered_trigger_is_skipped() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let first = post_user(&mut conn, group.id, "a", "第一条", None).unwrap();
    let second = post_user(&mut conn, group.id, "b", "第二条", None).unwrap();
    let t1 = route(&mut conn, group.id, first.seq, &[members[0].id], 1).unwrap();
    let t2 = route(&mut conn, group.id, second.seq, &[members[0].id], 1).unwrap();
    let (turn1, zhang, input) = run(&mut conn, t1[0]);
    assert!(input.contains("用户：第一条\n\n用户：第二条"));
    finish_turn(&mut conn, turn1.id, Outcome::Reply("两条都看到了".into())).unwrap();
    reply(&conn, zhang.conversation_id, "两条都看到了");
    assert!(matches!(start_turn(&mut conn, t2[0]).unwrap(), Start::Skipped));
    assert_eq!(super::turn(&conn, t2[0]).unwrap().state, "skipped");
}

const INTERJECTION_GUIDANCE: &str = "如果与当前工作有关，请据此调整后续操作；如果无关，请继续当前工作，无需专门回复这条消息。";

#[test]
fn test_group_interjection_reaches_each_running_member_once_and_waiters_read_at_start() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲", "乙", "丙"]);
    let first = post_user(&mut conn, room.id, "first", "核对文件", None).unwrap();
    let ids = route(&mut conn, room.id, first.seq, &members.iter().map(|m| m.id).collect::<Vec<_>>(), 1).unwrap();
    let (a, _, _) = run(&mut conn, ids[0]);
    let (b, _, _) = run(&mut conn, ids[1]);
    let one = post_user(&mut conn, room.id, "one", "@甲 改看 B", None).unwrap();
    let two = post_user(&mut conn, room.id, "two", "保留原件", Some(first.seq)).unwrap();
    let duplicate = route(&mut conn, room.id, one.seq, &[members[0].id], 1).unwrap()[0];
    for (t, m) in [(&a, &members[0]), (&b, &members[1])] {
        let input = t.input_message_id;
        assert!(interjection::tool_displaced(&conn, m.conversation_id, input).unwrap());
        assert!(!interjection::after_tools(&mut conn, m.conversation_id, input).unwrap());
        assert!(!interjection::after_tools(&mut conn, m.conversation_id, input).unwrap());
        let (count, text): (i64, String) = conn.query_row("SELECT count(*),content FROM message
            WHERE conversation_id=?1 AND json_extract(metadata_json,'$.origin')='butler_group_interjection'",
            [m.conversation_id], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(count, 1);
        assert!(text.contains(INTERJECTION_GUIDANCE) && text.contains("核对文件"));
        assert!(text.find("@甲 改看 B").unwrap() < text.find("保留原件").unwrap());
        assert_eq!(turn(&conn,t.id).unwrap().input_through, Some(two.seq));
        finish_turn(&mut conn,t.id,Outcome::Reply("核对完毕".into())).unwrap();
    }
    assert!(matches!(start_turn(&mut conn, duplicate).unwrap(), Start::Skipped));
    let (_, _, text) = run(&mut conn, ids[2]);
    assert!(text.contains("保留原件") && !text.contains(INTERJECTION_GUIDANCE));
}

#[test]
fn test_group_interjection_before_publish_preserves_files_and_precedes_routed_reply() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let first = post_user(&mut conn, room.id, "first", "看旧图", None).unwrap();
    let original = route(&mut conn, room.id, first.seq, &[members[0].id], 1).unwrap()[0];
    let (t, member, _) = run(&mut conn, original);
    conn.execute("INSERT INTO message_attachment(id,message_id,attachment_type,attachment_url) VALUES(9,-1,1,'new.png')", []).unwrap();
    let post = post_user_files(&mut conn, room.id, "file", "看这张", None, &[9]).unwrap();
    let routed = route(&mut conn, room.id, post.seq, &[member.id], 1).unwrap()[0];
    assert!(interjection::live_text(&conn,&t,post.seq).unwrap().is_none());
    let old = finish_turn(&mut conn, original, Outcome::Reply("旧图结论".into())).unwrap().unwrap();
    assert!(old.reply.is_none());
    let next = runnable_turns(&conn).unwrap();
    assert_eq!(next.len(), 1);
    assert_ne!(next[0].id, routed);
    let Start::Run { input, attachment_ids, turn: next, .. } = start_turn(&mut conn,next[0].id).unwrap() else { panic!() };
    assert!(input.contains("用户插话：看这张"));
    assert_eq!(attachment_ids, [9]);
    write_turn_input(&mut conn,next.id,member.conversation_id,&input,None,None,&mut []).unwrap();
    assert!(interjection::after_tools(&mut conn,member.conversation_id,t.input_message_id).unwrap());
    finish_turn(&mut conn,next.id,Outcome::Reply("新图结论".into())).unwrap();
    assert!(matches!(start_turn(&mut conn,routed).unwrap(),Start::Skipped));
}

#[test]
fn test_group_interjection_native_ack_preserves_later_post_and_stop_cancels_handoff() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let first = post_user(&mut conn,room.id,"a","开始",None).unwrap();
    let id = route(&mut conn,room.id,first.seq,&[members[0].id],1).unwrap()[0];
    let (t,m,_) = run(&mut conn,id);
    let one = post_user(&mut conn,room.id,"b","第一句",None).unwrap();
    let text = interjection::live_text(&conn,&t,one.seq).unwrap().unwrap();
    let two = post_user(&mut conn,room.id,"c","第二句",None).unwrap();
    interjection::record_live_text(&mut conn,&t,one.seq,&text).unwrap();
    assert_eq!(interjection::pending(&conn,id).unwrap(),Some(two.seq));
    assert_eq!(crate::db::group_apps::confirm_input(&conn,t.id).unwrap(),0);
    assert_eq!(crate::db::group_apps::receipts(&conn,room.id,one.seq).unwrap()[0]["confirmed"],false);
    let response = reply(&conn,m.conversation_id,"工具完成");
    crate::db::group_apps::confirm_input(&conn,t.id).unwrap();
    assert_eq!(crate::db::group_apps::receipt_totals(&conn,room.id,&[one.seq,two.seq]).unwrap(),
        [(one.seq,(1,1)),(two.seq,(0,1))].into_iter().collect());
    conn.execute("UPDATE message SET metadata_json=?2 WHERE id=?1",
        params![response,r#"{"agent_activities":[{"kind":"file_write","status":"executing"}]}"#]).unwrap();
    let input = t.input_message_id.unwrap();
    assert!(interjection::after_interrupt(&mut conn,id,input).unwrap());
    assert!(!interjection::after_interrupt(&mut conn,id,input).unwrap());
    let queued = runnable_turns(&conn).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].trigger_seq, two.seq);
    stop(&mut conn,room.id).unwrap();
    assert!(runnable_turns(&conn).unwrap().is_empty());
}

#[test]
fn test_group_interrupt_before_first_output_keeps_original_request_and_latest_posts() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let first = post_user(&mut conn, room.id, "a", "核对原件", None).unwrap();
    let id = route(&mut conn, room.id, first.seq, &[members[0].id], 1).unwrap()[0];
    let (t, member, _) = run(&mut conn, id);
    post_user(&mut conn, room.id, "b", "改看附件", None).unwrap();
    let last = post_user(&mut conn, room.id, "c", "只读", None).unwrap();
    assert!(interjection::after_interrupt(&mut conn, id, t.input_message_id.unwrap()).unwrap());
    assert!(super::member(&conn, member.id).unwrap().delivered_through < first.seq);
    let next = runnable_turns(&conn).unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].trigger_seq, last.seq);
    let (continued, same_member, text) = run(&mut conn, next[0].id);
    assert_eq!(same_member.conversation_id, member.conversation_id);
    assert!(text.contains("核对原件") && text.find("改看附件").unwrap() < text.find("只读").unwrap());
    assert!(!text.contains("用户插话：核对原件"));
    assert_eq!(text.matches(INTERJECTION_GUIDANCE).count(), 2);
    post_user(&mut conn, room.id, "d", "停一下", None).unwrap();
    stop(&mut conn, room.id).unwrap();
    assert!(!interjection::after_interrupt(&mut conn, continued.id, continued.input_message_id.unwrap()).unwrap());
    assert!(runnable_turns(&conn).unwrap().is_empty());
}

#[test]
fn test_group_interjection_failed_continuation_keeps_unconfirmed_post_available() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let initial = post_user(&mut conn, room.id, "start", "开始", None).unwrap();
    let id = route(&mut conn, room.id, initial.seq, &[members[0].id], 1).unwrap()[0];
    let (t, member, _) = run(&mut conn, id);
    let source = reply(&conn, member.conversation_id, "工具执行结果");
    let extra = post_user(&mut conn, room.id, "extra", "改用 B", None).unwrap();
    let next = route(&mut conn, room.id, extra.seq, &[member.id], 1).unwrap()[0];
    assert!(!interjection::after_tools(&mut conn, member.conversation_id, Some(source)).unwrap());
    finish_turn(&mut conn, t.id, Outcome::Failed("模型请求失败".into())).unwrap();
    assert_eq!(super::member(&conn,member.id).unwrap().delivered_through, initial.seq);
    assert!(run(&mut conn,next).2.contains("改用 B"));
}

#[test]
fn test_group_member_mentions_review_each_tenth_relay_and_only_pause_confirmed_branch() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四", "王五"]);
    let question = post_user(&mut conn, group.id, "q", "开始", None).unwrap();
    let mut current = route(&mut conn, group.id, question.seq, &[members[0].id], 1).unwrap()[0];
    for depth in 0..=30 {
        if depth == 17 {
            let separate = post_user(&mut conn, group.id, "other", "@王五 单独核对", None).unwrap();
            let separate_turn = route(&mut conn, group.id, separate.seq, &[members[2].id], 1).unwrap()[0];
            run(&mut conn, separate_turn);
            finish_turn(&mut conn, separate_turn, Outcome::Reply("另一项任务完成".into())).unwrap();
        }
        let (turn, member, _) = run(&mut conn, current);
        assert_eq!(turn.depth, depth);
        let other = if member.name == "张三" { "李四" } else { "张三" };
        let mut body = format!("@{other} 处理版本 {depth}");
        if depth == 10 { body.push_str(" @王五 核对交付"); }
        let finished = finish_turn(&mut conn, turn.id, Outcome::Reply(body)).unwrap().unwrap();
        current = finished.relayed[0];
        if depth == 10 {
            let sibling = finished.relayed[1];
            let Start::Review(review) = start_turn(&mut conn, sibling).unwrap() else { panic!("missing sibling review") };
            assert_eq!(review.target, "王五");
            finish_relay_review(&mut conn, sibling, Ok(Some(RelayPause::Loop("重复请求核对同一版本".into())))).unwrap();
            assert!(matches!(start_turn(&mut conn, sibling).unwrap(), Start::Skipped));
            let notice = last_message(&conn, group.id).unwrap().unwrap();
            assert!(notice.body.contains("王五") && notice.body.contains("重复请求核对同一版本"));
        }
        if depth > 0 && depth % 10 == 0 {
            let Start::Review(review) = start_turn(&mut conn, current).unwrap() else { panic!("missing review after {depth}") };
            assert_eq!(review.target, other);
            assert_eq!(review.origin.seq, question.seq);
            assert_eq!(review.history.len(), 10);
            assert!(review.history.iter().all(|message| message.body.contains("处理版本")));
            assert_eq!(review.history.first().unwrap().body, format!("@张三 处理版本 {}", depth - 9));
            assert_eq!(review.history.last().unwrap().seq, finished.reply.unwrap().seq);
            if depth == 30 {
                stop(&mut conn, group.id).unwrap();
                finish_relay_review(&mut conn, current, Ok(None)).unwrap();
                assert_eq!(super::turn(&conn, current).unwrap().state, "cancelled");
            } else {
                let verdict = if depth == 20 { Err("调度模型请求超时".into()) } else { Ok(None) };
                finish_relay_review(&mut conn, current, verdict).unwrap();
                if depth == 20 {
                    assert!(last_message(&conn, group.id).unwrap().unwrap().body.contains("调度模型请求超时"));
                }
                // 重复回执不能推翻已经生效的结果。
                finish_relay_review(&mut conn, current, Ok(Some(RelayPause::Loop("迟到的结论".into())))).unwrap();
            }
        }
    }
}

#[test]
fn test_group_failure_is_reported_in_chat_with_reason() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let question = post_user(&mut conn, group.id, "q", "你好", None).unwrap();
    let turns = route(&mut conn, group.id, question.seq, &[members[1].id], 1).unwrap();
    let (turn, member, _) = run(&mut conn, turns[0]);
    conn.execute("INSERT INTO message(conversation_id,message_type,content,finish_time) VALUES(?1,'error','401 invalid api key',CURRENT_TIMESTAMP)",
        [member.conversation_id]).unwrap();
    let Evidence::Failed(reason) = evidence(&conn, &turn).unwrap() else { panic!("expected failure") };
    assert!(reason.contains("401 invalid api key"));
    finish_turn(&mut conn, turn.id, Outcome::Failed(reason)).unwrap();
    let error = last_message(&conn, group.id).unwrap().unwrap();
    assert_eq!(error.kind, "error");
    assert!(error.body.starts_with("李四 没能回复：401 invalid api key"));
}

#[test]
fn test_group_failed_inputs_return_as_background_and_explicit_quote_is_complete() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["策划", "制作人"]);
    let planner = &members[0];
    let body = format!("{}\n\n    保留缩进\n讨论后请把结论汇报给我", "长消息".repeat(100));
    let question = post_user(&mut conn, room.id, "first", &body, None).unwrap();
    let first = route(&mut conn, room.id, question.seq, &[planner.id], 1).unwrap()[0];
    let (first, _, _) = run(&mut conn, first);
    // 启动失败留下空回复占位和错误行，二者都不足以确认送达。
    reply(&conn, planner.conversation_id, "");
    conn.execute("INSERT INTO message(conversation_id,message_type,content) VALUES(?1,'error','初始化失败')", [planner.conversation_id]).unwrap();
    finish_turn(&mut conn, first.id, Outcome::Failed("初始化失败".into())).unwrap();
    let opinion = append(&conn, room.id, Sender::Member(&members[1]), "message", "优先定里程碑", None, None, false).unwrap();
    let retry = post_user(&mut conn, room.id, "again", "在线吗", None).unwrap();
    let second = route(&mut conn, room.id, retry.seq, &[planner.id], 1).unwrap()[0];
    let (second, _, input) = run(&mut conn, second);
    assert!(input.contains(&format!("〔此前群聊背景，不重新执行旧请求〕用户：{body}")));
    assert!(input.contains(&opinion.body));
    finish_turn(&mut conn, second.id, Outcome::Silent).unwrap();
    assert_eq!(member(&conn, planner.id).unwrap().delivered_through, retry.seq);
    let quoted = post_user(&mut conn, room.id, "quote", "你看看这个", Some(question.seq)).unwrap();
    let third = route(&mut conn, room.id, quoted.seq, &[planner.id], 1).unwrap()[0];
    let (_, _, input) = run(&mut conn, third);
    assert!(input.contains(&format!("用户（回复 用户：「{body}」）：你看看这个")));
    assert!(!input.contains(&opinion.body));
}

#[test]
fn test_group_failed_after_tool_output_confirms_delivery() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["策划"]);
    let request = post_user(&mut conn, room.id, "run", "核对一下", None).unwrap();
    let id = route(&mut conn, room.id, request.seq, &[members[0].id], 1).unwrap()[0];
    let (t, m, _) = run(&mut conn, id);
    conn.execute("INSERT INTO message(conversation_id,message_type,content) VALUES(?1,'tool_result','查到结果')", [m.conversation_id]).unwrap();
    finish_turn(&mut conn, t.id, Outcome::Failed("生成最终答复失败".into())).unwrap();
    assert_eq!(member(&conn, m.id).unwrap().delivered_through, request.seq);
}

#[test]
fn test_group_stopped_turn_uses_only_its_own_output_to_confirm_receipt() {
    for received in [true, false] {
        let mut conn = setup();
        let (room, members) = group_with(&mut conn, &["策划"]);
        let old = post_user(&mut conn, room.id, "work", "旧任务", None).unwrap();
        let id = route(&mut conn, room.id, old.seq, &[members[0].id], 1).unwrap()[0];
        let (_, member, _) = run(&mut conn, id);
        stop(&mut conn, room.id).unwrap();
        if received { reply(&conn, member.conversation_id, "停止后保存的部分输出"); }
        let new = post_user(&mut conn, room.id, "chat", "这次只聊天", None).unwrap();
        let next = route(&mut conn, room.id, new.seq, &[member.id], 1).unwrap()[0];
        let (_, _, input) = run(&mut conn, next);
        assert!(input.contains("这次只聊天"));
        assert_eq!(input.contains("〔此前群聊背景，不重新执行旧请求〕用户：旧任务"), !received);
        assert!(!input.contains("停止后保存的部分输出"));
    }
}

#[test]
fn test_group_history_limits_search_and_paging_to_visible_statements() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    post_user(&mut conn, room.id, "old", "入群前 Keyword", None).unwrap();
    let m = add_members(&mut conn, room.id, &[(23,"乙".into())]).unwrap().remove(0);
    let first = post_user(&mut conn, room.id, "one", "Keyword 第一条", None).unwrap();
    post_notice(&mut conn, room.id, "error", "Keyword 内部报错").unwrap();
    let second = append(&conn, room.id, Sender::Member(&members[0]), "message", "keyword 第二条", Some(first.seq), None, false).unwrap();
    let (other, _) = group_with(&mut conn, &["丙"]);
    post_user(&mut conn, other.id, "else", "Keyword 其他群", None).unwrap();
    let search = |conn: &Connection, cid, query: Option<&str>, before_seq, limit| read_history(conn, cid, HistoryRequest {
        query:query.map(str::to_owned), before_seq, limit:Some(limit), seq:None
    });
    let page = search(&conn,m.conversation_id,None,None,1).unwrap();
    assert_eq!(page["messages"][0]["seq"], second.seq);
    assert_eq!(page["messages"][0]["reply_to"], first.seq);
    assert_eq!(page["next_before_seq"], second.seq);
    let older = search(&conn,m.conversation_id,Some("kEyWoRd"),Some(second.seq),5).unwrap();
    assert_eq!(older["messages"].as_array().unwrap().len(), 1);
    assert_eq!(older["messages"][0]["body"], first.body);
    assert!(older["next_before_seq"].is_null());
    assert!(search(&conn,room.id,None,None,5).is_err());
    remove_member(&mut conn,room.id,m.id,"乙被移出").unwrap();
    assert!(search(&conn,m.conversation_id,None,None,5).is_err());
}

#[test]
fn test_group_evidence_waits_for_tool_calls_and_respects_silence() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let question = post_user(&mut conn, group.id, "q", "查一下", None).unwrap();
    let turns = route(&mut conn, group.id, question.seq, &[members[0].id], 1).unwrap();
    let (turn, member, _) = run(&mut conn, turns[0]);
    assert_eq!(evidence(&conn, &turn).unwrap(), Evidence::Pending);
    let call = reply(&conn, member.conversation_id, "我先查资料");
    conn.execute("UPDATE message SET tool_calls_json='[{\"id\":\"c1\"}]' WHERE id=?1", [call]).unwrap();
    assert_eq!(evidence(&conn, &turn).unwrap(), Evidence::Pending);
    reply(&conn, member.conversation_id, "[[NO_REPLY]]");
    assert_eq!(evidence(&conn, &turn).unwrap(), Evidence::Silent);
}

#[test]
fn test_group_removed_member_stops_receiving_and_late_result_is_dropped() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let question = post_user(&mut conn, group.id, "q", "你好", None).unwrap();
    let turns = route(&mut conn, group.id, question.seq, &[members[0].id], 1).unwrap();
    let (turn, _, _) = run(&mut conn, turns[0]);
    let (_, running) = remove_member(&mut conn, group.id, members[0].id, "张三 已被移出群聊").unwrap();
    assert_eq!(running.iter().map(|t| t.id).collect::<Vec<_>>(), vec![turn.id]);
    assert!(finish_turn(&mut conn, turn.id, Outcome::Reply("迟到的回复".into())).unwrap().is_none());
    assert_eq!(active_members(&conn, group.id).unwrap().len(), 1);
    assert!(messages(&conn, group.id, None, 50).unwrap().iter().all(|m| m.body != "迟到的回复"));
}

#[test]
fn test_group_recover_publishes_finished_answer_and_reports_unknown() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let question = post_user(&mut conn, group.id, "q", "你好", None).unwrap();
    let turns = route(&mut conn, group.id, question.seq, &[members[0].id], 1).unwrap();
    let other = post_user(&mut conn, group.id, "q2", "@李四 在吗", None).unwrap();
    let (_, zhang, _) = run(&mut conn, turns[0]);
    reply(&conn, zhang.conversation_id, "已经答完");
    let pending = route(&mut conn, group.id, other.seq, &[members[1].id], 1).unwrap();
    run(&mut conn, pending[0]);
    assert_eq!(recover(&mut conn, &recovery_tools()).unwrap(), vec![group.id]);
    let bodies = messages(&conn, group.id, None, 50).unwrap().into_iter().map(|m| m.body).collect::<Vec<_>>();
    assert!(bodies.contains(&"已经答完".to_string()));
    assert!(bodies.iter().any(|b| b.starts_with("李四 没能回复：应用重启")));
}

#[test]
fn test_group_parse_mentions_handles_chinese_names_everyone_and_code() {
    let member = |id: i64, name: &str| Member { id, group_id: 1, assistant_id: id, name: name.into(), conversation_id: id,
        joined_after: 0, delivered_through: 0, active: true };
    let members = vec![member(1, "小明"), member(2, "小明明"), member(3, "Writer")];
    assert_eq!(parse_mentions("@小明明你看下，@小明也说说", &members), vec![2, 1]);
    assert_eq!(parse_mentions("联系 me@Writer.com 或 `@小明`", &members), Vec::<i64>::new());
    assert_eq!(parse_mentions("```\n@Writer\n```\n＠Writer 请看", &members), vec![3]);
    assert_eq!(parse_mentions("@所有人 开会", &members), vec![1, 2, 3]);
    assert!(parse_mentions("小明你好", &members).is_empty(), "不带 @ 的名字由调度判断，不算点名");
}

#[test]
fn test_group_legacy_schema_migrates_public_messages_and_drops_queue_tables() {
    let conn = setup();
    conn.execute_batch("
        INSERT INTO conversation(id,name,conversation_kind) VALUES(100,'旧群','butler_group'),(101,'甲 · 旧群','butler_group_member');
        CREATE TABLE butler_group(id INTEGER PRIMARY KEY REFERENCES conversation(id),name TEXT,goal TEXT,chief_member INTEGER,seq INTEGER,state TEXT);
        CREATE TABLE butler_group_member(id INTEGER PRIMARY KEY,group_id INTEGER REFERENCES butler_group(id),assistant_id INTEGER,name TEXT,
            conversation_id INTEGER REFERENCES conversation(id),joined_after INTEGER,delivered_through INTEGER,active INTEGER);
        CREATE TABLE butler_group_packet(id INTEGER PRIMARY KEY,member_id INTEGER REFERENCES butler_group_member(id));
        CREATE TABLE butler_group_event(group_id INTEGER REFERENCES butler_group(id),seq INTEGER,sender_member INTEGER REFERENCES butler_group_member(id),
            sender_name TEXT,kind TEXT,body TEXT,reply_to INTEGER,created_at TEXT,sender_packet INTEGER REFERENCES butler_group_packet(id),PRIMARY KEY(group_id,seq));
        CREATE TABLE butler_group_inbox(id INTEGER PRIMARY KEY,group_id INTEGER REFERENCES butler_group(id),event_seq INTEGER);
        INSERT INTO butler_group VALUES(100,'旧群','目标',1,3,'active');
        INSERT INTO butler_group_member VALUES(1,100,7,'甲',101,0,1,1);
        INSERT INTO butler_group_packet VALUES(5,1);
        INSERT INTO butler_group_event VALUES(100,1,NULL,'用户','message','你好',NULL,'2026-11-09 01:00:00',NULL),
            (100,2,1,'甲','result','我在',NULL,'2026-11-09 01:00:05',5),(100,3,NULL,'用户','notice','乙 加入协作群',NULL,'2026-11-09 01:00:06',NULL);
        INSERT INTO butler_group_inbox VALUES(1,100,1);").unwrap();
    schema(&conn).unwrap();
    for table in LEGACY_TABLES {
        assert!(!table_exists(&conn, table).unwrap(), "{table} should be dropped");
    }
    let migrated = messages(&conn, 100, None, 10).unwrap();
    assert_eq!(migrated.iter().map(|m| (m.sender_name.as_str(), m.kind.as_str(), m.from_user())).collect::<Vec<_>>(),
        vec![("我", "message", true), ("甲", "message", false), ("系统", "notice", false)]);
    let member = member(&conn, 1).unwrap();
    assert_eq!((member.conversation_id, member.delivered_through), (101, 3), "旧积压消息不回放");
    // 再次初始化是幂等的
    schema(&conn).unwrap();
    assert_eq!(list(&conn).unwrap().len(), 1);
}

#[test]
fn test_group_turn_table_from_sequential_version_gains_round_columns() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE conversation(id INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT NOT NULL,assistant_id INTEGER,
            created_time DATETIME,updated_time DATETIME,conversation_kind TEXT NOT NULL DEFAULT 'normal',
            parent_butler_conversation_id INTEGER,is_hidden_from_normal_chat_list INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE butler_chat_group_turn(id INTEGER PRIMARY KEY,group_id INTEGER NOT NULL,member_id INTEGER NOT NULL,
            trigger_seq INTEGER NOT NULL,origin_seq INTEGER NOT NULL,depth INTEGER NOT NULL DEFAULT 0,after_turn INTEGER,
            state TEXT NOT NULL DEFAULT 'queued',input_through INTEGER,input_message_id INTEGER,reply_seq INTEGER,error TEXT,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
        INSERT INTO butler_chat_group_turn(group_id,member_id,trigger_seq,origin_seq,state) VALUES(1,1,1,1,'done');").unwrap();
    schema(&conn).unwrap();
    schema(&conn).unwrap();
    let old = turn(&conn, 1).unwrap();
    assert_eq!((old.round, old.rounds), (1, 1));
}

#[test]
fn test_group_everyone_replies_concurrently_while_one_member_waits_for_the_user() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["总管家", "写作助手", "Coder"]);
    let ids = members.iter().map(|m| m.id).collect::<Vec<_>>();
    let question = post_user(&mut conn, group.id, "q", "@所有人 下周的计划怎么排", None).unwrap();
    let turns = route(&mut conn, group.id, question.seq, &ids, 1).unwrap();
    // 三位成员同时开始
    assert_eq!(runnable_turns(&conn).unwrap().len(), 3);
    let runs = turns.iter().map(|id| run(&mut conn, *id)).collect::<Vec<_>>();
    assert!(runnable_turns(&conn).unwrap().is_empty());
    // Coder 调用 ask_user_question 等用户回答：执行还没结束，只有工具调用
    let (coder_turn, coder, _) = &runs[2];
    let asking = reply(&conn, coder.conversation_id, "我需要确认一下");
    conn.execute("UPDATE message SET tool_calls_json='[{\"id\":\"ask\"}]' WHERE id=?1", [asking]).unwrap();
    assert_eq!(evidence(&conn, coder_turn).unwrap(), Evidence::Pending);
    // 其他两位先说完，互不阻塞
    for (turn, member, _) in &runs[..2] {
        reply(&conn, member.conversation_id, &format!("{} 的安排", member.name));
        finish_turn(&mut conn, turn.id, Outcome::Reply(format!("{} 的安排", member.name))).unwrap().unwrap();
    }
    assert_eq!(open_turns(&conn, group.id).unwrap().iter().map(|t| t.member_id).collect::<Vec<_>>(), vec![coder.id]);
    // 用户回答后 Coder 给出最终回复
    reply(&conn, coder.conversation_id, "按两周迭代排");
    assert_eq!(evidence(&conn, coder_turn).unwrap(), Evidence::Answer("按两周迭代排".into()));
    finish_turn(&mut conn, coder_turn.id, Outcome::Reply("按两周迭代排".into())).unwrap().unwrap();
    assert!(open_turns(&conn, group.id).unwrap().is_empty());
    let bodies = messages(&conn, group.id, None, 20).unwrap().into_iter().map(|m| m.body).collect::<Vec<_>>();
    assert!(bodies.ends_with(&["总管家 的安排".into(), "写作助手 的安排".into(), "按两周迭代排".into()]));
}

#[test]
fn test_group_discussion_round_waits_for_a_member_still_answering() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let ids = members.iter().map(|m| m.id).collect::<Vec<_>>();
    let question = post_user(&mut conn, group.id, "q", "@所有人 讨论下要不要重构", None).unwrap();
    let turns = route(&mut conn, group.id, question.seq, &ids, 3).unwrap();
    let first = run(&mut conn, turns[0]).0;
    let second = run(&mut conn, turns[1]).0;
    let early = finish_turn(&mut conn, first.id, Outcome::Reply("要重构".into())).unwrap().unwrap();
    assert!(early.relayed.is_empty(), "另一位还没说完，不进入下一轮");
    let late = finish_turn(&mut conn, second.id, Outcome::Failed("401 invalid api key".into())).unwrap().unwrap();
    assert_eq!(late.relayed.len(), 2, "失败也算这一轮结束，有人发过言就进入下一轮");
    // 停止后不再续轮，迟到的结果也不发出
    let next = late.relayed;
    let (running, _, _) = run(&mut conn, next[0]);
    stop(&mut conn, group.id).unwrap();
    assert!(finish_turn(&mut conn, running.id, Outcome::Reply("迟到".into())).unwrap().is_none());
    assert!(open_turns(&conn, group.id).unwrap().is_empty());
}

#[test]
fn test_group_member_quote_marker_becomes_reply_to_visible_message() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let (zhang, li) = (&members[0], &members[1]);
    let review = post_user(&mut conn, group.id, "q1", "明天的评审几点开始？", None).unwrap();
    let sheet = post_user(&mut conn, group.id, "q2", "另外预算表谁来做？", None).unwrap();
    let turns = route(&mut conn, group.id, sheet.seq, &[zhang.id], 1).unwrap();
    let (turn, _, _) = run(&mut conn, turns[0]);
    // 张三开始回复之后才出现的消息，他没看到，不能被他引用
    append(&conn, group.id, Sender::Member(li), "message", "评审几点开始我也想知道", None, None, false).unwrap();
    let published = finish_turn(&mut conn, turn.id, Outcome::Reply("[[QUOTE:评审几点开始]]\n下午两点。".into()))
        .unwrap().unwrap().reply.unwrap();
    assert_eq!(published.reply_to, Some(review.seq));
    assert_eq!(published.body, "下午两点。", "引用标记不出现在群消息正文里");
    // 其他成员读到的聊天记录里能看出张三回复的是哪一条
    let later = post_user(&mut conn, group.id, "q3", "@李四 看看", None).unwrap();
    let again = route(&mut conn, group.id, later.seq, &[li.id], 1).unwrap();
    let (_, _, input) = run(&mut conn, again[0]);
    assert!(input.contains("张三（回复 用户：「明天的评审几点开始？」）：下午两点。"), "{input}");
    // 对不上任何消息的引用只去掉标记，不挂到别的消息上
    let ask = post_user(&mut conn, group.id, "q4", "@张三 再确认一下", None).unwrap();
    let third = route(&mut conn, group.id, ask.seq, &[zhang.id], 1).unwrap();
    let (turn, _, _) = run(&mut conn, third[0]);
    let unmatched = finish_turn(&mut conn, turn.id, Outcome::Reply("[[QUOTE:没人说过这句话]]\n确认。".into()))
        .unwrap().unwrap().reply.unwrap();
    assert_eq!((unmatched.reply_to, unmatched.body.as_str()), (None, "确认。"));
}

#[test]
fn test_credential_anchor_is_stable_for_running_turn_and_exact_for_published_reply() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲", "乙"]);
    let question = post_user(&mut conn, room.id, "anchor-q", "测试请求", None).unwrap();
    let turns = route(&mut conn, room.id, question.seq, &[members[0].id], 1).unwrap();
    let (active, member, _) = run(&mut conn, turns[0]);
    let source = reply(&conn, member.conversation_id, "synthetic tool request");
    let anchor = credential_request_anchor(&conn, member.conversation_id, source).unwrap().unwrap();
    assert_eq!(anchor, RequestAnchor { group_id: room.id, seq: question.seq });
    post_user(&mut conn, room.id, "anchor-new", "另一个新消息", None).unwrap();
    assert_eq!(credential_request_anchor(&conn, member.conversation_id, source).unwrap(), Some(anchor.clone()));
    assert!(credential_request_anchor(&conn, members[1].conversation_id, source).unwrap().is_none());
    assert!(credential_request_anchor(&conn, member.conversation_id, source + 1000).unwrap().is_none());
    assert!(!interjection::after_tools(&mut conn, member.conversation_id, Some(source)).unwrap());
    let final_source = reply(&conn, member.conversation_id, "synthetic final reply");
    let published = finish_turn(&mut conn, active.id, Outcome::Reply("synthetic final reply".into())).unwrap().unwrap().reply.unwrap();
    assert_eq!(credential_request_anchor(&conn, member.conversation_id, final_source).unwrap(),
        Some(RequestAnchor { group_id: room.id, seq: published.seq }));
    assert!(credential_request_anchor(&conn, member.conversation_id, source).unwrap().is_none(), "never attach an unpublished source to a later reply");
    assert_eq!(anchor.seq, question.seq, "queued requests retain the captured anchor after turn completion");
}

#[test]
fn test_group_relay_survives_duplicate_queue_before_and_after_skip() {
    for skip_first in [true, false] {
        let mut conn = setup();
        let (room, members) = group_with(&mut conn, &["甲", "乙"]);
        let mut ids = Vec::new();
        for (key, body, target) in [("a", "@乙 开始", 1), ("b", "@乙 补充", 1), ("c", "@甲 检查", 0)] {
            let q = post_user(&mut conn, room.id, key, body, None).unwrap();
            ids.push(route(&mut conn, room.id, q.seq, &[members[target].id], 1).unwrap()[0]);
        }
        assert!(run(&mut conn, ids[0]).2.contains("@乙 补充"));
        run(&mut conn, ids[2]);
        finish_turn(&mut conn, ids[0], Outcome::Reply("补充已处理".into())).unwrap();
        if skip_first {
            assert!(matches!(start_turn(&mut conn, ids[1]).unwrap(), Start::Skipped));
        }
        finish_turn(&mut conn, ids[2], Outcome::Reply("@乙 复查差异".into())).unwrap();
        // 允许合并到已有排队项，也允许先跳过旧项再单独接力。
        let mut replies = 0;
        for _ in 0..2 {
            let Some(next) = runnable_turns(&conn).unwrap().into_iter().next() else { break };
            assert_eq!(next.member_id, members[1].id);
            if let Start::Run { input, .. } = start_turn(&mut conn, next.id).unwrap() {
                assert!(input.contains("@乙 复查差异") && !input.contains("@乙 补充"));
                finish_turn(&mut conn, next.id, Outcome::Silent).unwrap();
                replies += 1;
            }
        }
        assert_eq!(replies, 1, "先跳过重复排队项={skip_first}");
        assert!(open_turns(&conn, room.id).unwrap().is_empty());
    }
}

#[test]
fn test_group_relay_to_fresh_waiter_combines_mentions_once() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲", "乙", "丙"]);
    let q = post_user(&mut conn, room.id, "q", "@所有人 分工", None).unwrap();
    let ids = members.iter().map(|m| m.id).collect::<Vec<_>>();
    let turns = route(&mut conn, room.id, q.seq, &ids, 1).unwrap();
    run(&mut conn, turns[0]);
    run(&mut conn, turns[1]);
    for (id, body) in [(turns[0], "@丙 看正文"), (turns[1], "@丙 看附录")] {
        finish_turn(&mut conn, id, Outcome::Reply(body.into())).unwrap();
    }
    let (_, _, input) = run(&mut conn, turns[2]);
    assert!(input.contains("@丙 看正文") && input.contains("@丙 看附录"));
    finish_turn(&mut conn, turns[2], Outcome::Silent).unwrap();
    assert!(open_turns(&conn, room.id).unwrap().is_empty());
}

#[test]
fn test_group_discussion_member_removed_before_or_after_other_answers() {
    check_discussion_member_change(false);
}

#[test]
fn test_group_discussion_member_reset_before_or_after_other_answers() {
    check_discussion_member_change(true);
}

fn check_discussion_member_change(reset: bool) {
    for (remove_last, started) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut conn = setup();
        let (room, members) = group_with(&mut conn, &["甲", "乙", "丙"]);
        let q = post_user(&mut conn, room.id, "q", "讨论两轮", None).unwrap();
        let ids = members.iter().map(|m| m.id).collect::<Vec<_>>();
        let turns = route(&mut conn, room.id, q.seq, &ids, 2).unwrap();
        let count = if started { 3 } else { 2 };
        for &id in &turns[..count] { run(&mut conn, id); }
        finish_turn(&mut conn, turns[0], Outcome::Reply("方案一".into())).unwrap();
        let change_member = |conn: &mut Connection| {
            if reset {
                reset_member_context(conn, room.id, members[2].assistant_id).unwrap();
            } else {
                remove_member(conn, room.id, ids[2], "移出丙").unwrap();
            }
        };
        if !remove_last { change_member(&mut conn); }
        finish_turn(&mut conn, turns[1], Outcome::Reply("方案二".into())).unwrap();
        if remove_last { change_member(&mut conn); }
        assert!(finish_turn(&mut conn, turns[2], Outcome::Reply("迟到".into())).unwrap().is_none());
        let next = runnable_turns(&conn).unwrap();
        assert_eq!(next.iter().map(|t| t.member_id).collect::<Vec<_>>(), ids[..2],
            "重置={reset}，丙最后退出本轮={remove_last}，丙已开工={started}");
        assert!(next.iter().all(|t| t.round == 2 && t.origin_seq == q.seq));
    }
}

#[test]
fn test_group_explicit_relay_after_interjection_ends_discussion() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲", "乙", "丙"]);
    let q = post_user(&mut conn, room.id, "q", "讨论两轮", None).unwrap();
    let turns = route(&mut conn, room.id, q.seq, &[members[0].id, members[1].id], 2).unwrap();
    let (a, _, _) = run(&mut conn, turns[0]);
    run(&mut conn, turns[1]);
    finish_turn(&mut conn, turns[1], Outcome::Reply("乙已回答".into())).unwrap();
    let update = post_user(&mut conn, room.id, "u", "@丙 补充材料", None).unwrap();
    let c = route(&mut conn, room.id, update.seq, &[members[2].id], 1).unwrap()[0];
    assert!(interjection::after_interrupt(&mut conn, a.id, a.input_message_id.unwrap()).unwrap());
    run(&mut conn, c);
    finish_turn(&mut conn, c, Outcome::Silent).unwrap();
    let resumed = runnable_turns(&conn).unwrap();
    assert_eq!(resumed.len(), 1);
    let (a, _, _) = run(&mut conn, resumed[0].id);
    assert_eq!(a.member_id, members[0].id);
    finish_turn(&mut conn, a.id, Outcome::Reply("@乙 请单独核对".into())).unwrap();
    let next = runnable_turns(&conn).unwrap();
    assert_eq!(next.len(), 1, "不再续轮，但新发出的点名需要接力");
    assert_eq!((next[0].member_id, next[0].depth), (members[1].id, 1));
    assert!(run(&mut conn, next[0].id).2.contains("@乙 请单独核对"));
}

#[test]
fn test_group_queued_request_outside_input_limit_is_still_delivered() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let mut ids = Vec::new();
    for (key, body) in [("a", "第一项任务"), ("b", "第二项任务")] {
        let q = post_user(&mut conn, room.id, key, body, None).unwrap();
        ids.push(route(&mut conn, room.id, q.seq, &[members[0].id], 1).unwrap()[0]);
    }
    for i in 0..INPUT_MESSAGE_LIMIT {
        notice(&conn, room.id, "notice", &format!("事件 {i}")).unwrap();
    }
    let (_, _, first) = run(&mut conn, ids[0]);
    assert!(first.contains("第一项任务\n\n用户：第二项任务"), "两项要求应在首轮按发送顺序交付");
    assert!(first.matches("〔系统〕").count() <= INPUT_MESSAGE_LIMIT - 2);
    finish_turn(&mut conn, ids[0], Outcome::Reply("已办".into())).unwrap();
    assert!(matches!(start_turn(&mut conn, ids[1]).unwrap(), Start::Skipped));
}

#[test]
fn test_group_queued_request_outside_character_limit_is_still_delivered() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲", "乙"]);
    let a = post_user(&mut conn, room.id, "a", "@甲 初审", None).unwrap();
    let first = route(&mut conn, room.id, a.seq, &[members[0].id], 1).unwrap()[0];
    let b = post_user(&mut conn, room.id, "b", "@甲 另查合同", None).unwrap();
    let second = route(&mut conn, room.id, b.seq, &[members[0].id], 1).unwrap()[0];
    // 三条均未触及单条限制，合计加上发言人前缀恰好占满输入预算。
    let body = format!("@乙 {}", "文".repeat(INPUT_CHAR_LIMIT / 3 - "用户：@乙 ".chars().count()));
    for key in ["c", "d", "e"] {
        let post = post_user(&mut conn, room.id, key, &body, None).unwrap();
        route(&mut conn, room.id, post.seq, &[members[1].id], 1).unwrap();
    }
    let (_, _, input) = run(&mut conn, first);
    reply(&conn, members[0].conversation_id, "初审完毕");
    finish_turn(&mut conn, first, Outcome::Reply("初审完毕".into())).unwrap();
    let delivered = crate::db::group_apps::receipts(&conn, room.id, b.seq).unwrap();
    assert!(input.contains("@甲 初审\n\n用户：@甲 另查合同"));
    assert_eq!(delivered[0]["confirmed"], true);
    assert!(input.chars().count() <= INPUT_CHAR_LIMIT);
    assert!(matches!(start_turn(&mut conn, second).unwrap(), Start::Skipped));
}

#[test]
fn test_group_late_steer_and_result_after_stop_reset_or_removal() {
    for action in ["stop", "member_reset", "room_reset", "remove"] {
        let mut conn = setup();
        let (room, members) = group_with(&mut conn, &["甲", "乙"]);
        let q = post_user(&mut conn, room.id, "q", "@甲 开始", None).unwrap();
        let id = route(&mut conn, room.id, q.seq, &[members[0].id], 1).unwrap()[0];
        let (t, m, _) = run(&mut conn, id);
        let update = post_user(&mut conn, room.id, "u", "@甲 追加", None).unwrap();
        let text = interjection::live_text(&conn, &t, update.seq).unwrap().unwrap();
        route(&mut conn, room.id, update.seq, &[m.id], 1).unwrap();
        match action {
            "stop" => { stop(&mut conn, room.id).unwrap(); }
            "member_reset" => { reset_member_context(&mut conn, room.id, m.assistant_id).unwrap(); }
            "room_reset" => {
                let expected = members.iter().map(|m| m.conversation_id).collect::<Vec<_>>();
                reset_context(&mut conn, room.id, &expected).unwrap();
            }
            "remove" => { remove_member(&mut conn, room.id, m.id, "移出甲").unwrap(); }
            _ => unreachable!(),
        }
        let before = get(&conn, room.id).unwrap().seq;
        interjection::record_live_text(&mut conn, &t, update.seq, &text).unwrap();
        assert!(!interjection::after_interrupt(&mut conn, id, t.input_message_id.unwrap()).unwrap());
        assert!(finish_turn(&mut conn, id, Outcome::Reply("@乙 迟到".into())).unwrap().is_none());
        assert_eq!(turn(&conn, id).unwrap().input_through, t.input_through, "{action}");
        assert_eq!(get(&conn, room.id).unwrap().seq, before, "{action}");
        assert!(open_turns(&conn, room.id).unwrap().is_empty(), "{action}");
        assert!(recover(&mut conn, &recovery_tools()).unwrap().is_empty());
    }
}

#[test]
fn test_group_late_route_success_and_failure_after_stop_or_reset_are_noops() {
    for reset in [false, true] {
        let mut conn = setup();
        let (room, members) = group_with(&mut conn, &["甲"]);
        let post = post_user(&mut conn, room.id, "key", "等待调度", None).unwrap();
        if reset {
            reset_context(&mut conn, room.id, &[members[0].conversation_id]).unwrap();
        } else {
            stop(&mut conn, room.id).unwrap();
        }
        let before = get(&conn, room.id).unwrap().seq;
        assert!(route(&mut conn, room.id, post.seq, &[members[0].id], 1).unwrap().is_empty());
        assert!(!fail_route(&mut conn, room.id, post.seq, "迟到的错误").unwrap());
        assert_eq!(post_user(&mut conn, room.id, "key", "等待调度", None).unwrap().seq, post.seq);
        assert_eq!(get(&conn, room.id).unwrap().seq, before);
        assert!(!has_pending_route(&conn, room.id).unwrap());
        assert!(open_turns(&conn, room.id).unwrap().is_empty());
    }
}

#[test]
fn test_group_restart_pending_interjection_does_not_leak_across_rooms() {
    let mut conn = setup();
    let tools = recovery_tools();
    let (a, ma) = group_with(&mut conn, &["甲"]);
    let (b, mb) = group_with(&mut conn, &["甲"]);
    assert_eq!(ma[0].assistant_id, mb[0].assistant_id);
    let mut turns = Vec::new();
    for (room, m, body) in [(&a, &ma[0], "作废的旧答案"), (&b, &mb[0], "另一群的完整答案")] {
        let post = post_user(&mut conn, room.id, "same-key", "开始", None).unwrap();
        let id = route(&mut conn, room.id, post.seq, &[m.id], 1).unwrap()[0];
        run(&mut conn, id);
        reply(&conn, m.conversation_id, body);
        turns.push(id);
    }
    let update = post_user(&mut conn, a.id, "update", "换一个方向", None).unwrap();
    let next = route(&mut conn, a.id, update.seq, &[ma[0].id], 1).unwrap()[0];
    assert_eq!(recover(&mut conn, &tools).unwrap().len(), 2);
    assert!(recover(&mut conn, &tools).unwrap().is_empty());
    assert_eq!(turn(&conn, turns[0]).unwrap().state, "failed");
    assert_eq!(turn(&conn, turns[1]).unwrap().state, "done");
    let history = messages(&conn, a.id, None, 20).unwrap();
    assert_eq!(history.iter().filter(|m| m.kind == "error").count(), 1);
    assert!(history.iter().all(|m| m.sender_member.is_none()));
    let other = messages(&conn, b.id, None, 20).unwrap();
    assert_eq!(other.iter().filter(|m| m.body == "另一群的完整答案").count(), 1);
    assert_eq!(runnable_turns(&conn).unwrap().len(), 1);
    let (_, _, input) = run(&mut conn, next);
    assert!(input.contains("换一个方向") && !input.contains("另一群的完整答案"));
}

#[test]
fn test_group_discussion_reply_silent_failure_all_finish_orders() {
    for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        let mut conn = setup();
        let (room, members) = group_with(&mut conn, &["甲", "乙", "丙"]);
        let q = post_user(&mut conn, room.id, "q", "讨论两轮", None).unwrap();
        let ids = members.iter().map(|m| m.id).collect::<Vec<_>>();
        let turns = route(&mut conn, room.id, q.seq, &ids, 2).unwrap();
        for id in &turns { run(&mut conn, *id); }
        for (index, who) in order.into_iter().enumerate() {
            let outcome = match who {
                0 => Outcome::Reply("@乙 提一个方案".into()),
                1 => Outcome::Silent,
                _ => Outcome::Failed("通道中断".into()),
            };
            finish_turn(&mut conn, turns[who], outcome).unwrap().unwrap();
            assert!(finish_turn(&mut conn, turns[who], Outcome::Silent).unwrap().is_none());
            if index < 2 { assert!(runnable_turns(&conn).unwrap().is_empty(), "{order:?}"); }
        }
        let next = runnable_turns(&conn).unwrap();
        assert_eq!(next.iter().map(|t| t.member_id).collect::<Vec<_>>(), ids, "{order:?}");
        assert!(next.iter().all(|t| t.round == 2 && t.depth == 0));
        let ids = next.iter().map(|t| t.id).collect::<Vec<_>>();
        assert!(finish_round(&mut conn, &ids, &[None; 3]).is_empty());
    }
}

#[test]
fn test_group_delayed_text_ack_followed_by_attachment_keeps_latest_handoff() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    conn.execute_batch("INSERT INTO message_attachment(id,message_id,attachment_type,attachment_url,attachment_content)
        VALUES(1,-1,1,'new.png','data:image/png;base64,AA==')").unwrap();
    let first = post_user(&mut conn, room.id, "task", "审图", None).unwrap();
    let id = route(&mut conn, room.id, first.seq, &[members[0].id], 1).unwrap()[0];
    let (t, m, _) = run(&mut conn, id);
    let text = post_user(&mut conn, room.id, "text", "以新图为准", None).unwrap();
    let steer = interjection::live_text(&conn, &t, text.seq).unwrap().unwrap();
    let file = post_user_files(&mut conn, room.id, "file", "新图", None, &[1]).unwrap();
    for update in [&text, &file] {
        route(&mut conn, room.id, update.seq, &[m.id], 1).unwrap();
    }
    for _ in 0..2 {
        interjection::record_live_text(&mut conn, &t, text.seq, &steer).unwrap();
    }
    let current = turn(&conn, id).unwrap();
    assert_eq!(current.pending_interjection, Some(file.seq));
    assert!(interjection::live_text(&conn, &current, file.seq).unwrap().is_none());
    reply(&conn, m.conversation_id, "等待新图");
    assert!(interjection::after_interrupt(&mut conn, id, t.input_message_id.unwrap()).unwrap());
    let ready = runnable_turns(&conn).unwrap();
    assert_eq!(ready.len(), 1);
    let Start::Run { turn, input, attachment_ids, .. } = start_turn(&mut conn, ready[0].id).unwrap()
        else { panic!("接续应先于普通排队项") };
    assert_eq!(turn.trigger_seq, file.seq);
    assert_eq!(attachment_ids, [1]);
    assert!(input.contains("new.png") && !input.contains("以新图为准"));
}

#[test]
fn test_group_user_interjects_during_work_and_later_mention_reaches_member_once() {
    for mention_before_ack in [false, true] {
        let mut conn = setup();
        let (room, members) = group_with(&mut conn, &["小美", "小P"]);
        let q = post_user(&mut conn, room.id, "first", "@小美 初审", None).unwrap();
        let first = route(&mut conn, room.id, q.seq, &[members[0].id], 1).unwrap()[0];
        let (t, m, _) = run(&mut conn, first);
        let update = post_user(&mut conn, room.id, "update", "@小美 补充条件，@小P 检查", None).unwrap();
        assert_eq!(interjection::pending(&conn, first).unwrap(), Some(update.seq));
        let ids = route(&mut conn, room.id, update.seq, &[m.id, members[1].id], 1).unwrap();
        run(&mut conn, ids[1]);
        let mention = |conn: &mut Connection| {
            finish_turn(conn, ids[1], Outcome::Reply("@小美 复查差异".into())).unwrap().unwrap();
        };
        if mention_before_ack { mention(&mut conn); }
        assert!(!interjection::after_tools(&mut conn, m.conversation_id, t.input_message_id).unwrap());
        assert_eq!(turn(&conn, first).unwrap().input_through, Some(update.seq));
        if !mention_before_ack { mention(&mut conn); }
        assert!(interjection::pending(&conn, first).unwrap().is_none());
        assert!(runnable_turns(&conn).unwrap().is_empty());
        finish_turn(&mut conn, first, Outcome::Reply("初审完成".into())).unwrap();
        let mut deliveries = 0;
        for _ in 0..2 {
            let Some(next) = runnable_turns(&conn).unwrap().into_iter().next() else { break };
            if let Start::Run { member, input, .. } = start_turn(&mut conn, next.id).unwrap() {
                assert_eq!(member.id, m.id);
                assert!(input.contains("复查差异") && !input.contains("补充条件"));
                deliveries += 1;
                finish_turn(&mut conn, next.id, Outcome::Silent).unwrap();
            }
        }
        assert_eq!(deliveries, 1, "小P 在工具返回前点名={mention_before_ack}");
        assert!(open_turns(&conn, room.id).unwrap().is_empty());
    }
}

#[test]
fn test_group_whole_reset_ends_discussion_even_when_last_member_is_pending() {
    for started in [false, true] {
        let mut conn = setup();
        let (room, members) = group_with(&mut conn, &["甲", "乙", "丙"]);
        let ids = members.iter().map(|m| m.id).collect::<Vec<_>>();
        let q = post_user(&mut conn, room.id, "q", "讨论三轮", None).unwrap();
        let turns = route(&mut conn, room.id, q.seq, &ids, 3).unwrap();
        let count = if started { 3 } else { 2 };
        for &id in &turns[..count] { run(&mut conn, id); }
        for &id in &turns[..2] {
            finish_turn(&mut conn, id, Outcome::Reply("第一轮观点".into())).unwrap();
        }
        let expected = members.iter().map(|m| m.conversation_id).collect::<Vec<_>>();
        reset_context(&mut conn, room.id, &expected).unwrap();
        assert!(finish_turn(&mut conn, turns[2], Outcome::Reply("@甲 迟到".into())).unwrap().is_none());
        assert!(open_turns(&conn, room.id).unwrap().is_empty());
        let later: i64 = conn.query_row("SELECT count(*) FROM butler_chat_group_turn
            WHERE group_id=?1 AND round>1", [room.id], |row| row.get(0)).unwrap();
        assert_eq!(later, 0, "全群重置不应创建任何续轮");
        assert_eq!(active_members(&conn, room.id).unwrap().len(), 3);
    }
}

#[test]
fn test_group_priority_batches_survive_restart_and_confirm_only_included_requests() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["小美"]);
    let mut jobs = Vec::new();
    for key in ["第一项", "第二项", "第三项", "第四项"] {
        let body = format!("{key}{}", "文".repeat(16000));
        let p = post_user(&mut conn, room.id, key, &body, None).unwrap();
        let id = route(&mut conn, room.id, p.seq, &[members[0].id], 1).unwrap()[0];
        jobs.push((id, p.seq));
    }
    let (first, m, input) = run(&mut conn, jobs[0].0);
    assert!(input.contains("第一项") && input.contains("第二项") && input.contains("第三项"));
    assert!(!input.contains("第四项") && input.chars().count() <= INPUT_CHAR_LIMIT);
    reply(&conn, m.conversation_id, "前三项已完成");
    finish_turn(&mut conn, first.id, Outcome::Reply("前三项已完成".into())).unwrap();
    recover(&mut conn, &recovery_tools()).unwrap();
    for &(id, seq) in &jobs[1..3] {
        assert_eq!(crate::db::group_apps::receipts(&conn, room.id, seq).unwrap()[0]["confirmed"], true);
        assert!(matches!(start_turn(&mut conn, id).unwrap(), Start::Skipped));
    }
    let (id, seq) = jobs[3];
    assert_eq!(crate::db::group_apps::receipts(&conn, room.id, seq).unwrap()[0]["confirmed"], false);
    let (_, _, text) = run(&mut conn, id);
    assert!(text.contains("第四项") && !text.contains("第三项"));
    reply(&conn, m.conversation_id, "补充完成");
    finish_turn(&mut conn, id, Outcome::Reply("补充完成".into())).unwrap();
    assert_eq!(crate::db::group_apps::receipts(&conn, room.id, seq).unwrap()[0]["confirmed"], true);
    assert!(open_turns(&conn, room.id).unwrap().is_empty());
}

#[test]
fn test_group_priority_late_route_recovers_only_the_unseen_message() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲", "乙"]);
    let old = post_user(&mut conn, room.id, "old", "等调度的旧要求", None).unwrap();
    for i in 0..INPUT_MESSAGE_LIMIT {
        post_user(&mut conn, room.id, &format!("p{i}"), &format!("后来的消息{i}"), None).unwrap();
    }
    let task = post_user(&mut conn, room.id, "task", "@甲 先开工", None).unwrap();
    let target = [members[0].id];
    let id = route(&mut conn, room.id, task.seq, &target, 1).unwrap()[0];
    let (_, m, text) = run(&mut conn, id);
    assert!(!text.contains("等调度的旧要求"));
    reply(&conn, m.conversation_id, "开工了");
    finish_turn(&mut conn, id, Outcome::Reply("开工了".into())).unwrap();
    let late = route(&mut conn, room.id, old.seq, &target, 1).unwrap()[0];
    let (_, _, input) = run(&mut conn, late);
    assert!(input.contains("等调度的旧要求") && !input.contains("先开工"));
}

#[test]
fn test_group_priority_keeps_queued_quote_files_and_member_handoff_in_order() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲", "乙"]);
    conn.execute_batch("INSERT INTO message_attachment(id,message_id,attachment_type,attachment_url)
        VALUES(1,-1,1,'old.png'),(2,-1,1,'new.png')").unwrap();
    let old = post_user_files(&mut conn, room.id, "old", "原始附件", None, &[1]).unwrap();
    let q = post_user(&mut conn, room.id, "q", "@甲 审稿", None).unwrap();
    let first = route(&mut conn, room.id, q.seq, &[members[0].id], 1).unwrap()[0];
    let extra = post_user_files(&mut conn, room.id, "e", "@甲 对照附图", Some(old.seq), &[2]).unwrap();
    route(&mut conn, room.id, extra.seq, &[members[0].id], 1).unwrap();
    let invite = route(&mut conn, room.id, old.seq, &[members[1].id], 1).unwrap()[0];
    run(&mut conn, invite);
    finish_turn(&mut conn, invite, Outcome::Reply("@甲 注意落款".into())).unwrap();
    for i in 0..INPUT_MESSAGE_LIMIT {
        notice(&conn, room.id, "notice", &format!("事件 {i}")).unwrap();
    }
    let Start::Run { input, attachment_ids, .. } = start_turn(&mut conn, first).unwrap()
        else { panic!("未启动审稿") };
    assert_eq!(attachment_ids, [1, 2]);
    assert!(input.contains("回复 用户：「原始附件 [图片：old.png]」"));
    assert!(input.find("审稿").unwrap() < input.find("对照附图").unwrap());
    assert!(input.find("对照附图").unwrap() < input.find("注意落款").unwrap());
}

#[test]
fn test_group_priority_does_not_replay_before_member_reset_on_late_route() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let old = post_user(&mut conn, room.id, "old", "重置前的要求", None).unwrap();
    let reset = reset_member_context(&mut conn, room.id, members[0].assistant_id).unwrap();
    let target = [reset.new_member.id];
    let new = post_user(&mut conn, room.id, "new", "重置后开工", None).unwrap();
    let id = route(&mut conn, room.id, new.seq, &target, 1).unwrap()[0];
    assert!(!run(&mut conn, id).2.contains("重置前的要求"));
    finish_turn(&mut conn, id, Outcome::Silent).unwrap();
    let late = route(&mut conn, room.id, old.seq, &target, 1).unwrap()[0];
    assert!(matches!(start_turn(&mut conn, late).unwrap(), Start::Skipped));
}

#[test]
fn test_group_priority_long_live_updates_are_delivered_in_order_without_losing_pending() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let q = post_user(&mut conn, room.id, "q", "开始", None).unwrap();
    let id = route(&mut conn, room.id, q.seq, &[members[0].id], 1).unwrap()[0];
    let (t, m, _) = run(&mut conn, id);
    let mut posts = Vec::new();
    for key in ["追加一", "追加二", "追加三", "追加四"] {
        let p = post_user(&mut conn, room.id, key, &format!("{key}{}", "文".repeat(16000)), None).unwrap();
        posts.push(p.seq);
    }
    assert!(!interjection::after_tools(&mut conn, m.conversation_id, t.input_message_id).unwrap());
    assert_eq!(turn(&conn, id).unwrap().input_through, Some(posts[2]));
    assert_eq!(interjection::pending(&conn, id).unwrap(), Some(posts[3]));
    assert!(!interjection::after_tools(&mut conn, m.conversation_id, t.input_message_id).unwrap());
    assert_eq!(interjection::pending(&conn, id).unwrap(), None);
    let texts: Vec<String> = collect(&conn, "SELECT content FROM message WHERE conversation_id=?1
        AND message_type='user' AND id>?2 ORDER BY id", params![m.conversation_id, t.input_message_id], |r| r.get(0)).unwrap();
    assert_eq!(texts.len(), 2);
    assert!(texts.iter().all(|s| s.chars().count() <= INPUT_CHAR_LIMIT));
    assert!(texts[0].contains("追加一") && texts[0].contains("追加三") && !texts[0].contains("追加四"));
    assert!(texts[1].contains("追加四") && !texts[1].contains("追加三"));
}

#[test]
fn test_group_priority_upgrade_recovers_only_provably_omitted_queued_request() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let mut jobs = Vec::new();
    for key in ["已办", "遗漏", "一并处理"] {
        let p = post_user(&mut conn, room.id, key, key, None).unwrap();
        let id = route(&mut conn, room.id, p.seq, &[members[0].id], 1).unwrap()[0];
        jobs.push((id, p.seq));
    }
    let (t, m, _) = run(&mut conn, jobs[0].0);
    // 模拟旧版：第一轮越过中间一条，实际输入记录和回执都没有那条消息。
    conn.execute("DELETE FROM group_app_input WHERE turn_id=?1 AND message_id IN
        (SELECT id FROM butler_chat_group_message WHERE group_id=?2 AND seq=?3)",
        params![t.id, room.id, jobs[1].1]).unwrap();
    reply(&conn, m.conversation_id, "已办完");
    finish_turn(&mut conn, t.id, Outcome::Reply("已办完".into())).unwrap();
    conn.execute_batch("DROP TABLE IF EXISTS butler_group_input_gap").unwrap();
    schema(&conn).unwrap();
    schema(&conn).unwrap();
    let (_, _, text) = run(&mut conn, jobs[1].0);
    assert!(text.contains("遗漏") && !text.contains("一并处理"));
    finish_turn(&mut conn, jobs[1].0, Outcome::Silent).unwrap();
    assert!(matches!(start_turn(&mut conn, jobs[2].0).unwrap(), Start::Skipped));
}

#[test]
fn test_group_priority_handoff_splits_large_updates_and_preserves_interruption_order() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let q = post_user(&mut conn, room.id, "task", "审稿", None).unwrap();
    let id = route(&mut conn, room.id, q.seq, &[members[0].id], 1).unwrap()[0];
    let (t, m, _) = run(&mut conn, id);
    reply(&conn, m.conversation_id, "已读取材料");
    for key in ["补充甲", "补充乙", "补充丙", "补充丁"] {
        let msg = post_user(&mut conn, room.id, key, &format!("{key}{}", "文".repeat(16000)), None).unwrap();
        route(&mut conn, room.id, msg.seq, &[m.id], 1).unwrap();
    }
    assert!(interjection::after_interrupt(&mut conn, id, t.input_message_id.unwrap()).unwrap());
    let next = runnable_turns(&conn).unwrap()[0].id;
    let (_, _, first) = run(&mut conn, next);
    assert!(first.contains("补充甲") && first.contains("补充丙") && !first.contains("补充丁"));
    finish_turn(&mut conn, next, Outcome::Silent).unwrap();
    let last = runnable_turns(&conn).unwrap()[0].id;
    let (_, _, second) = run(&mut conn, last);
    assert!(!second.contains("补充丙") && second.contains("用户插话：补充丁"));
    finish_turn(&mut conn, last, Outcome::Silent).unwrap();
    for _ in 0..4 {
        let Some(duplicate) = runnable_turns(&conn).unwrap().into_iter().next() else { break };
        assert!(matches!(start_turn(&mut conn, duplicate.id).unwrap(), Start::Skipped));
    }
    assert!(open_turns(&conn, room.id).unwrap().is_empty());
}

fn recovery_tools() -> Connection {
    let tools = Connection::open_in_memory().unwrap();
    tools.execute_batch("CREATE TABLE mcp_tool_call(id INTEGER PRIMARY KEY, conversation_id INTEGER,
        status TEXT, error TEXT, result TEXT, finished_time TEXT);").unwrap();
    tools
}

#[test]
fn test_group_stop_checks_queued_only_member_once_without_replacing_running_turn() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲", "乙"]);
    let first = post_user(&mut conn, room.id, "first", "开始", None).unwrap();
    let ids = route(&mut conn, room.id, first.seq, &[members[0].id, members[1].id], 1).unwrap();
    run(&mut conn, ids[0]);
    let next = post_user(&mut conn, room.id, "next", "补充", None).unwrap();
    route(&mut conn, room.id, next.seq, &[members[0].id, members[1].id], 1).unwrap();
    let targets = stop(&mut conn, room.id).unwrap();
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().any(|t| t.id == ids[0] && t.state == "running"));
    assert!(targets.iter().any(|t| t.member_id == members[1].id && t.state == "queued"));
    assert!(stop(&mut conn, room.id).unwrap().is_empty());
    assert!(open_turns(&conn, room.id).unwrap().is_empty());
}

#[test]
fn test_group_recovery_closes_abandoned_member_tools_even_after_stop() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let m = &members[0];
    let first = post_user(&mut conn, room.id, "first", "检查", None).unwrap();
    let old = route(&mut conn, room.id, first.seq, &[m.id], 1).unwrap()[0];
    run(&mut conn, old);
    let tools = recovery_tools();
    tools.execute("INSERT INTO mcp_tool_call(id,conversation_id,status,result) VALUES
        (1,?1,'executing',NULL),(2,?1,'pending',NULL),(3,?1,'success','ok'),(4,?2,'executing',NULL)",
        params![m.conversation_id,room.id]).unwrap();
    stop(&mut conn, room.id).unwrap();
    let next = post_user(&mut conn, room.id, "next", "继续检查", None).unwrap();
    let queued = route(&mut conn, room.id, next.seq, &[m.id], 1).unwrap()[0];
    recover(&mut conn, &tools).unwrap();
    let count = || tools.query_row("SELECT count(*) FROM mcp_tool_call
        WHERE id IN (1,2) AND status='failed' AND error IS NOT NULL AND finished_time IS NOT NULL",
        [], |r| r.get::<_,i64>(0)).unwrap();
    assert_eq!(count(), 2);
    assert_eq!(turn(&conn, old).unwrap().state, "cancelled");
    assert_eq!(runnable_turns(&conn).unwrap()[0].id, queued);
    assert!(recover(&mut conn, &tools).unwrap().is_empty());
    assert_eq!(count(), 2);
    assert_eq!(tools.query_row("SELECT count(*) FROM mcp_tool_call WHERE
        (id=3 AND status='success' AND result='ok') OR (id=4 AND status='executing')",
        [], |r| r.get::<_,i64>(0)).unwrap(), 2);
}

#[test]
fn test_group_recovery_does_not_publish_reasoning_or_replay_interrupted_work() {
    let mut conn = setup();
    let tools = recovery_tools();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let m = &members[0];
    let first = post_user(&mut conn, room.id, "first", "处理", None).unwrap();
    let id = route(&mut conn, room.id, first.seq, &[m.id], 1).unwrap()[0];
    run(&mut conn, id);
    conn.execute("INSERT INTO message(conversation_id,message_type,content,finish_time)
        VALUES(?1,'reasoning','内部思考',CURRENT_TIMESTAMP)", [m.conversation_id]).unwrap();
    tools.execute("INSERT INTO mcp_tool_call(id,conversation_id,status) VALUES(1,?1,'executing')",
        [m.conversation_id]).unwrap();
    assert_eq!(recover(&mut conn, &tools).unwrap(), [room.id]);
    assert_eq!(turn(&conn, id).unwrap().state, "failed");
    assert!(recover(&mut conn, &tools).unwrap().is_empty());
    assert!(runnable_turns(&conn).unwrap().is_empty());
    let public = messages(&conn, room.id, None, 20).unwrap();
    assert_eq!(public.iter().filter(|m| m.kind == "error").count(), 1);
    assert!(!public.iter().any(|m| m.body.contains("内部思考")));
    let next = post_user(&mut conn, room.id, "next", "新问题", None).unwrap();
    let new = route(&mut conn, room.id, next.seq, &[m.id], 1).unwrap()[0];
    run(&mut conn, new);
    finish_turn(&mut conn, new, Outcome::Reply("正常回复".into())).unwrap();
    assert_eq!(last_message(&conn, room.id).unwrap().unwrap().body, "正常回复");
}

#[test]
fn test_group_relay_review_follows_interrupted_branch_after_restart() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["张三", "李四"]);
    let first = post_user(&mut conn, room.id, "task", "原任务", None).unwrap();
    let mut id = route(&mut conn, room.id, first.seq, &[members[0].id], 1).unwrap()[0];
    for depth in 0..=10 {
        let (mut t, member, _) = run(&mut conn, id);
        if depth == 7 {
            for key in ["第一次插话", "第二次插话"] {
                let post = post_user(&mut conn, room.id, key, key, None).unwrap();
                route(&mut conn, room.id, post.seq, &[], 1).unwrap();
                assert!(interjection::after_interrupt(&mut conn, id, t.input_message_id.unwrap()).unwrap());
                id = runnable_turns(&conn).unwrap()[0].id;
                t = run(&mut conn, id).0;
            }
        }
        let target = if member.name == "张三" { "李四" } else { "张三" };
        let body = format!("@{target} 接力 {depth}");
        id = finish_turn(&mut conn, id, Outcome::Reply(body)).unwrap().unwrap().relayed[0];
    }
    recover(&mut conn, &recovery_tools()).unwrap();
    let Start::Review(review) = start_turn(&mut conn, id).unwrap() else { panic!("missing review") };
    assert_eq!(review.origin.seq, first.seq);
    assert_eq!(review.history.len(), 10);
    for (i, item) in review.history.iter().enumerate() {
        assert!(item.body.ends_with(&format!("接力 {}", i + 1)));
    }
    finish_relay_review(&mut conn, id, Ok(None)).unwrap();
    run(&mut conn, id);
}

#[test]
fn test_group_broken_relay_history_releases_queue_and_reports_failure() {
    let mut conn = setup();
    let (room, members) = group_with(&mut conn, &["甲"]);
    let q = post_user(&mut conn, room.id, "task", "开始", None).unwrap();
    let id = route(&mut conn, room.id, q.seq, &[members[0].id], 1).unwrap()[0];
    conn.execute("UPDATE butler_chat_group_turn SET depth=11,relay_review_pending=1 WHERE id=?1", [id]).unwrap();
    let next = post_user(&mut conn, room.id, "other", "另一个问题", None).unwrap();
    let other = route(&mut conn, room.id, next.seq, &[members[0].id], 1).unwrap()[0];
    assert!(matches!(start_turn(&mut conn, id).unwrap(), Start::Skipped));
    assert_eq!(turn(&conn, id).unwrap().state, "failed");
    assert_eq!(last_message(&conn, room.id).unwrap().unwrap().kind, "error");
    assert_eq!(runnable_turns(&conn).unwrap()[0].id, other);
}

#[test]
fn test_onboarding_aux_group_relay_confirmation_resumes_original_branch_once() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let question = post_user(&mut conn, group.id, "task", "开始", None).unwrap();
    let turn_id = route(&mut conn, group.id, question.seq, &[members[0].id], 1).unwrap()[0];
    conn.execute("UPDATE butler_chat_group_turn SET depth=11,relay_review_pending=1 WHERE id=?1", [turn_id]).unwrap();
    finish_relay_review(&mut conn, turn_id, Ok(Some(RelayPause::AskUser))).unwrap();
    assert!(open_turns(&conn, group.id).unwrap().is_empty(), "a paused handoff is not typing");
    assert!(matches!(start_turn(&mut conn, turn_id).unwrap(), Start::Skipped));
    let confirmation = last_message(&conn, group.id).unwrap().unwrap();
    assert!(confirmation.body.contains("已经接力 10 轮"));
    // Another branch delivered the original handoff to this member while it was waiting.
    conn.execute("UPDATE butler_chat_group_member SET delivered_through=?1 WHERE id=?2",
        params![confirmation.seq, members[0].id]).unwrap();
    let answer = post_user(&mut conn, group.id, "yes", "继续", Some(confirmation.seq)).unwrap();
    assert_eq!(open_turns(&conn, group.id).unwrap()[0].id, turn_id);
    assert!(pending_routes(&conn).unwrap().is_empty());
    assert_eq!(post_user(&mut conn, group.id,"yes","继续",Some(confirmation.seq)).unwrap().seq,answer.seq);
    let (resumed, member, input) = run(&mut conn, turn_id);
    assert!(input.contains("开始"));
    assert_eq!((resumed.depth, resumed.origin_seq, member.id), (11, question.seq, members[0].id));
}

#[test]
fn test_token_stats_group_usage_since_last_context_reset() {
    use crate::db::token_stats::{self, AuxiliaryUsageInput, GroupUsagePeriod::*, StatsScope, PURPOSE_GROUP_DISPATCH};
    let mut conn = setup();
    conn.execute_batch("ALTER TABLE message ADD COLUMN start_time DATETIME;
        ALTER TABLE message ADD COLUMN first_token_time DATETIME;
        ALTER TABLE message ADD COLUMN ttft_ms INTEGER;
        CREATE TABLE butler_task_definition(butler_conversation_id INTEGER, task_conversation_id INTEGER);").unwrap();
    crate::db::butler_peer::schema(&conn).unwrap();
    token_stats::schema(&conn).unwrap();
    let (group, members) = group_with(&mut conn, &["甲", "乙"]);
    let stats = |conn: &Connection, period| token_stats::token_stats(conn, StatsScope::Group(group.id, period), None).unwrap();
    let record_reply = |conn: &Connection, member: &Member, tokens: i64| {
        let id = reply(conn, member.conversation_id, "成员回复");
        conn.execute("UPDATE message SET token_count=?1, output_token_count=?1 WHERE id=?2", params![tokens, id]).unwrap();
    };
    let dispatch = |conn: &Connection, seq, tokens| {
        token_stats::record_auxiliary_usage(conn, &AuxiliaryUsageInput {
            conversation_id: group.id, purpose: PURPOSE_GROUP_DISPATCH, model_id: Some(1), model_name: "调度".into(),
            total_tokens: tokens, input_tokens: tokens, output_tokens: 0, metadata_json: None,
        }, seq).unwrap();
    };
    let post_with_file = |conn: &mut Connection, key: &str| {
        conn.execute("INSERT INTO message_attachment(message_id, attachment_type, attachment_url) VALUES(-1, 1, 'test')", []).unwrap();
        let file = conn.last_insert_rowid();
        post_user_files(conn, group.id, key, "附件", None, &[file]).unwrap()
    };
    let before = post_with_file(&mut conn, "old");
    record_reply(&conn, &members[0], 100);
    dispatch(&conn, None, 10);
    // 老版本记录没有触发序号，使用已记录的调用时间。
    conn.execute("UPDATE model_usage_record SET created_time='2020-01-01 00:00:00'", []).unwrap();
    assert_eq!(stats(&conn, SinceReset).total_tokens, 110);
    let ids = members.iter().map(|m| m.conversation_id).collect::<Vec<_>>();
    reset_context(&mut conn, group.id, &ids).unwrap();
    dispatch(&conn, Some(before.seq), 5); // 重置前的调度迟到
    let empty = stats(&conn, SinceReset);
    assert_eq!((empty.total_tokens, empty.message_count), (0, 0));
    assert!(empty.by_model.is_empty() && empty.auxiliary.is_empty());
    assert_eq!(stats(&conn, Lifetime).total_tokens, 115);

    let after = post_with_file(&mut conn, "new");
    let fresh = active_members(&conn, group.id).unwrap();
    record_reply(&conn, &fresh[0], 30);
    dispatch(&conn, Some(after.seq), 7);
    remove_member(&mut conn, group.id, fresh[0].id, "移出甲").unwrap();
    let current = stats(&conn, SinceReset);
    assert_eq!((current.total_tokens, current.message_count), (37, 2));
    assert_eq!(current.auxiliary[0].total_tokens, 7);
    assert_eq!(stats(&conn, Lifetime).total_tokens, 152);
    reset_context(&mut conn, group.id, &[fresh[1].conversation_id]).unwrap();
    assert_eq!(stats(&conn, SinceReset).total_tokens, 0);
    assert_eq!(stats(&conn, Lifetime).total_tokens, 152);
}

#[test]
fn test_reset_member_context_opens_fresh_session_and_preserves_history() {
    let mut conn = setup();
    let (group, members) = group_with(&mut conn, &["张三", "李四"]);
    let zhang = &members[0];
    let first_msg = post_user(&mut conn, group.id, "m1", "第一句历史", None).unwrap();
    let first_turn = route(&mut conn, group.id, first_msg.seq, &[zhang.id], 1).unwrap()[0];
    let (active_first, _, _) = run(&mut conn, first_turn);
    reply(&conn, zhang.conversation_id, "旧上下文里的回复");
    let published = finish_turn(&mut conn, active_first.id, Outcome::Reply("旧上下文里的回复".into())).unwrap().unwrap().reply.unwrap();

    // 开启一条正在进行的回复，验证重开时会取消并返回待打断的回复
    let second_msg = post_user(&mut conn, group.id, "m2", "第二句正在处理", None).unwrap();
    let running_turn = route(&mut conn, group.id, second_msg.seq, &[zhang.id], 1).unwrap()[0];
    let (started_running, _, _) = run(&mut conn, running_turn);

    let reset = reset_member_context(&mut conn, group.id, zhang.assistant_id).unwrap();
    assert!(!reset.old_member.active);
    assert!(reset.new_member.active);
    assert_eq!(reset.old_member.id, zhang.id);
    assert_ne!(reset.new_member.id, zhang.id);
    assert_ne!(reset.new_member.conversation_id, zhang.conversation_id);
    assert_eq!(reset.new_member.joined_after, zhang.joined_after);
    assert_eq!(reset.new_member.delivered_through, get(&conn, group.id).unwrap().seq);
    assert_eq!(reset.running_turns.len(), 1);
    assert_eq!(reset.running_turns[0].id, started_running.id);
    assert_eq!(turn(&conn, started_running.id).unwrap().state, "cancelled");

    // 活跃成员列表只保留新席位，旧历史与成员会话列表（供删群清理）完整保留
    let active = active_members(&conn, group.id).unwrap();
    assert_eq!(active.len(), 2);
    assert!(active.iter().any(|m| m.id == reset.new_member.id && m.assistant_id == zhang.assistant_id));
    assert_eq!(message(&conn, group.id, published.seq).unwrap().source_conversation_id, Some(zhang.conversation_id));
    let all_convs = member_conversations(&conn, group.id).unwrap();
    assert!(all_convs.contains(&zhang.conversation_id) && all_convs.contains(&reset.new_member.conversation_id));

    // 新成员上下文仍可按原入群位置查群历史，但新发言只投递重开之后的增量
    let history = read_history(&conn, reset.new_member.conversation_id, serde_json::from_value(serde_json::json!({"query":"第一句历史"})).unwrap()).unwrap();
    assert_eq!(history["messages"].as_array().unwrap().len(), 1);

    let after_msg = post_user(&mut conn, group.id, "m3", "重开后的新问题", None).unwrap();
    let after_turn = route(&mut conn, group.id, after_msg.seq, &[reset.new_member.id], 1).unwrap()[0];
    let (_, refreshed_member, input) = run(&mut conn, after_turn);
    assert_eq!(refreshed_member.conversation_id, reset.new_member.conversation_id);
    assert!(input.contains("重开后的新问题"));
    assert!(!input.contains("第一句历史"));
    assert!(!input.contains("第二句正在处理"));

    // 非本群成员报错
    assert!(reset_member_context(&mut conn, group.id, 99999).is_err());
}

/// 附件与公开消息一起提交，按选择顺序回放。相同请求不能改变附件或重复派发。
#[test]
fn test_group_attachment_atomic_post_retry_and_reset() {
    let mut conn = setup();
    let (group, roster) = group_with(&mut conn, &["甲"]);
    conn.execute_batch("INSERT INTO message_attachment(id,message_id,attachment_type,attachment_url,attachment_content,group_file_order) VALUES(1,-1,1,'shot.png','data:image/png;base64,AA==',NULL),
        (2,-1,2,'note.txt','sample',NULL), (3,99,2,'private.txt','private',NULL)").unwrap();
    assert!(post_user_files(&mut conn,group.id,"key","",None,&[2,3]).is_err());
    assert_eq!(conn.query_row("SELECT message_id FROM message_attachment WHERE id=2",[],|r|r.get::<_,i64>(0)).unwrap(),-1);
    let post = post_user_files(&mut conn,group.id,"key","",None,&[2,1]).unwrap();
    assert_eq!(post.attachment_list.iter().map(|f|f.id).collect::<Vec<_>>(),[2,1]);
    assert_eq!(post_user_files(&mut conn,group.id,"key","",None,&[2,1]).unwrap(),post);
    assert!(post_user_files(&mut conn,group.id,"key","",None,&[1,2]).is_err());
    assert_eq!(messages(&conn,group.id,None,10).unwrap().last(),Some(&post));
    let queued = pending_routes(&conn).unwrap();
    assert_eq!(queued.len(),1);
    assert!(queued[0].body_with_files().contains("[图片：shot.png]"));
    assert!(queued[0].attachment_list.iter().all(|f|f.attachment_content.is_none()));
    stop(&mut conn,group.id).unwrap();
    reset_context(&mut conn, group.id, &[roster[0].conversation_id]).unwrap();
    let history = messages(&conn, group.id, None, 10).unwrap();
    assert_eq!(history.iter().find(|message| message.seq == post.seq), Some(&post));
}

/// 多人点名、稍后补读、显式引用与入群界限都按当前成员的本群输入判定。
#[test]
fn test_group_attachment_member_delivery_and_isolation() {
    let mut conn = setup();
    let (group, roster) = group_with(&mut conn, &["甲","乙","丙"]);
    let (other, different) = group_with(&mut conn, &["甲"]);
    conn.execute_batch("INSERT INTO message_attachment(id,message_id,attachment_type,attachment_url,attachment_content) VALUES
        (1,-1,1,'shot.png','data:image/png;base64,AA=='),
        (2,-1,1,'next.png','data:image/png;base64,AQ=='),
        (3,-1,1,'last.png','data:image/png;base64,Ag==')").unwrap();
    let images = [3, 1, 2];
    let post = post_user_files(&mut conn,group.id,"picture","@甲 @乙",None,&images).unwrap();
    let turns = route(&mut conn,group.id,post.seq,&[roster[0].id,roster[1].id],1).unwrap();
    for id in turns {
        let Start::Run { member, attachment_ids, input, .. } = start_turn(&mut conn,id).unwrap() else { panic!() };
        assert_eq!(attachment_ids, images);
        assert!(input.contains("shot.png"));
        let mut material = attachment_ids.iter().map(|id| conn.query_row(
            "SELECT id,message_id,attachment_type,attachment_url,attachment_content FROM message_attachment WHERE id=?1",
            [id], |r| Ok(MessageAttachment {
                id: r.get(0)?, message_id: r.get(1)?, attachment_type: AttachmentType::try_from(r.get::<_,i64>(2)?)?,
                attachment_url: r.get(3)?, attachment_content: r.get(4)?, attachment_hash: None, use_vector: false, token_count: None,
            })).unwrap()).collect::<Vec<_>>();
        let written = write_turn_input(&mut conn,id,member.conversation_id,&input,None,None, &mut material).unwrap();
        assert!(material.iter().all(|file| !images.contains(&file.id)));
        let saved = conn.prepare("SELECT attachment_content FROM message_attachment WHERE message_id=?1 ORDER BY id")
            .unwrap().query_map([written], |r| r.get::<_, String>(0)).unwrap()
            .collect::<rusqlite::Result<Vec<_>>>().unwrap();
        assert_eq!(saved, ["data:image/png;base64,Ag==", "data:image/png;base64,AA==", "data:image/png;base64,AQ=="]);
        let request = crate::api::ai::conversation::build_chat_messages(&[("user".into(), input, material)]);
        let image_count = request[0].content.parts().iter().filter(|part| matches!(part,
            genai::chat::ContentPart::Binary(binary) if binary.content_type == "image/png")).count();
        assert_eq!(image_count, images.len());
        finish_turn(&mut conn,id,Outcome::Silent).unwrap();
    }
    let later = post_user(&mut conn,group.id,"later","继续讨论",None).unwrap();
    for id in route(&mut conn,group.id,later.seq,&[roster[0].id,roster[2].id],1).unwrap() {
        let Start::Run { member, attachment_ids, input, .. } = start_turn(&mut conn,id).unwrap() else { panic!() };
        if member.id == roster[2].id { assert_eq!(attachment_ids, images); } else { assert!(attachment_ids.is_empty()); }
        write_turn_input(&mut conn,id,member.conversation_id,&input,None,None, &mut []).unwrap();
        finish_turn(&mut conn,id,Outcome::Silent).unwrap();
    }
    let members = add_members(&mut conn,group.id,&[(77,"丁".into())]).unwrap();
    let new_member = members.iter().find(|m|m.assistant_id==77).unwrap();
    let quote = post_user(&mut conn,group.id,"quote","看引用",Some(post.seq)).unwrap();
    for id in route(&mut conn,group.id,quote.seq,&[new_member.id,roster[1].id],1).unwrap() {
        let Start::Run { member, attachment_ids, input, .. } = start_turn(&mut conn,id).unwrap() else { panic!() };
        if member.id == new_member.id {
            assert!(attachment_ids.is_empty() && !input.contains("shot.png"));
        } else { assert_eq!(attachment_ids, images); }
    }
    let foreign = post_user(&mut conn,other.id,"other","继续",None).unwrap();
    let id = route(&mut conn,other.id,foreign.seq,&[different[0].id],1).unwrap()[0];
    let Start::Run { attachment_ids, input, .. } = start_turn(&mut conn,id).unwrap() else { panic!() };
    assert!(attachment_ids.is_empty() && !input.contains("shot.png"));
}

/// 某个成员读图失败只结束自己的轮次；下一条普通消息仍可回复，明确引用时可重试读取。
#[test]
fn test_group_attachment_failed_member_can_continue_without_replaying_image() {
    let mut conn = setup();
    let (group, roster) = group_with(&mut conn, &["甲", "乙"]);
    conn.execute_batch("INSERT INTO message_attachment(id,message_id,attachment_type,attachment_url) VALUES(1,-1,1,'shot.png')").unwrap();
    let post = post_user_files(&mut conn, group.id, "shot", "", None, &[1]).unwrap();
    let turns = route(&mut conn, group.id, post.seq, &[roster[0].id, roster[1].id], 1).unwrap();
    start_turn(&mut conn, turns[0]).unwrap();
    finish_turn(&mut conn, turns[0], Outcome::Failed("当前模型不支持图片 shot.png".into())).unwrap();
    let last = last_message(&conn, group.id).unwrap().unwrap();
    assert!(last.kind == "error" && last.body.contains("甲") && last.body.contains("shot.png"));
    let Start::Run { attachment_ids, .. } = start_turn(&mut conn, turns[1]).unwrap() else { panic!() };
    assert_eq!(attachment_ids,[1]);
    let text = post_user(&mut conn, group.id, "text", "@甲 另一个问题", None).unwrap();
    let next = route(&mut conn, group.id, text.seq, &[roster[0].id], 1).unwrap()[0];
    let Start::Run { attachment_ids, .. } = start_turn(&mut conn, next).unwrap() else { panic!() };
    assert!(attachment_ids.is_empty());
}

#[test]
fn group_apps_receipts_follow_actual_input_and_original_audience() {
    use crate::db::group_apps::receipts;
    let mut conn=setup();
    let (g,m)=group_with(&mut conn,&["甲","乙"]);
    let mut posts=Vec::new();
    for i in 0..INPUT_MESSAGE_LIMIT+5 {
        posts.push(post_user(&mut conn,g.id,&format!("p{i}"),&format!("检查 {i}"),None).unwrap().seq);
    }
    let last=*posts.last().unwrap();
    let ids=route(&mut conn,g.id,last,&[m[0].id,m[1].id],1).unwrap();
    for (i,id) in ids.into_iter().enumerate() {
        let (_,member,_)=run(&mut conn,id);
        if i==0 {reply(&conn,member.conversation_id,"收到");finish_turn(&mut conn,id,Outcome::Reply("收到".into())).unwrap();}
        else {finish_turn(&mut conn,id,Outcome::Failed("启动失败".into())).unwrap();}
    }
    let status=receipts(&conn,g.id,last).unwrap();
    assert_eq!(status.len(),2);
    assert_eq!(status[0]["confirmed"],true);
    assert_eq!(status[1]["confirmed"],false);
    assert!(receipts(&conn,g.id,posts[0]).unwrap().iter().all(|r|r["confirmed"]==false));
    remove_member(&mut conn,g.id,m[1].id,"乙离开").unwrap();
    insert_member(&conn,&get(&conn,g.id).unwrap(),99,"丙").unwrap();
    assert_eq!(receipts(&conn,g.id,last).unwrap(),status);
}

#[test]
fn group_apps_marks_are_unique_and_belong_to_the_group() {
    use crate::db::group_apps as records;
    let mut conn=setup();
    let (g,_)=group_with(&mut conn,&["甲"]);
    let (other,_)=group_with(&mut conn,&["乙"]);
    let msg=post_user(&mut conn,g.id,"once","精华原文",None).unwrap();
    let (post,uid)=records::post(&conn,g.id,msg.seq).unwrap();
    let tx=conn.transaction().unwrap();
    for _ in 0..2 {records::put(&tx,g.id,"stars","@markers",&uid,Some(post),Some(&serde_json::json!(true))).unwrap();}
    let rows=records::list(&tx,g.id,"stars").unwrap();
    assert_eq!(rows.len(),1);
    assert_eq!(rows[0].seq,Some(msg.seq));
    assert_eq!(rows[0].excerpt.as_deref(),Some("精华原文"));
    assert!(records::list(&tx,other.id,"stars").unwrap().is_empty());
    records::put(&tx,g.id,"stars","@markers",&uid,Some(post),None).unwrap();
    assert!(records::list(&tx,g.id,"stars").unwrap().is_empty());
    tx.commit().unwrap();
}
