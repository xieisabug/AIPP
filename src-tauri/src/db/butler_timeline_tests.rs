use super::*;
use serde_json::Value;

fn task_fixture() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("
        CREATE TABLE conversation(id INTEGER PRIMARY KEY,assistant_id INTEGER,conversation_kind TEXT,butler_task_status TEXT,butler_task_finalized_at TEXT,butler_task_summary TEXT,created_time TEXT);
        CREATE TABLE message(id INTEGER PRIMARY KEY,conversation_id INTEGER,created_time TEXT,content TEXT,metadata_json TEXT);
        CREATE TABLE butler_task_definition(id INTEGER PRIMARY KEY,task_conversation_id INTEGER,butler_conversation_id INTEGER,executor_assistant_id INTEGER,goal TEXT,created_time TEXT,result_handling_mode TEXT);
        CREATE TABLE butler_task_result(task_conversation_id INTEGER,created_time TEXT,structured_output_json TEXT,summary TEXT,final_message_id INTEGER,handoff_message_id INTEGER);
        INSERT INTO conversation VALUES(10,1,'butler_main',NULL,NULL,NULL,'2026-11-05 00:00:00'),(20,2,'butler_contact',NULL,NULL,NULL,'2026-11-05 00:00:00'),(30,2,'butler_task','running',NULL,NULL,'2026-11-05 01:00:01'),(40,3,'butler_contact',NULL,NULL,NULL,'2026-11-05 00:00:00');
        INSERT INTO message VALUES(1,10,'2026-11-05 01:00:00','请让助手问早安',NULL);
        INSERT INTO butler_task_definition VALUES(1,30,10,2,'问候用户','2026-11-05 01:00:01',NULL);
    ").unwrap();
    conn
}

fn posts(conn: &Connection, conversation: i64) -> Value {
    let names = HashMap::from([(1,"总管家".into()),(2,"问候助手".into())]);
    serde_json::to_value(task_posts(conn, conversation, &names).unwrap()).unwrap()
}

#[test]
fn test_butler_task_timeline_records_request_then_actual_executor_reply() {
    let conn = task_fixture();
    let outgoing = posts(&conn,10);
    assert_eq!(outgoing.as_array().unwrap().len(),1);
    assert_eq!(outgoing[0]["text"],"问候用户");
    assert_eq!(outgoing[0]["outgoing"],true);
    assert_eq!(outgoing[0]["peer"],"问候助手");
    assert_eq!(outgoing[0]["anchor"],1);
    assert_eq!(posts(&conn,20)[0]["outgoing"],false);
    assert!(posts(&conn,40).as_array().unwrap().is_empty());
    conn.execute_batch("
        INSERT INTO message VALUES(2,30,'2026-11-05 01:00:10','先去查一下。早安！祝你今天顺利。','{\"agent_final\":{\"start\":6}}');
        INSERT INTO butler_task_result VALUES(30,'2026-11-05 01:00:11',NULL,'短摘要',2,NULL);
        UPDATE conversation SET butler_task_status='succeeded' WHERE id=30;
    ").unwrap();
    for conv in [10,20] {
        let result = posts(&conn,conv);
        assert_eq!(result.as_array().unwrap().len(),2);
        assert_eq!(result[1]["text"],"早安！祝你今天顺利。");
        assert_eq!(result[1]["task_reply"],true);
        assert_eq!(result[1]["outgoing"],conv==20);
    }
}

#[test]
fn test_butler_task_timeline_reports_auth_failure_without_inventing_reply() {
    let conn = task_fixture();
    conn.execute_batch("
        UPDATE conversation SET butler_task_status='failed',butler_task_finalized_at='2026-11-05 01:00:10',
            butler_task_summary='任务 #30 启动失败：401 Unauthorized' WHERE id=30;
    ").unwrap();
    let result = posts(&conn,10);
    assert_eq!(result[1]["status"],"failed");
    assert_eq!(result[1]["text"],"");
    assert!(result[1]["error"].as_str().unwrap().contains("401 Unauthorized"));
    assert_eq!(result[1]["peer"],"问候助手");
    assert!(result[0]["error"].is_null(), "terminal error is shown once on the result event");
}

#[test]
fn test_butler_task_timeline_shows_direct_delivery_only_in_executor_view() {
    let conn = task_fixture();
    conn.execute_batch("
        UPDATE butler_task_definition SET result_handling_mode='direct_report' WHERE id=1;
        INSERT INTO message VALUES(2,30,'2026-11-05 01:00:10','核查结论：官网未发布 6.2',NULL);
        INSERT INTO butler_task_result VALUES(30,'2026-11-05 01:00:11',NULL,'短摘要',2,NULL);
        UPDATE conversation SET butler_task_status='succeeded' WHERE id=30;
    ").unwrap();
    let owner = posts(&conn,10);
    assert_eq!(owner[0]["direct"],false);
    assert_eq!(owner[1]["direct"],false, "发起方（总管家）会话只保留交付事件，不重复展示正文");
    assert_eq!(owner[1]["to_user"],true);
    assert_eq!(owner[1]["task_reply"],true);
    assert_eq!(owner[1]["speaker"],Value::Null, "发起方视图中 peer 就是执行助手");
    let own = posts(&conn,20);
    assert_eq!(own[1]["direct"],true, "执行助手自己的会话里也展示交付");
    assert_eq!(own[1]["speaker"],"问候助手");
    assert_eq!(own[1]["speaker_assistant"],2);
    assert_eq!(own[1]["text"],"核查结论：官网未发布 6.2");
}

#[test]
fn test_butler_task_timeline_keeps_sender_only_results_collapsed() {
    let conn = task_fixture();
    conn.execute_batch("
        UPDATE butler_task_definition SET result_handling_mode='notify_only' WHERE id=1;
        INSERT INTO message VALUES(2,30,'2026-11-05 01:00:10','供汇总的材料',NULL);
        INSERT INTO butler_task_result VALUES(30,'2026-11-05 01:00:11',NULL,'短摘要',2,NULL);
        UPDATE conversation SET butler_task_status='succeeded' WHERE id=30;
    ").unwrap();
    for conv in [10,20] {
        let result = posts(&conn,conv);
        assert_eq!(result[1]["direct"],false);
        assert_eq!(result[1]["to_user"],false);
    }
}

#[test]
fn test_butler_task_timeline_reset_contact_separates_request_and_late_reply() {
    let conn = task_fixture();
    conn.execute_batch("UPDATE conversation SET conversation_kind='butler_contact_archive' WHERE id=20;
        INSERT INTO conversation VALUES(50,2,'butler_contact',NULL,NULL,NULL,'2026-11-05 02:00:00');").unwrap();
    assert!(posts(&conn,50).as_array().unwrap().is_empty());
    conn.execute_batch("UPDATE conversation SET butler_task_status='succeeded',
        butler_task_finalized_at='2026-11-05 02:01:00',butler_task_summary='done' WHERE id=30;").unwrap();
    for (id, reply) in [(20,false),(50,true)] {
        let items = posts(&conn,id);
        assert_eq!(items.as_array().unwrap().len(),1);
        assert_eq!(items[0]["task_reply"],reply);
    }
}

#[test]
fn test_butler_task_timeline_hides_history_from_reset_main_conversation() {
    let conn = task_fixture();
    // 重开主会话：旧任务改挂到新会话 50，新会话不应展示它创建前的委派和回复。
    conn.execute_batch("
        INSERT INTO conversation VALUES(50,1,'butler_main',NULL,NULL,NULL,'2026-11-05 02:00:00');
        UPDATE butler_task_definition SET butler_conversation_id=50 WHERE id=1;
    ").unwrap();
    assert!(posts(&conn,50).as_array().unwrap().is_empty());
    assert_eq!(posts(&conn,20).as_array().unwrap().len(),1, "executor contact keeps its own history");
    conn.execute_batch("
        INSERT INTO message VALUES(2,30,'2026-11-05 02:00:10','迟到的结果',NULL);
        INSERT INTO butler_task_result VALUES(30,'2026-11-05 02:00:11',NULL,'短摘要',2,NULL);
        UPDATE conversation SET butler_task_status='succeeded' WHERE id=30;
    ").unwrap();
    let result = posts(&conn,50);
    assert_eq!(result.as_array().unwrap().len(),1, "result finished after reset is still delivered");
    assert_eq!(result[0]["task_reply"],true);
    assert_eq!(result[0]["text"],"迟到的结果");
}

#[test]
fn test_butler_peer_timeline_keeps_direct_reply_out_of_requester_view() {
    let conn = task_fixture();
    crate::db::butler_peer::schema(&conn).unwrap();
    conn.execute_batch("INSERT INTO butler_peer_exchange(id,root,owner,target,sender,recipient,request_key,body,state,reply,round_no,max_rounds,report_to_user) VALUES
        (1,1,10,20,'总管家','问候助手','a','请直接答复用户','delivered','早安！',1,1,1);").unwrap();
    record(&conn,1,10,"request",true,1).unwrap();
    record(&conn,1,20,"reply",true,1).unwrap();
    record(&conn,1,10,"reply",false,1).unwrap();
    let requester = serde_json::to_value(list(&conn,10).unwrap()).unwrap();
    assert_eq!(requester.as_array().unwrap().len(),2);
    assert_eq!(requester[1]["task_reply"],true, "发起方能区分这是答复而非新请求");
    assert_eq!(requester[1]["to_user"],true);
    assert_eq!(requester[1]["direct"],false, "答复正文已在受托助手会话中，发起方不重复展示");
    let receiver = serde_json::to_value(list(&conn,20).unwrap()).unwrap();
    assert_eq!(receiver[0]["task_reply"],true);
    assert_eq!(receiver[0]["outgoing"],true);
}

#[test]
fn test_reset_history_main_dispatch_and_late_delivery_do_not_repeat() {
    let conn = task_fixture();
    conn.execute_batch("INSERT INTO conversation VALUES (50,1,'butler_main',NULL,NULL,NULL,'2026-11-05 01:00:04');
        UPDATE butler_task_definition SET butler_conversation_id=50;
        UPDATE conversation SET butler_task_status='succeeded' WHERE id=30;
        INSERT INTO butler_task_result VALUES(30,'2026-11-05 01:00:11',NULL,'完成',NULL,NULL);").unwrap();
    let old = task_posts_in_segment(&conn, 10, &HashMap::new(), Some((50,50))).unwrap();
    assert_eq!(old.len(), 1);
    assert!(!old[0].task_reply);
    let current = posts(&conn, 50);
    assert_eq!(current.as_array().unwrap().len(), 1);
    assert_eq!(current[0]["task_reply"], true);
}
