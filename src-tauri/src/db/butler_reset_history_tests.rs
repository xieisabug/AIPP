use super::*;

fn setup() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    crate::db::conversation_db::ensure_conversation_table(&db).unwrap();
    crate::db::conversation_identity::initialize(&db, None).unwrap();
    crate::db::butler_contact::initialize(&db).unwrap();
    db.execute_batch("CREATE TABLE butler_main_state(butler_conversation_id INTEGER);
        CREATE TABLE message(id INTEGER PRIMARY KEY, conversation_id INTEGER, created_time TEXT,
            message_type TEXT, content TEXT, metadata_json TEXT);
        INSERT INTO conversation(id,assistant_id,name,conversation_kind) VALUES
          (7,1,'一','butler_contact_archive'), (3,1,'二','butler_contact_archive'),
          (8,1,'当前','butler_contact'), (9,2,'其他人','butler_contact_archive'),
          (10,3,'旧主','butler_main'), (11,3,'主','butler_main');
        INSERT INTO butler_main_state VALUES(11);").unwrap();
    db
}

#[test]
fn test_reset_history_identity_and_boundaries() {
    let db = setup();
    link(&db, 8, 3).unwrap();
    link(&db, 3, 7).unwrap();
    link(&db, 7, 3).unwrap();
    link(&db, 11, 10).unwrap();
    assert_eq!(chain(&db, 8).unwrap(), [(8,Some(3)),(3,Some(7)),(7,None)]);
    assert!(contains(&db, 11, 10).unwrap());
    assert_eq!(search_targets(&db, false, 1).unwrap()[&7], 8);
    assert_eq!(search_targets(&db, true, 3).unwrap()[&10], 11);
    assert!(chain(&db, 10).unwrap().is_empty());
    assert!(chain(&db, 3).unwrap().is_empty());
    link(&db, 3, 9).unwrap();
    assert!(!contains(&db, 8, 9).unwrap());
    db.execute("UPDATE conversation SET recovered_contact=1 WHERE id=3", []).unwrap();
    assert!(!contains(&db, 8, 3).unwrap());
}

#[test]
fn test_reset_history_legacy_only_unambiguous() {
    let db = setup();
    db.execute_batch("UPDATE conversation SET created_time='2026-10-01',updated_time='2026-11-01',
        name='写作（存档 2026-11-01 00:00:00）' WHERE id IN (3,10);
        UPDATE conversation SET created_time='2026-11-01' WHERE id IN (8,11);").unwrap();
    initialize(&db).unwrap();
    assert!(contains(&db, 8, 3).unwrap());
    assert!(contains(&db, 11, 10).unwrap());
    assert!(!contains(&db, 8, 7).unwrap());
}

#[test]
fn test_reset_history_whole_turn_cursor_and_explicit_quote() {
    let db = setup();
    link(&db, 8, 3).unwrap();
    for id in 1..=103 {
        let role = if id % 2 == 1 { "user" } else { "response" };
        db.execute("INSERT INTO message VALUES(?1,3,'2026-10-01',?2,'测试',NULL)", params![id,role]).unwrap();
    }
    let mut ids = Vec::new();
    let mut before = None;
    loop {
        let (page, next) = page_ids(&db, 3, before).unwrap();
        assert_eq!(page.last().unwrap() % 2, 1);
        ids.extend(page);
        before = next;
        if before.is_none() { break; }
    }
    assert_eq!(ids, (1..=103).rev().collect::<Vec<_>>());
    let quote = crate::db::butler_work::resolve(&db, 8, "message", 1).unwrap();
    assert_eq!(quote.excerpt.as_deref(), Some("测试"));
    assert!(crate::db::butler_work::resolve(&db, 11, "message", 1).is_err());
}

#[test]
fn test_reset_history_contact_reopens_with_isolated_snapshot_and_attachments() {
    let (db, conn) = ConversationDatabase::shared_in_memory();
    db.create_tables().unwrap();
    let repo = db.conversation_repo().unwrap();
    let (_, old) = repo.archive_butler_contact(5, "写作", "unused").unwrap();
    conn.execute("INSERT INTO message(id,conversation_id,message_type,content,finish_time,token_count) VALUES
        (101,?1,'user','上个问题',NULL,1),(102,?1,'response','之前的答复',CURRENT_TIMESTAMP,1)", [old]).unwrap();
    conn.execute_batch("INSERT INTO message_attachment(id,message_id,attachment_type,attachment_url,attachment_content,token_count)
        VALUES (1,101,2,'笔记.txt','笔记',1),(2,101,2,'文档.txt','文档',1)").unwrap();
    let (_, current) = repo.archive_butler_contact(5, "写作", "第一次").unwrap();
    let (_, latest) = repo.archive_butler_contact(5, "写作", "第二次").unwrap();
    assert_eq!(chain(&conn, latest).unwrap(), [(latest,Some(current)),(current,Some(old)),(old,None)]);
    let snapshot = db.message_repo().unwrap();
    assert!(snapshot.list_by_conversation_id(latest).unwrap().is_empty());
    let selected = MessageRepository::query_selected_messages(&conn, old, None, Some(&[101])).unwrap();
    let details = build_message_details(selected, true);
    let pages = read_pages(&conn, latest, None, &Default::default(), |_, _| Ok(Vec::new())).unwrap();
    assert_eq!(pages.len(), 2);
    assert!(pages[0].messages.is_empty() && pages[0].boundary);
    assert_eq!(pages[1].messages.len(), 2);
    assert!(pages[1].next.is_none());
    assert_eq!(details.len(), 1);
    assert_eq!(details[0].attachment_list.len(), 2);
    let quote = crate::db::butler_work::resolve(&conn, latest, "message", 102).unwrap();
    assert_eq!(quote.excerpt.as_deref(), Some("之前的答复"));
    conn.execute("UPDATE message SET metadata_json='{\"origin\":\"internal\"}' WHERE id=102", []).unwrap();
    assert!(crate::db::butler_work::resolve(&conn, latest, "message", 102).is_err());
}
