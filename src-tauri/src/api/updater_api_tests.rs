use super::desktop::claim_release;
use crate::db::system_db::SystemDatabase;

fn database() -> SystemDatabase {
    let db = SystemDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db
}

#[test]
fn test_release_notice_existing_install_and_multiple_windows() {
    let mut db = database();
    assert!(claim_release(&mut db.conn, "1.10.0").unwrap());
    assert!(!claim_release(&mut db.conn, "1.10.0").unwrap());
    assert!(!claim_release(&mut db.conn, "1.10.2").unwrap());
    assert_eq!(db.get_config("app_release_seen").unwrap(), "1.10.2");
    assert!(!claim_release(&mut db.conn, "1.9.9").unwrap());
    assert_eq!(db.get_config("app_release_seen").unwrap(), "1.10.2");
}

#[test]
fn test_release_notice_compare_series_even_when_skipping_initial_release() {
    for (previous, current, expected) in [
        ("1.9.2", "1.10.3", true),
        ("1.10.2", "1.10.3", false),
        ("1.10.0", "1.10.3", false),
        ("1.9.2", "1.10.0", true),
        ("1.10.3", "2.0.4", true),
        ("1.10.3", "2.10.3", true),
    ] {
        let mut db = database();
        db.add_system_config("app_release_seen", previous).unwrap();
        assert_eq!(claim_release(&mut db.conn, current).unwrap(), expected, "{previous} -> {current}");
        assert!(!claim_release(&mut db.conn, current).unwrap());
    }
}

#[test]
fn test_release_notice_skip_fresh_install_until_upgrade() {
    let mut db = database();
    db.add_system_config("app_release_seen", "1.10.3").unwrap();
    assert!(!claim_release(&mut db.conn, "1.10.3").unwrap());
    assert!(!claim_release(&mut db.conn, "1.10.4").unwrap());
    assert!(claim_release(&mut db.conn, "2.0.0").unwrap());
}
