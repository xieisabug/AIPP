use super::*;

#[test]
fn test_usage_window_survives_reopening_and_is_local_to_the_provider() {
    let (db, _keeper) = crate::db::conversation_db::ConversationDatabase::shared_in_memory();
    let conn = db.get_connection().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    let error = "GoUsageLimitError: OpenCode Go usage limit reached (5-hour, resets in 3h 29m)";
    assert_eq!(reset_delay(error), Some(12540));
    assert_eq!(reset_delay("resets in 4m 3s"), Some(243));
    assert!(record(&conn, 1, "flash", error).unwrap().is_some());
    drop(conn);
    let conn = db.get_connection().unwrap();
    assert!(blocked(&conn, 1, "other").unwrap().is_some());
    assert!(blocked(&conn, 2, "flash").unwrap().is_none());
    conn.execute("UPDATE unattended_quota SET retry_at=unixepoch()", []).unwrap();
    assert!(blocked(&conn, 1, "flash").unwrap().is_none());
}

#[test]
fn test_ordinary_rate_limit_respects_retry_after_and_does_not_spread_to_other_models() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    assert!(record(&conn, 1, "a", "timeout after 429 ms").unwrap().is_none());
    assert_eq!(retry_after("Retry-After: 123", 100), Some(223));
    record(&conn, 1, "a", "429 Too Many Requests, Retry-After: 1200").unwrap();
    record(&conn, 1, "a", "HTTP 429").unwrap();
    assert!(blocked(&conn, 1, "b").unwrap().is_none());
    assert!(record(&conn, 2, "b", "Request failed with status code '429 Too Many Requests'").unwrap().is_some());
    let seconds: i64 = conn.query_row("SELECT retry_at-unixepoch() FROM unattended_quota WHERE provider_id=1", [], |r| r.get(0)).unwrap();
    assert!((1190..=1200).contains(&seconds));
}
