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

    let db = ArtifactDataDatabase::with_read_only_authorizer(conn);
    assert_eq!(db.get_tables().unwrap()[0].name, "entry");
    assert_eq!(db.get_table_columns("entry").unwrap(), vec!["amount"]);
    assert!(db.query("INSERT INTO entry VALUES(99) RETURNING amount", vec![]).is_err());
    assert_eq!(db.query("SELECT amount FROM entry", vec![]).unwrap().rows, vec![vec![JsonValue::from(42)]]);
}
