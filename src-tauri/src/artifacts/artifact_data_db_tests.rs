use super::*;

#[test]
fn test_validate_db_id() {
    assert!(ArtifactDataDatabase::validate_db_id("my-app").is_ok());
    assert!(ArtifactDataDatabase::validate_db_id("my_app_123").is_ok());
    assert!(ArtifactDataDatabase::validate_db_id("").is_err());
    assert!(ArtifactDataDatabase::validate_db_id("../evil").is_err());
    assert!(ArtifactDataDatabase::validate_db_id("a".repeat(65).as_str()).is_err());
}

#[test]
fn test_historical_preview_reads_rows_and_schema_without_changing_data() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE entry(amount INTEGER); INSERT INTO entry VALUES(42)").unwrap();

    let db = ArtifactDataDatabase::with_read_only_authorizer(conn).unwrap();
    assert_eq!(db.get_tables().unwrap()[0].name, "entry");
    assert_eq!(db.get_table_columns("entry").unwrap(), vec!["amount"]);
    assert!(db.query("INSERT INTO entry VALUES(99) RETURNING amount", vec![]).is_err());
    assert_eq!(db.query("SELECT amount FROM entry", vec![]).unwrap().rows, vec![vec![JsonValue::from(42)]]);
}

#[test]
fn transactions_commit_parameters_and_roll_back_all_changes_on_failure() {
    let conn = Connection::open_in_memory().unwrap();
    let mut db = ArtifactDataDatabase::with_write_authorizer(conn).unwrap();
    db.execute_batch("CREATE TABLE items(label TEXT UNIQUE)").unwrap();
    let insert = |value: &str| Statement {
        sql: "INSERT INTO items VALUES(?)".into(), params: vec![JsonValue::from(value)],
    };
    let results = db.transaction(&[insert("A"), insert("O'Brien")]).unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[1].last_insert_rowid, 2);
    assert!(db.transaction(&[insert("C"), insert("A")]).is_err());
    assert!(db.transaction(&[insert("D"), Statement { sql: "COMMIT".into(), params: vec![] }]).is_err());
    assert!(db.transaction(&[insert("E"), Statement {
        sql: "INSERT INTO items VALUES('F'); INSERT INTO items VALUES('G')".into(), params: vec![],
    }]).is_err());
    let rows = db.query("SELECT label FROM items ORDER BY rowid", vec![]).unwrap().rows;
    assert_eq!(rows, vec![vec![JsonValue::from("A")], vec![JsonValue::from("O'Brien")]]);
    assert!(db.query("DELETE FROM items", vec![]).is_err());
    assert!(db.execute_batch("ATTACH DATABASE ':memory:' AS other").is_err());
    for sql in ["SAVEPOINT inner", "ROLLBACK", "END"] {
        assert!(db.transaction(&[insert("blocked"), Statement { sql: sql.into(), params: vec![] }]).is_err());
        assert!(db.conn.is_autocommit());
    }
    db.transaction(&[insert("blocked")]).unwrap();
    db.execute_batch("BEGIN; ROLLBACK;").unwrap();
}
