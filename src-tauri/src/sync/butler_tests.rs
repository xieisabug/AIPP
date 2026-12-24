use super::*;
use crate::db::butler_group as group;

#[test]
fn test_legacy_appearance_migration_retains_offline_edit_without_adopting_foreign_ids() {
    for (writer, expected) in [("local-device", Some("new-avatar")), ("other-device", None)] {
        let device = Device::new();
        let key = "butler_appearance_42";
        let object = "legacy-avatar-object";
        device.db.execute_batch("INSERT INTO assistant(id,name) VALUES(42,'Local assistant');
            CREATE TABLE assistant_appearance_foreign_legacy(key TEXT PRIMARY KEY);").unwrap();
        let confirmed: PullChange = serde_json::from_value(json!({
            "seq": 10, "event_id": "legacy-avatar-write", "device_id": writer,
            "object_type": "system.feature_config", "object_id": object, "operation": "upsert",
            "version": 1, "payload": {"fields": {"value": "old-avatar"}, "refs": {}},
            "deleted_at": null, "created_at": "now"
        })).unwrap();
        let local = legacy_appearance_written_here(&confirmed, 10, object, "local-device");
        migrate_legacy_appearance(&device.db, 42, key, "new-avatar", local).unwrap();
        let value: Option<String> = device.db.query_row(
            "SELECT value FROM assistant_appearance WHERE assistant_id=42", [], |r| r.get(0),
        ).optional().unwrap();
        assert_eq!(value.as_deref(), expected);
        let hidden: bool = device.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM assistant_appearance_foreign_legacy WHERE key=?1)", [key], |r| r.get(0),
        ).unwrap();
        assert_eq!(hidden, expected.is_none());
        let changes = device.changes();
        let uploaded = changes.iter().find(|change| change.object_type == "assistant.appearance");
        assert_eq!(
            uploaded.and_then(|change| change.payload.as_ref())
                .and_then(|payload| payload.pointer("/fields/value")).and_then(JsonValue::as_str),
            expected,
        );
        if let Some(uploaded) = uploaded {
            let parent = changes.iter().find(|change| change.object_type == "assistant").unwrap();
            assert_eq!(
                uploaded.payload.as_ref().unwrap().pointer("/refs/assistant_id").and_then(JsonValue::as_str),
                Some(parent.object_id.as_str()),
            );
        }
    }
}

struct Device {
    db: Connection,
    sync: Connection,
}

#[test]
fn test_proactive_item_and_night_queue_map_to_receiver_source() {
    let source=Device::new();
    let target=Device::new();
    source.db.execute_batch("INSERT INTO assistant(id,name) VALUES(72,'A');
        INSERT INTO conversation(id,name,assistant_id,conversation_kind) VALUES(41,'私聊',72,'butler_contact');
        INSERT INTO message(id,conversation_id,message_type,content) VALUES(83,41,'user','下周提醒我');
        INSERT INTO butler_proactive_item(id,uuid,kind,title,source_conversation_id,source_message_id,owner_assistant_id,updated_at)
        VALUES(64,'stable-item','open_loop','复查',41,83,72,1);
        INSERT INTO butler_proactive_source(uuid,item_id,conversation_id,message_id,quote)
        VALUES('stable-reference',64,41,83,'下周提醒我');
        INSERT INTO butler_proactive_delivery_queue(occurrence_key,item_id,occurrence,stage,deliver_after)
        VALUES('stable-occurrence',64,'2026-11-23','due',1234);").unwrap();
    let mut changes=source.changes();
    for kind in ["conversation.proactive_item","conversation.proactive_occurrence","conversation.proactive_source"] {
        assert!(changes.iter().any(|c|c.object_type==kind),"missing outgoing {kind}");
    }
    changes.reverse();
    target.receive(&changes);
    let result:(String,String,String,i64)=target.db.query_row("SELECT a.name,m.content,q.status,i.id FROM butler_proactive_item i
        JOIN assistant a ON a.id=i.owner_assistant_id JOIN message m ON m.id=i.source_message_id AND m.conversation_id=i.source_conversation_id
        JOIN butler_proactive_delivery_queue q ON q.item_id=i.id WHERE i.uuid='stable-item' AND q.occurrence_key='stable-occurrence'",[],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!((&result.0[..],&result.1[..],&result.2[..]),("A","下周提醒我","queued"));
    assert_ne!(result.3,64);
    let valid:bool=target.db.query_row("SELECT EXISTS(SELECT 1 FROM butler_proactive_source s
        JOIN message m ON m.id=s.message_id AND m.conversation_id=s.conversation_id AND m.content=s.quote
        WHERE s.uuid='stable-reference' AND s.item_id=?1)",[result.3],|r|r.get(0)).unwrap();
    assert!(valid);
}

impl Device {
    fn new() -> Self {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE assistant(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
            CREATE TABLE assistant_appearance(id INTEGER PRIMARY KEY,assistant_id INTEGER UNIQUE,value TEXT);
            CREATE TABLE conversation(id INTEGER PRIMARY KEY,name TEXT,assistant_id INTEGER,created_time TEXT,updated_time TEXT,
                conversation_kind TEXT,parent_butler_conversation_id INTEGER,is_hidden_from_normal_chat_list INTEGER);
            CREATE TABLE message(id INTEGER PRIMARY KEY, conversation_id INTEGER,message_type TEXT,content TEXT,finish_time TEXT,metadata_json TEXT,
                created_time TEXT,token_count INTEGER,input_token_count INTEGER,output_token_count INTEGER);
            CREATE TABLE message_attachment(id INTEGER PRIMARY KEY,message_id INTEGER,attachment_type INTEGER,attachment_url TEXT,attachment_content TEXT,attachment_hash TEXT);
            ").unwrap();
        db.execute_batch("CREATE TABLE assistant_skill_config(id INTEGER PRIMARY KEY, assistant_id INTEGER,skill_identifier TEXT,is_enabled INTEGER,priority INTEGER,created_time TEXT,UNIQUE(assistant_id,skill_identifier));
            CREATE TABLE assistant_prompt(id INTEGER PRIMARY KEY, assistant_id INTEGER,prompt TEXT);
            CREATE TABLE assistant_prompt_param(id INTEGER PRIMARY KEY,assistant_id INTEGER,assistant_prompt_id INTEGER,param_name TEXT,param_type TEXT,param_value TEXT);
            CREATE TABLE butler_main_state(id INTEGER PRIMARY KEY,slot TEXT UNIQUE,butler_conversation_id INTEGER);
            ALTER TABLE message ADD COLUMN parent_id INTEGER;").unwrap();
        crate::db::butler_goal::schema(&db).unwrap();
        crate::db::butler_memory::schema(&db).unwrap();
        db.execute_batch(include_str!("../proactive/schema.sql")).unwrap();
        crate::db::conversation_db::create_assistant_revision_schema(&db).unwrap();
        group::schema(&db).unwrap();
        let sync = Connection::open_in_memory().unwrap();
        sync.execute_batch(SYNC_SCHEMA_SQL).unwrap();
        Self { db, sync }
    }

    fn changes(&self) -> Vec<PullChange> {
        let mut changes = Vec::new();
        for spec in super::super::specs().into_iter().filter(|spec| {
            matches!(
                spec.object_type,
                "assistant"
                    | "assistant.appearance"
                    | "assistant.skill"
                    | "assistant.prompt"
                    | "assistant.prompt_param"
                    | "conversation.butler_main"
                    | "conversation.butler_goal"
                    | "conversation.butler_memory"
                    | "conversation.butler_memory_source"
                    | "conversation.proactive_item"
                    | "conversation.proactive_occurrence"
                    | "conversation.proactive_source"
                    | "conversation"
                    | "conversation.message"
                    | "conversation.message_attachment"
                    | "conversation.group_member"
                    | "conversation.group_message"
                    | "conversation.group_turn"
                    | "conversation.read_reply"
                    | "conversation.read_group_reply"
                    | "conversation.group_reaction"
                    | "conversation.group_emoji"
                    | "conversation.group_app_record"
                    | "conversation.group_app_receipt"
            )
        }) {
            let (snapshots, _) = read_local_snapshots_from_db(
                &self.db,
                &spec,
                &self.sync,
                &mut DanglingFkScanReport::default(),
                |kind, id| {
                    let parent =
                        super::super::specs().into_iter().find(|s| s.object_type == kind).unwrap();
                    row_exists_by_id(&self.db, &parent, id)
                },
            )
            .unwrap();
            for row in snapshots {
                let payload = serde_json::from_str(&row.payload_json).unwrap();
                changes.push(PullChange {
                    seq: changes.len() as i64 + 1,
                    event_id: Uuid::new_v4().to_string(),
                    device_id: "source".into(),
                    object_type: row.object_type,
                    object_id: row.object_id,
                    operation: "upsert".into(),
                    version: 1,
                    payload: Some(payload),
                    deleted_at: None,
                    created_at: now_string(),
                });
            }
        }
        changes
    }

    fn receive(&self, changes: &[PullChange]) {
        apply_pull_page(&self.sync, changes, |change| {
            let spec = super::super::specs()
                .into_iter()
                .find(|s| s.object_type == change.object_type)
                .unwrap();
            apply_change_to_db(&self.sync, &self.db, &spec, change, "receiver", |_| Ok(()))
        })
        .unwrap();
        let error: Option<String> = self
            .sync
            .query_row("SELECT error FROM sync_dead_letter LIMIT 1", [], |r| r.get(0))
            .optional()
            .unwrap();
        assert_eq!(error, None);
    }
}

#[test]
fn test_webhook_history_sync_preserves_hidden_run_and_private_reply() {
    let source = Device::new();
    let target = Device::new();
    for device in [&source, &target] {
        device.db.execute_batch("ALTER TABLE conversation ADD COLUMN channel_source TEXT;
            ALTER TABLE conversation ADD COLUMN source_task_title TEXT;").unwrap();
    }
    source.db.execute_batch("INSERT INTO assistant VALUES(72,'CI');
        INSERT INTO conversation(id,name,assistant_id,conversation_kind,is_hidden_from_normal_chat_list,channel_source,source_task_title)
        VALUES(41,'流水线',72,'scheduled_run',1,'webhook','webhook:evt'),
              (42,'私聊',72,'butler_contact',1,NULL,NULL);
        INSERT INTO message(id,conversation_id,message_type,content,finish_time)
        VALUES(1,41,'user','pipeline-123',NULL),(2,41,'response','检查完成','done'),
              (3,42,'response','结果已送达','done'),(4,41,'response','未完成',NULL);").unwrap();
    let changes = source.changes();
    target.receive(&changes);
    target.receive(&changes);
    let count = |condition: &str| target.db.query_row(
        &format!("SELECT count(*) FROM message m JOIN conversation c ON c.id=m.conversation_id WHERE {condition}"),
        [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("c.conversation_kind='scheduled_run' AND c.channel_source='webhook'
        AND c.source_task_title='webhook:evt' AND c.is_hidden_from_normal_chat_list=1
        AND m.content IN ('pipeline-123','检查完成')"), 2);
    assert_eq!(count("c.conversation_kind='butler_contact' AND m.content='结果已送达'"), 1);
    assert_eq!(count("m.content='未完成'"), 0);
}

#[test]
fn test_reset_history_sync_resolves_uuid_after_local_id_remap() {
    let source = Device::new();
    let target = Device::new();
    for device in [&source, &target] {
        crate::db::conversation_identity::initialize(&device.db, None).unwrap();
        crate::db::butler_contact::initialize(&device.db).unwrap();
    }
    source.db.execute_batch("INSERT INTO assistant VALUES(1,'写作');
        INSERT INTO conversation(id,name,assistant_id,conversation_kind,created_time) VALUES
        (1,'旧',1,'butler_contact_archive','2026-12-01'),(2,'当前',1,'butler_contact','2026-12-07');").unwrap();
    crate::db::butler_reset_history::link(&source.db, 2, 1).unwrap();
    target.db.execute("INSERT INTO conversation(id,name,conversation_kind) VALUES(55,'其他','normal')", []).unwrap();
    let mut changes = source.changes();
    changes.reverse();
    target.receive(&changes);
    let id = |name: &str| target.db.query_row("SELECT id FROM conversation WHERE name=?1", [name], |r| r.get::<_,i64>(0)).unwrap();
    assert_ne!(id("旧"), 1);
    assert!(crate::db::butler_reset_history::contains(&target.db, id("当前"), id("旧")).unwrap());
}

#[test]
fn test_contact_recovery_sync_uses_uuid_for_ties_and_preserves_unread_source() {
    let source = Device::new();
    let target = Device::new();
    for device in [&source, &target] {
        crate::db::conversation_identity::initialize(&device.db, None).unwrap();
        crate::db::butler_contact::initialize(&device.db).unwrap();
    }
    source.db.execute_batch("INSERT INTO assistant VALUES(1,'快速使用助手');
        INSERT INTO conversation(id,name,assistant_id,conversation_kind,created_time)
        VALUES (1,'保留',1,'butler_contact','2026-12-07'), (2,'归档',1,'butler_contact','2026-12-07');
        UPDATE conversation_identity SET uuid='ffffffff-ffff-4fff-8fff-ffffffffffff' WHERE conversation_id=1;
        UPDATE conversation_identity SET uuid='00000000-0000-4000-8000-000000000001' WHERE conversation_id=2;
        INSERT INTO message(id,conversation_id,message_type,content,finish_time) VALUES(12,2,'response','新闻','now');").unwrap();
    target.db.execute("INSERT INTO conversation(id,name,conversation_kind) VALUES(55,'其他','normal')", []).unwrap();
    target.receive(&source.changes());
    let verify = |device: &Device| {
        let id = crate::db::butler_contact::current(&device.db, 1).unwrap().unwrap();
        assert_eq!(crate::db::conversation_identity::get(&device.db, id).unwrap(), "ffffffff-ffff-4fff-8fff-ffffffffffff");
        let archived: i64 = device.db.query_row("SELECT c.id FROM conversation c JOIN message m ON c.id=m.conversation_id
            WHERE c.recovered_contact=1 AND c.conversation_kind='butler_contact_archive' AND m.content='新闻'", [], |r| r.get(0)).unwrap();
        assert_ne!(id, archived);
    };
    verify(&target);
    crate::db::butler_contact::initialize(&source.db).unwrap();
    let fresh = Device::new();
    crate::db::conversation_identity::initialize(&fresh.db, None).unwrap();
    crate::db::butler_contact::initialize(&fresh.db).unwrap();
    fresh.receive(&source.changes());
    verify(&fresh);
}

#[test]
fn group_apps_sync_marks_audience_and_local_message_position() {
    use crate::db::group_apps as apps;
    let mut a=Device::new();
    let b=Device::new();
    a.db.execute("INSERT INTO assistant VALUES(17,'研发')",[]).unwrap();
    b.db.execute("INSERT INTO assistant VALUES(17,'其他')",[]).unwrap();
    b.db.execute("INSERT INTO conversation(id,name,conversation_kind) VALUES(88,'其他','normal')",[]).unwrap();
    let group=group::create(&mut a.db,"计划",&[(17,"研发".into())]).unwrap();
    let msg=group::post_user(&mut a.db,group.id,"question","原话",None).unwrap();
    let (post,uid)=apps::post(&a.db,group.id,msg.seq).unwrap();
    apps::put(&a.db,group.id,"stars","@enabled","",None,Some(&json!(true))).unwrap();
    apps::put(&a.db,group.id,"stars","@markers",&uid,Some(post),Some(&json!(true))).unwrap();
    let mut changes=a.changes();
    changes.reverse();
    b.receive(&changes);
    b.receive(&changes);
    let local=group::list(&b.db).unwrap().remove(0);
    assert_ne!(local.id,group.id);
    assert!(apps::enabled(&b.db,local.id,"stars").unwrap());
    let marks=apps::list(&b.db,local.id,"stars").unwrap();
    assert_eq!(marks.len(),1);
    assert_eq!(marks[0].message_uid.as_deref(),Some(uid.as_str()));
    let receipts=apps::receipts(&b.db,local.id,marks[0].seq.unwrap()).unwrap();
    assert_eq!(receipts,vec![json!({"name":"研发","confirmed":false})]);
    assert!(!group::has_pending_route(&b.db,local.id).unwrap());
}

#[test]
fn test_group_reaction_concurrent_devices_and_out_of_order_removal() {
    use crate::db::butler_group_reactions as reactions;
    let mut a = Device::new();
    let mut b = Device::new();
    a.db.execute("INSERT INTO assistant VALUES(13,'设计助手')", []).unwrap();
    let group = group::create(&mut a.db, "评审", &[(13, "设计助手".into())]).unwrap();
    let post = group::post_user(&mut a.db, group.id, "post", "请评审", None).unwrap();
    use base64::{engine::general_purpose::STANDARD, Engine};
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(8,8).write_to(&mut bytes,image::ImageFormat::Png).unwrap();
    let asset = reactions::save_asset(&mut a.db,"猫探头",&format!("data:image/png;base64,{}",STANDARD.encode(bytes.into_inner()))).unwrap();
    b.db.execute("INSERT INTO conversation(id,name,conversation_kind) VALUES(42,'其他','normal')", []).unwrap();
    b.receive(&a.changes());
    let other = group::list(&b.db).unwrap().remove(0);
    let imported = reactions::assets(&b.db).unwrap().remove(0);
    assert_eq!((&imported.key,&imported.name,&imported.image),(&asset.key,&asset.name,&asset.image));
    let seq = group::messages(&b.db, other.id, None, 10).unwrap().last().unwrap().seq;
    assert_ne!(other.id, group.id);
    reactions::set_user(&mut a.db, group.id, post.seq, "👍", true).unwrap();
    reactions::set_user(&mut b.db, other.id, seq, "👍", true).unwrap();
    let changes = |device: &Device| device.changes().into_iter()
        .filter(|c| c.object_type == reactions::SYNC_TYPE).collect::<Vec<_>>();
    let first = changes(&a);
    a.receive(&changes(&b));
    b.receive(&first);
    assert_eq!(reactions::details(&a.db,group.id,post.seq).unwrap().len(), 1);
    assert_eq!(reactions::details(&b.db,other.id,seq).unwrap().len(), 1);
    reactions::set_user(&mut b.db, other.id, seq, "👍", false).unwrap();
    let mut updates = changes(&b);
    updates.reverse();
    a.receive(&updates);
    a.receive(&first);
    assert!(reactions::details(&a.db,group.id,post.seq).unwrap().is_empty());
    assert!(!group::has_pending_route(&b.db,other.id).unwrap());
}

#[test]
fn test_group_history_appearance_and_read_receipts_survive_device_id_remap() {
    let mut source = Device::new();
    source
        .db
        .execute_batch(
            "INSERT INTO assistant VALUES(17,'Writer');
        INSERT INTO assistant_appearance VALUES(3,17,'beret');",
        )
        .unwrap();
    let room = group::create(&mut source.db, "Design", &[(17, "Writer".into())]).unwrap();
    let m = group::active_members(&source.db, room.id).unwrap().remove(0);
    let question = group::post_user(&mut source.db, room.id, "request", "Question", None).unwrap();
    source.db.execute("INSERT INTO message(id,conversation_id,message_type,content,finish_time) VALUES(75,?1,'response','Answer','now')",[m.conversation_id]).unwrap();
    source.db.execute("INSERT INTO butler_chat_group_message(group_id,seq,sender_member,sender_assistant,sender_name,kind,body,reply_to,source_conversation_id,source_message_id)
        VALUES(?1,?2,?3,17,'Writer','message','Answer',?4,?5,75)",params![room.id,question.seq+1,m.id,question.seq,m.conversation_id]).unwrap();
    source.db.execute_batch("INSERT INTO butler_read_reply(message_id) VALUES(75);
        INSERT INTO butler_read_group_reply(message_id) SELECT id FROM butler_chat_group_message WHERE body='Answer';").unwrap();
    let target = Device::new();
    target
        .db
        .execute_batch(
            "INSERT INTO assistant VALUES(17,'Different');
        INSERT INTO conversation(id,name,conversation_kind) VALUES(88,'other','normal');
        INSERT INTO message(id,conversation_id,message_type,content,finish_time) VALUES(75,88,'response','Other unread','now');",
        )
        .unwrap();
    source.db.execute("INSERT INTO butler_chat_group_turn(group_id,member_id,trigger_seq,origin_seq,input_message_id,reply_seq,state)
        VALUES(?1,?2,?3,?3,75,?4,'done')",params![room.id,m.id,question.seq,question.seq+1]).unwrap();
    let mut changes = source.changes();
    changes.reverse();
    target.receive(&changes);
    let local_conversation: i64 = target
        .db
        .query_row("SELECT conversation_id FROM butler_chat_group_member LIMIT 1", [], |r| r.get(0))
        .unwrap();
    target.db.execute("INSERT INTO message(conversation_id,message_type,content,finish_time) VALUES(?1,'response','Offline reply','now')",[local_conversation]).unwrap();
    let offline_reply = target.db.last_insert_rowid();
    target.receive(&changes);
    let offline_read: bool = target
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM butler_read_reply WHERE message_id=?1)",
            [offline_reply],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!offline_read);
    let room = group::list(&target.db).unwrap().remove(0);
    let member = group::active_members(&target.db, room.id).unwrap().remove(0);
    assert_ne!(member.assistant_id, 17);
    let appearance: String = target
        .db
        .query_row(
            "SELECT value FROM assistant_appearance WHERE assistant_id=?1",
            [member.assistant_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(appearance, "beret");
    let msgs = group::messages(&target.db, room.id, None, 20).unwrap();
    let reply = msgs.iter().find(|m| m.body == "Answer").unwrap();
    assert_eq!(reply.reply_to, Some(question.seq));
    assert_eq!(reply.sender_member, Some(member.id));
    assert_eq!(reply.source_conversation_id, Some(member.conversation_id));
    assert_eq!(group::interaction_turns(&target.db, room.id).unwrap().len(), 1);
    assert!(group::pending_routes(&target.db).unwrap().is_empty());
    let read: i64 =
        target.db.query_row("SELECT message_id FROM butler_read_reply", [], |r| r.get(0)).unwrap();
    assert_eq!(Some(read), reply.source_message_id);
    assert_ne!(read, 75);
    let group_read: String = target.db.query_row("SELECT body FROM butler_read_group_reply r JOIN butler_chat_group_message m ON m.id=r.message_id",[],|r|r.get(0)).unwrap();
    assert_eq!(group_read, "Answer");
}

#[test]
fn test_pulled_inactive_group_membership_cancels_local_open_turns() {
    for case in ["inactive", "duplicate_invitation", "raw_tombstone"] {
        let mut source = Device::new();
        let mut target = Device::new();
        source.db.execute_batch("INSERT INTO assistant VALUES(17,'Writer'),(18,'Reviewer');").unwrap();
        let room = group::create(&mut source.db, "Design", &[(17, "Writer".into()), (18, "Reviewer".into())]).unwrap();
        let writer = group::active_members(&source.db, room.id).unwrap().into_iter().find(|m| m.name == "Writer").unwrap();
        let initial = source.changes();
        let writer_snapshot = initial.iter().find(|change| {
            change.object_type == "conversation.group_member"
                && change.payload.as_ref().and_then(|p| p.pointer("/fields/name")).and_then(JsonValue::as_str) == Some("Writer")
        }).unwrap();
        target.receive(&initial);
        let room_on_target = group::list(&target.db).unwrap().remove(0);
        let members = group::active_members(&target.db, room_on_target.id).unwrap();
        let target_writer = members.iter().find(|m| m.name == "Writer").unwrap();
        let target_reviewer = members.iter().find(|m| m.name == "Reviewer").unwrap();
        let prompt = group::post_user(&mut target.db, room_on_target.id, "queued", "Question", None).unwrap();
        let turns = group::route(&mut target.db, room_on_target.id, prompt.seq, &[target_writer.id, target_reviewer.id], 1).unwrap();
        let running = turns.iter().copied().find(|id| group::turn(&target.db, *id).unwrap().member_id == target_writer.id).unwrap();
        let unrelated = turns.into_iter().find(|id| *id != running).unwrap();
        target.db.execute("UPDATE butler_chat_group_turn SET state='running' WHERE id=?1", [running]).unwrap();
        target.db.execute("INSERT INTO butler_chat_group_turn(group_id,member_id,trigger_seq,origin_seq,state)
            VALUES(?1,?2,?3,?3,'queued')", params![room_on_target.id,target_writer.id,prompt.seq]).unwrap();
        let queued = target.db.last_insert_rowid();

        // An older, unmapped alias for the same member conversation must be
        // discarded before its newer-looking join position can displace the writer.
        let mut stale = writer_snapshot.clone();
        stale.seq -= 1;
        stale.event_id = Uuid::new_v4().to_string();
        stale.object_id = Uuid::new_v4().to_string();
        let stale_payload = stale.payload.as_mut().unwrap();
        stale_payload["fields"]["joined_after"] = json!(20);
        stale_payload["refs"]["joined_after"] = json!("0123456789abcdef0123456789abcdef");
        target.receive(&[stale]);
        assert!(group::member(&target.db, target_writer.id).unwrap().active);
        assert_eq!(group::turn(&target.db, running).unwrap().state, "running");
        assert_eq!(group::turn(&target.db, queued).unwrap().state, "queued");

        if case == "raw_tombstone" {
            let mut tombstone = writer_snapshot.clone();
            tombstone.seq = initial.len() as i64 + 1;
            tombstone.event_id = Uuid::new_v4().to_string();
            tombstone.operation = "delete".into();
            tombstone.version += 1;
            tombstone.payload = None;
            tombstone.deleted_at = Some(now_string());
            target.receive(&[tombstone]);
            assert!(group::member(&target.db, target_writer.id).is_err());
            assert!(group::turn(&target.db, running).is_err());
            assert!(group::turn(&target.db, queued).is_err());
            assert_eq!(group::turn(&target.db, unrelated).unwrap().state, "queued");
            assert!(group::finish_turn(&mut target.db, running, group::Outcome::Reply("Late reply".into())).is_err());
            assert!(group::messages(&target.db, room_on_target.id, None, 50).unwrap().iter().all(|message| message.body != "Late reply"));
            continue;
        }

        let duplicate_invitation = case == "duplicate_invitation";
        group::remove_member(&mut source.db, room.id, writer.id, "Writer removed").unwrap();
        if duplicate_invitation {
            group::add_members(&mut source.db, room.id, &[(17, "Writer".into())]).unwrap();
        }
        let initial_ids = initial.iter().map(|change| change.object_id.as_str()).collect::<std::collections::HashSet<_>>();
        let mut changes = source.changes().into_iter().filter(|change| {
            if duplicate_invitation {
                // Apply a winning invitation while the previous membership is still active locally.
                !initial_ids.contains(change.object_id.as_str())
            } else {
                change.object_type == "conversation.group_member"
                    && change.payload.as_ref().and_then(|v| v.pointer("/fields/active")).and_then(JsonValue::as_i64) == Some(0)
            }
        }).collect::<Vec<_>>();
        assert!(!changes.is_empty());
        for (idx, change) in changes.iter_mut().enumerate() {
            change.seq = initial.len() as i64 + idx as i64 + 1;
            if !duplicate_invitation { change.version = 2; }
        }
        target.receive(&changes);
        assert!(!group::member(&target.db, target_writer.id).unwrap().active);
        assert_eq!(group::turn(&target.db, running).unwrap().state, "cancelled");
        assert_eq!(group::turn(&target.db, queued).unwrap().state, "cancelled");
        assert_eq!(group::turn(&target.db, unrelated).unwrap().state, "queued");
        assert!(group::finish_turn(&mut target.db, running, group::Outcome::Reply("Late reply".into())).unwrap().is_none());
        assert!(group::messages(&target.db, room_on_target.id, None, 50).unwrap().iter().all(|message| message.body != "Late reply"));
    }
}

#[test]
fn test_offline_positions_keep_both_messages_and_their_own_reply_targets() {
    let mut device = Device::new();
    let room = group::create(&mut device.db, "Group", &[(17, "Writer".into())]).unwrap();
    let first = group::post_user(&mut device.db, room.id, "first", "Local post", None).unwrap();
    let mut fields =
        Map::from_iter([("group_id".into(), json!(room.id)), ("seq".into(), json!(first.seq))]);
    let mut source_refs = Map::new();
    encode_positions(&device.db, "conversation.group_message", &mut fields, &mut source_refs)
        .unwrap();
    let collision = Map::from_iter([("seq".into(), json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"))]);
    decode_positions(&device.db, "conversation.group_message", &mut fields, &collision).unwrap();
    let second = fields["seq"].as_i64().unwrap();
    assert_ne!(second, first.seq);
    device.db.execute("INSERT INTO butler_chat_group_message(group_id,seq,sender_name,kind,body) VALUES(?1,?2,'Other','message','Remote post')",params![room.id,second]).unwrap();
    for (refs, expected) in [(&source_refs, first.seq), (&collision, second)] {
        let mut quote = Map::from_iter([
            ("group_id".into(), json!(room.id)),
            ("reply_to".into(), json!(first.seq)),
        ]);
        let wire = Map::from_iter([("reply_to".into(), refs["seq"].clone())]);
        decode_positions(&device.db, "conversation.group_message", &mut quote, &wire).unwrap();
        assert_eq!(quote["reply_to"], expected);
        let mut encoded = Map::new();
        encode_positions(&device.db, "conversation.group_message", &mut quote, &mut encoded)
            .unwrap();
        assert_eq!(encoded, wire);
        assert_eq!(quote["reply_to"], first.seq);
    }
}

#[test]
fn test_upgrade_composite_message_key_preserves_old_quotes_and_allocates_new_ids() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE conversation(id INTEGER PRIMARY KEY,name TEXT,conversation_kind TEXT);
        CREATE TABLE message(id INTEGER PRIMARY KEY);
        CREATE TABLE butler_chat_group_message(
            group_id INTEGER,seq INTEGER,sender_member INTEGER,sender_assistant INTEGER,sender_name TEXT,
            kind TEXT,body TEXT,reply_to INTEGER,request_key TEXT,route_state TEXT,created_at TEXT,
            PRIMARY KEY(group_id,seq));
        INSERT INTO conversation VALUES(5,'Studio','butler_group');
        INSERT INTO butler_chat_group_message(group_id,seq,sender_name,kind,body,created_at)
            VALUES(5,1,'User','message','First','2025-01-01');
        INSERT INTO butler_chat_group_message(group_id,seq,sender_name,kind,body,reply_to,created_at)
            VALUES(5,2,'User','message','Second',1,'2025-01-02');
        CREATE TABLE butler_chat_group(id INTEGER PRIMARY KEY,name TEXT,seq INTEGER,created_at TEXT,updated_at TEXT);
        INSERT INTO butler_chat_group VALUES(5,'Studio',2,'2025-01-01','2025-01-02');").unwrap();
    group::schema(&conn).unwrap();
    group::schema(&conn).unwrap();
    let (rows, unique_ids, quote): (i64, i64, i64) = conn
        .query_row(
            "SELECT count(*),count(DISTINCT id),max(reply_to) FROM butler_chat_group_message",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((rows, unique_ids, quote), (2, 2, 1));
    let mapped: i64 = conn.query_row("SELECT count(DISTINCT uid) FROM butler_group_position WHERE group_id=5 AND wire_seq=local_seq",[],|r|r.get(0)).unwrap();
    assert_eq!(mapped, 2);
}

#[test]
fn test_settings_memory_current_main_and_goal_follow_portable_parents() {
    use crate::db::{butler_goal as goal, butler_memory as memory};
    let mut a = Device::new();
    a.db.execute_batch("INSERT INTO assistant VALUES(17,'Writer');
        INSERT INTO assistant_prompt VALUES(18,17,'Welcome {{name}}');
        INSERT INTO assistant_prompt_param VALUES(19,17,18,'name','string','Alice');
        INSERT INTO assistant_skill_config VALUES(3,17,'agents:design',0,4,'now');
        INSERT INTO conversation(id,name,assistant_id,conversation_kind) VALUES(12,'Current',17,'butler_main'),(13,'Archived',17,'butler_main');
        INSERT INTO butler_main_state VALUES(1,'default',12);").unwrap();
    goal::apply(&a.db, 12, "replace", "Write").unwrap();
    let room = group::create(&mut a.db, "Group", &[(17, "Writer".into())]).unwrap();
    let post = group::post_user(&mut a.db, room.id, "anchor", "Remember", None).unwrap();
    let group_memory = memory::remember(
        &a.db,
        memory::Scope::Group(room.id),
        "Team",
        Some(memory::Source::GroupMessage { group: room.id, seq: post.seq }),
        Some(17),
    )
    .unwrap()
    .0;
    memory::remember(&a.db, memory::Scope::Assistant(17), "Private", None, Some(17)).unwrap();
    memory::remember(&a.db, memory::Scope::Global, "Global", None, None).unwrap();
    let b = Device::new();
    b.db.execute_batch(
        "INSERT INTO assistant VALUES(17,'Other');
        INSERT INTO assistant_prompt VALUES(18,17,'Unrelated');
        INSERT INTO conversation(id,name,conversation_kind) VALUES(99,'Old main','butler_main');
        INSERT INTO butler_main_state VALUES(4,'default',99);",
    )
    .unwrap();
    memory::remember(&b.db, memory::Scope::Assistant(17), "Unrelated", None, None).unwrap();
    let mut changes = a.changes();
    changes.reverse();
    b.receive(&changes);
    let writer: i64 =
        b.db.query_row("SELECT id FROM assistant WHERE name='Writer'", [], |r| r.get(0)).unwrap();
    let room_b = group::list(&b.db).unwrap().remove(0);
    assert_ne!(writer, 17);
    let configured:(String,i64,i64)=b.db.query_row("SELECT skill_identifier,is_enabled,priority FROM assistant_skill_config WHERE assistant_id=?1",[writer],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(configured, ("agents:design".into(), 0, 4));
    let param:String=b.db.query_row("SELECT p.param_value FROM assistant_prompt_param p JOIN assistant_prompt t ON t.id=p.assistant_prompt_id WHERE t.prompt='Welcome {{name}}' AND t.assistant_id=p.assistant_id AND p.assistant_id=?1",[writer],|r|r.get(0)).unwrap();
    assert_eq!(param, "Alice");
    let viewer = memory::Viewer::Group(room_b.id);
    let rows = memory::all_by_recency(&b.db, viewer).unwrap();
    assert_eq!(rows.len(), 2);
    let team = rows.iter().find(|r| r.content == "Team").unwrap();
    assert_eq!(team.uuid, group_memory.uuid);
    assert_eq!(team.author_assistant_id, Some(writer));
    assert_eq!(team.source_group_id, Some(room_b.id));
    assert_eq!(
        group::messages(&b.db, room_b.id, None, 20)
            .unwrap()
            .iter()
            .find(|m| Some(m.seq) == team.source_group_seq)
            .unwrap()
            .body,
        "Remember"
    );
    assert!(memory::all_by_recency(&b.db, memory::Viewer::Assistant(writer))
        .unwrap()
        .iter()
        .any(|x| x.content == "Private"));
    let main: i64 =
        b.db.query_row(
            "SELECT butler_conversation_id FROM butler_main_state WHERE slot='default'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(main, 12);
    assert_eq!(goal::current(&b.db, main).unwrap().unwrap().text, "Write");
    goal::apply(&b.db, main, "replace", "Local work").unwrap();
    let old = goal::current_revision(&b.db, main).unwrap().unwrap();
    goal::apply(&a.db, 12, "stop", "").unwrap();
    a.db.execute("UPDATE butler_main_state SET butler_conversation_id=13", []).unwrap();
    a.db.execute(
        "UPDATE butler_memory SET content='Updated team',revision=revision+1 WHERE id=?1",
        [group_memory.id],
    )
    .unwrap();
    a.db.execute_batch(
        "UPDATE assistant_skill_config SET is_enabled=1, priority=2;
        UPDATE assistant_prompt_param SET param_value='Bob';",
    )
    .unwrap();
    let mut updates = a.changes();
    for change in &mut updates {
        change.version = 2;
        change.seq += 1000;
    }
    b.receive(&updates);
    b.receive(&updates);
    let config: (i64, i64) =
        b.db.query_row(
            "SELECT is_enabled,priority FROM assistant_skill_config WHERE assistant_id=?1",
            [writer],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(config, (1, 2));
    assert_eq!(
        b.db.query_row(
            "SELECT param_value FROM assistant_prompt_param WHERE assistant_id=?1",
            [writer],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "Bob"
    );
    assert!(memory::all_by_recency(&b.db, viewer)
        .unwrap()
        .iter()
        .any(|m| m.content == "Updated team" && m.revision == 2));
    let stopped = goal::current(&b.db, main).unwrap().unwrap();
    assert!(stopped.stopped && stopped.revision > old);
    assert!(goal::assert_current(&b.db, main, old).is_err());
    let name:String=b.db.query_row("SELECT c.name FROM butler_main_state s JOIN conversation c ON c.id=s.butler_conversation_id",[],|r|r.get(0)).unwrap();
    assert_eq!(name, "Archived");
    let mut tombstone = updates
        .into_iter()
        .find(|c| {
            c.object_type == "conversation.butler_memory"
                && c.payload.as_ref().unwrap()["fields"]["content"] == "Updated team"
        })
        .unwrap();
    let spec = specs().into_iter().find(|s| s.object_type == "conversation.butler_memory").unwrap();
    for mut accepted in a.changes().into_iter().filter(|c| c.object_type == spec.object_type) {
        accepted.version = tombstone.version;
        upsert_shadow_from_remote(&a.sync, &accepted).unwrap();
    }
    let scan = || incremental::scan(&a.db, &a.sync, &spec, "source", None, &mut Default::default(),
        |_, _| Ok(true), |object| local_row_exists_in_db(&a.sync, &a.db, &spec, object)).unwrap();
    assert_eq!(scan(), 0);
    assert!(memory::forget(&a.db, Some(memory::Viewer::Group(room.id)), group_memory.id, Some(2)).unwrap());
    assert_eq!(scan(), 1);
    let (_, event) = load_pending_outbox_from_db(&a.sync, 10).unwrap().pop().unwrap();
    assert_eq!(event.object_id, tombstone.object_id);
    assert_eq!(event.base_version, Some(tombstone.version));
    assert_eq!(event.operation, "delete");
    tombstone.seq += 1000;
    tombstone.version += 1;
    tombstone.operation = event.operation;
    tombstone.payload = event.payload;
    tombstone.deleted_at = Some(event.created_at);
    b.receive(&[tombstone]);
    assert_eq!(memory::all_by_recency(&b.db, viewer).unwrap().len(), 1);
}

/// 乱序同步后群消息仍引用接收端的附件，接收历史不会触发成员执行。
#[test]
fn test_group_attachment_sync_restores_order_and_local_identity() {
    let mut source = Device::new();
    source.db.execute("INSERT INTO assistant VALUES(17,'Writer')",[]).unwrap();
    let room = group::create(&mut source.db,"设计",&[(17,"Writer".into())]).unwrap();
    source.db.execute_batch("INSERT INTO message_attachment(id,message_id,attachment_type,attachment_url,attachment_content)
        VALUES(8,-1,1,'/tmp/pic.png','data:image/png;base64,AA=='),(9,-1,2,'/tmp/note.txt','notes')").unwrap();
    group::post_user_files(&mut source.db,room.id,"files","",None,&[9,8]).unwrap();
    let receiver = Device::new();
    receiver.db.execute_batch("INSERT INTO message_attachment(id,message_id,attachment_type,attachment_url) VALUES(8,-1,1,'private.png')").unwrap();
    let mut changes = source.changes();
    changes.reverse();
    receiver.receive(&changes);
    let local = group::list(&receiver.db).unwrap().remove(0);
    let rows = group::messages(&receiver.db,local.id,None,20).unwrap();
    let files = &rows.iter().find(|m|m.from_user()).unwrap().attachment_list;
    assert_eq!(files.iter().map(|f|f.attachment_url.as_str()).collect::<Vec<_>>(),["aipp-remote:/note.txt","aipp-remote:/pic.png"]);
    assert_ne!(files[1].id,8);
    assert_eq!(files[1].attachment_content.as_deref(),Some("data:image/png;base64,AA=="));
    assert!(group::pending_routes(&receiver.db).unwrap().is_empty());
}

#[test]
fn test_butler_memory_sync_survives_deleted_provenance_without_dead_letter_or_echo() {
    use crate::db::butler_memory as memory;
    let mut source = Device::new();
    source.db.execute_batch(
        "INSERT INTO assistant VALUES(17,'Author');
         INSERT INTO conversation(id,name,assistant_id,conversation_kind) VALUES(41,'私聊',17,'butler_contact');
         INSERT INTO message(id,conversation_id,message_type,content,finish_time) VALUES(83,41,'user','记住全局规则','now');",
    ).unwrap();
    let room = group::create(&mut source.db, "临时群", &[(17, "Author".into())]).unwrap();
    let post = group::post_user(&mut source.db, room.id, "p1", "记住群来源全局规则", None).unwrap();
    let from_chat = memory::remember(
        &source.db,
        memory::Scope::Global,
        "全局规则一",
        Some(memory::Source::Message(83)),
        Some(17),
    ).unwrap().0;
    let from_group = memory::remember(
        &source.db,
        memory::Scope::Global,
        "全局规则二",
        Some(memory::Source::GroupMessage { group: room.id, seq: post.seq }),
        Some(17),
    ).unwrap().0;

    // 只同步记忆本身到新设备（模拟来源消息、来源群和作者助手均已被删除/未同步），不应进死信。
    let memory_changes: Vec<_> = source
        .changes()
        .into_iter()
        .filter(|c| c.object_type == "conversation.butler_memory")
        .collect();
    assert_eq!(memory_changes.len(), 2);
    assert!(memory_changes.iter().any(|c| c.object_id == from_chat.uuid));
    assert!(memory_changes.iter().any(|c| c.object_id == from_group.uuid));

    let target = Device::new();
    target.receive(&memory_changes);
    let synced = memory::all_by_recency(&target.db, memory::Viewer::Assistant(1)).unwrap();
    assert_eq!(synced.len(), 2);
    for row in &synced {
        assert_eq!(row.author_assistant_id, None);
        assert_eq!(row.source_message_id, None);
        assert_eq!(row.source_group_id, None);
        assert_eq!(row.source_group_seq, None);
    }
    assert!(synced.iter().any(|r| r.uuid == from_chat.uuid && r.content == "全局规则一"));
    assert!(synced.iter().any(|r| r.uuid == from_group.uuid && r.content == "全局规则二"));

    // 软引用置空后，增量扫描不应把未修改的记忆回声重推。
    let spec = specs().into_iter().find(|s| s.object_type == "conversation.butler_memory").unwrap();
    let queued = incremental::scan(
        &target.db,
        &target.sync,
        &spec,
        "receiver",
        None,
        &mut Default::default(),
        |_, _| Ok(false),
        |object| local_row_exists_in_db(&target.sync, &target.db, &spec, object),
    ).unwrap();
    assert_eq!(queued, 0, "soft-cleared provenance refs must not trigger echo uploads");
}

#[test]
fn test_butler_memory_same_page_delete_and_rename_and_merged_alias_delete() {
    use crate::db::butler_memory as memory;
    let source = Device::new();
    let target = Device::new();
    let m1 = memory::remember(&source.db, memory::Scope::Global, "内容A", None, None).unwrap().0;
    let m2 = memory::remember(&source.db, memory::Scope::Global, "内容B", None, None).unwrap().0;
    let initial = source.changes();
    target.receive(&initial);

    // 场景 1：源端删掉 m2("内容B")，再把 m1 从 "内容A" 改成 "内容B"，同一 pull 页到达目标端。
    assert!(memory::forget(&source.db, None, m2.id, None).unwrap());
    memory::update(&source.db, None, m1.id, None, "内容B", None).unwrap();
    let mut page = Vec::new();
    let mut renamed = source
        .changes()
        .into_iter()
        .find(|c| c.object_id == m1.uuid)
        .unwrap();
    renamed.seq = 100;
    renamed.version = 2;
    page.push(renamed);
    page.push(PullChange {
        seq: 101,
        event_id: Uuid::new_v4().to_string(),
        device_id: "source".into(),
        object_type: "conversation.butler_memory".into(),
        object_id: m2.uuid.clone(),
        operation: "delete".into(),
        version: 2,
        payload: None,
        deleted_at: Some(now_string()),
        created_at: now_string(),
    });
    target.receive(&page);
    let rows = memory::all_by_recency(&target.db, memory::Viewer::Assistant(1)).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].uuid, m1.uuid);
    assert_eq!(rows[0].content, "内容B");

    // 场景 2：双端离线创建同内容记忆并合并后，删除该行时增量扫描应同时清理合并前的旧别名。
    let a = Device::new();
    let b = Device::new();
    let spec = specs().into_iter().find(|s| s.object_type == "conversation.butler_memory").unwrap();
    let mem_a = memory::remember(&a.db, memory::Scope::Global, "共同偏好", None, None).unwrap().0;
    let mem_b = memory::remember(&b.db, memory::Scope::Global, "共同偏好", None, None).unwrap().0;
    // 模拟 B 先把 mem_b 推上服务器（写入 shadow）
    for mut c in b.changes().into_iter().filter(|c| c.object_type == spec.object_type) {
        c.seq = 1;
        upsert_shadow_from_remote(&b.sync, &c).unwrap();
    }
    // B 拉取 A 的 mem_a（seq=2 覆盖合并，mem_b 进入 sync_object_alias）
    let mut from_a = a.changes().into_iter().find(|c| c.object_id == mem_a.uuid).unwrap();
    from_a.seq = 2;
    b.receive(&[from_a]);
    assert_eq!(memory::get_any(&b.db, mem_b.id).unwrap().unwrap().uuid, mem_a.uuid);
    // 先跑一次增量扫描建立基线，再在 B 上删除该记忆。
    let scan_b = || incremental::scan(
        &b.db,
        &b.sync,
        &spec,
        "b",
        None,
        &mut Default::default(),
        |_, _| Ok(true),
        |object| local_row_exists_in_db(&b.sync, &b.db, &spec, object),
    ).unwrap();
    assert_eq!(scan_b(), 0);
    assert!(memory::forget(&b.db, None, mem_b.id, None).unwrap());
    assert_eq!(scan_b(), 2, "must enqueue delete for both canonical UUID and merged alias UUID");
    let deleted_ids: HashSet<String> = load_pending_outbox_from_db(&b.sync, 10)
        .unwrap()
        .into_iter()
        .filter(|(_, e)| e.operation == "delete")
        .map(|(_, e)| e.object_id)
        .collect();
    assert_eq!(deleted_ids, HashSet::from([mem_a.uuid, mem_b.uuid]));
}

#[test]
fn test_butler_memory_multi_source_sync_maps_local_ids_and_group_seq() {
    use crate::db::butler_memory as memory;
    let mut source = Device::new();
    source.db.execute_batch(
        "INSERT INTO assistant VALUES(17,'Author');
         INSERT INTO conversation(id,name,assistant_id,conversation_kind) VALUES(41,'私聊',17,'butler_contact');
         INSERT INTO message(id,conversation_id,message_type,content,finish_time) VALUES(83,41,'user','来源一','now');
         INSERT INTO message(id,conversation_id,message_type,content,finish_time) VALUES(84,41,'user','来源二','now');",
    ).unwrap();
    let room = group::create(&mut source.db, "项目群", &[(17, "Author".into())]).unwrap();
    let post = group::post_user(&mut source.db, room.id, "p1", "群来源三", None).unwrap();
    let mem = memory::remember(
        &source.db,
        memory::Scope::Global,
        "跨设备多来源记忆",
        Some(memory::Source::Message(83)),
        Some(17),
    ).unwrap().0;
    memory::add_source(&source.db, mem.id, memory::Source::Message(84)).unwrap();
    memory::add_source(&source.db, mem.id, memory::Source::GroupMessage { group: room.id, seq: post.seq }).unwrap();

    let changes = source.changes();
    let source_changes: Vec<_> = changes.iter().filter(|c| c.object_type == "conversation.butler_memory_source").collect();
    assert_eq!(source_changes.len(), 3);

    let target = Device::new();
    target.receive(&changes);
    let synced_id = memory::id_by_uuid(&target.db, &mem.uuid).unwrap().unwrap();
    let synced_sources = memory::list_sources(&target.db, synced_id).unwrap();
    assert_eq!(synced_sources.len(), 3);
    assert!(synced_sources.iter().any(|s| matches!(s, memory::Source::GroupMessage { .. })));
    let msg_contents: HashSet<String> = synced_sources
        .iter()
        .map(|s| match s {
            memory::Source::Message(id) => {
                target.db.query_row("SELECT content FROM message WHERE id=?1", [id], |r| r.get(0)).unwrap()
            }
            memory::Source::GroupMessage { group, seq } => target
                .db
                .query_row(
                    "SELECT body FROM butler_chat_group_message WHERE group_id=?1 AND seq=?2",
                    params![group, seq],
                    |r| r.get(0),
                )
                .unwrap(),
        })
        .collect();
    assert_eq!(msg_contents, HashSet::from(["来源一".into(), "来源二".into(), "群来源三".into()]));
}
