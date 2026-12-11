use super::*;

#[test]
fn old_explicit_binding_is_imported_only_on_upgrade() {
    let db = ArtifactsDatabase::new_in_memory().unwrap();
    db.create_tables().unwrap();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("conversation_42/.aipp");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = |id: &str| {
        serde_json::json!({
        "version": 1, "conversation_id": 42, "artifacts": [{
            "artifact_key":"ledger","db_id":id,"title":"账本","artifact_dir":"artifacts/ledger",
            "entry_file":"App.tsx","language":"tsx","preview_type":"tsx","status":"published",
            "files":["App.tsx"],"created_at":"","updated_at":""
        }]
    }).to_string()
    };
    let path = dir.join("artifacts.json");
    std::fs::write(&path, manifest("legacy")).unwrap();
    migrate_legacy_bindings(&db.conn, root.path()).unwrap();
    std::fs::write(&path, manifest("different")).unwrap();
    migrate_legacy_bindings(&db.conn, root.path()).unwrap();
    assert_eq!(
        binding(&db.conn, "source:42:ledger").unwrap().unwrap().db_id.as_deref(),
        Some("legacy")
    );
}

#[test]
fn rebind_updates_linked_collections_and_keeps_independent_snapshots() {
    let mut db = ArtifactsDatabase::new_in_memory().unwrap();
    db.create_tables().unwrap();
    let resource = Resource {
        owner: source_owner(7, "book"),
        initial: Some("legacy".into()),
        read_only: false,
        title: "账本".into(),
    };
    db.conn
        .execute_batch(
            "INSERT INTO artifacts_collection(id,name,icon,artifact_type,code,db_id) VALUES
        (1,'当前版','','react','','legacy'),(2,'旧版','','react','','legacy')",
        )
        .unwrap();
    db.conn
        .execute("INSERT INTO artifact_storage_collection VALUES(1,?1)", [&resource.owner])
        .unwrap();
    let tx = db.conn.transaction().unwrap();
    let shared =
        apply_binding(&tx, &resource, None, Some("家庭账本".into()), Some("legacy".into()))
            .unwrap();
    assert_eq!(shared.db_id.as_deref(), Some("家庭账本"));
    assert!(apply_binding(&tx, &resource, None, None, Some("legacy".into())).is_err());
    tx.commit().unwrap();
    for (id, expected) in [(1, "家庭账本"), (2, "legacy")] {
        assert_eq!(
            db.get_artifact_by_id(id).unwrap().unwrap().db_id.as_deref(),
            Some(expected)
        );
    }
    db.conn
        .execute("UPDATE artifacts_collection SET db_id='other-device' WHERE id=1", [])
        .unwrap();
    assert!(!db
        .conn
        .prepare("SELECT 1 FROM artifact_storage_collection WHERE collection_id=1")
        .unwrap()
        .exists([])
        .unwrap());
    assert_eq!(resource.resolve(&db.conn).unwrap().db_id.as_deref(), Some("家庭账本"));
}

#[test]
fn same_conversation_keeps_two_private_databases_and_snapshots_separate() {
    let db = ArtifactsDatabase::new_in_memory().unwrap();
    db.create_tables().unwrap();
    let conn = &db.conn;
    let ledger = source_owner(42, "ledger");
    let checklist = source_owner(42, "checklist");
    let initial = ensure(conn, &ledger, "记账本", None, false).unwrap();
    assert!(initial.db_id.is_none());
    let first = ensure(conn, &ledger, "记账本", None, true).unwrap();
    assert_eq!(first.db_id, initial.private_id);
    let other = ensure(conn, &checklist, "清单", None, true).unwrap();
    assert_ne!(first.db_id, other.db_id);
    conn.execute(
        "UPDATE artifact_storage SET selected_id=?2 WHERE owner=?1",
        params![ledger, other.db_id],
    )
    .unwrap();
    let published = ensure(conn, &ledger, "记账本", first.db_id.as_deref(), true).unwrap();
    assert_eq!(published.db_id, other.db_id);
    assert_eq!(published.private_id, first.private_id);
    let snapshot = Resource {
        owner: ledger,
        initial: first.db_id.clone(),
        read_only: true,
        title: "v1".into(),
    };
    assert_eq!(snapshot.resolve(conn).unwrap().db_id, first.db_id);
}
