use crate::db::conversation_db::ConversationDatabase;
use rusqlite::{Connection, ErrorCode};
use std::thread;

#[test]
fn test_sqlite_shared_connections_isolate_rollback_and_serialize_writes() {
    // 共享内存库使用表锁。读者可以看到旧值或遇到锁，不能看到未提交的新值。
    let (db, keeper) = ConversationDatabase::shared_in_memory();
    keeper
        .execute_batch(
            "CREATE TABLE counter(value INTEGER NOT NULL);
         INSERT INTO counter VALUES (0);
         CREATE TABLE receipt(writer INTEGER, seq INTEGER, PRIMARY KEY(writer, seq));",
        )
        .unwrap();
    let read = |conn: &Connection| {
        conn.query_row("SELECT value FROM counter", [], |row| row.get::<_, i64>(0))
    };
    let reader = db.get_connection().unwrap();
    db.with_write_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        tx.execute("UPDATE counter SET value = -1", [])?;
        let result = thread::scope(|scope| scope.spawn(move || read(&reader)).join().unwrap());
        match result {
            Ok(value) => assert_eq!(value, 0),
            Err(error) => assert_eq!(error.sqlite_error_code(), Some(ErrorCode::DatabaseLocked)),
        }
        tx.rollback()?;
        Ok(())
    })
    .unwrap();
    assert_eq!(read(&keeper).unwrap(), 0);

    let db = &db;
    thread::scope(|scope| {
        for writer in 0..4 {
            scope.spawn(move || {
                for seq in 0..50 {
                    db.with_write_connection(|conn| {
                        let tx = conn.unchecked_transaction()?;
                        tx.execute("INSERT INTO receipt VALUES (?1, ?2)", (writer, seq))?;
                        tx.execute("UPDATE counter SET value = value + 1", [])?;
                        tx.commit()?;
                        Ok(())
                    })
                    .unwrap();
                }
            });
        }
    });
    assert_eq!(read(&keeper).unwrap(), 200);
    let count: i64 =
        keeper.query_row("SELECT count(*) FROM receipt", [], |row| row.get(0)).unwrap();
    assert_eq!(count, 200);
    let integrity: String =
        keeper.query_row("PRAGMA integrity_check", [], |row| row.get(0)).unwrap();
    assert_eq!(integrity, "ok");
}
