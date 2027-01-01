use super::*;

const FIRST: &str = "<mxfile><diagram>first</diagram></mxfile>";
const EDIT: &str = "<mxfile><diagram>edit</diagram></mxfile>";

#[test]
fn test_drawio_version_roundtrip_and_conflicts() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE conversation(id INTEGER PRIMARY KEY); INSERT INTO conversation VALUES (7);",
    )
    .unwrap();
    versions::schema(&db).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = workspace_path(temp.path(), 7);
    let scope = ArtifactFiles::new(temp.path(), 7);
    let ctx = WorkspaceContext {
        manifest_path: root.join("manifest.json"),
        workspace_path: root.clone(),
    };
    let dir = root.join("artifacts/flow");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.drawio");
    fs::write(&path, FIRST).unwrap();
    let entry = ArtifactManifestEntry {
        artifact_key: "flow".into(),
        title: "flow".into(),
        artifact_dir: "artifacts/flow".into(),
        entry_file: "a.drawio".into(),
        language: "drawio".into(),
        preview_type: "drawio".into(),
        status: "published".into(),
        files: vec!["a.drawio".into()],
        created_at: "t1".into(),
        updated_at: "t1".into(),
        db_id: None,
        assistant_id: Some(4),
    };
    write_artifact_json(&dir, 7, &entry).unwrap();
    write_manifest(
        &ctx,
        &ArtifactManifest { version: 1, conversation_id: 7, artifacts: vec![entry] },
    )
    .unwrap();
    versions::record_version_in(
        &db,
        versions::snapshot_dir(&dir, "a.drawio").unwrap(),
        NewVersion {
            conversation_id: 7,
            artifact_key: "flow",
            title: "flow",
            language: "drawio",
            preview_type: "drawio",
            entry_file: "a.drawio",
            db_id: None,
            assistant_id: Some(4),
        },
        "t1",
    )
    .unwrap();
    let mut base =
        ArtifactVersionRef { conversation_id: 7, artifact_key: "flow".into(), version: 1 };
    assert_eq!(save_version(&mut db, &ctx, &scope, &base, EDIT).unwrap().artifact.version, Some(2));
    assert_eq!(fs::read_to_string(&path).unwrap(), EDIT);
    assert!(save_version(&mut db, &ctx, &scope, &base, FIRST).is_err());
    let old = versions::get_version_in(&db, 7, "flow", Some(1), false).unwrap().unwrap();
    assert!(old.read_only);
    assert_eq!(old.entry_code().unwrap(), FIRST);
    let latest = versions::get_version_in(&db, 7, "flow", None, false).unwrap().unwrap();
    assert_eq!(latest.assistant_id, Some(4));
    assert_eq!(latest.entry_code().unwrap(), EDIT);
    base.version = 2;
    assert_eq!(save_version(&mut db, &ctx, &scope, &base, EDIT).unwrap().artifact.version, Some(2));
    assert_eq!(
        save_version(&mut db, &ctx, &scope, &base, FIRST).unwrap().artifact.version,
        Some(3)
    );
    base.version = 3;
    // 延迟外键检查使版本在写完文件、提交事务时才失败。
    db.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE commit_guard (id INTEGER REFERENCES conversation(id) DEFERRABLE INITIALLY DEFERRED);
        CREATE TRIGGER fail_commit AFTER INSERT ON artifact_version BEGIN
            INSERT INTO commit_guard VALUES (999);
        END;").unwrap();
    let before = fs::read(&ctx.manifest_path).unwrap();
    let error = save_version(&mut db, &ctx, &scope, &base, EDIT).unwrap_err();
    assert!(error.to_string().contains("FOREIGN KEY"), "{error:#}");
    assert_eq!(fs::read(&ctx.manifest_path).unwrap(), before);
    assert_eq!(fs::read_to_string(&path).unwrap(), FIRST);
    assert_eq!(
        versions::get_version_in(&db, 7, "flow", None, false).unwrap().unwrap().summary.version,
        3
    );
    db.execute_batch("DROP TRIGGER fail_commit").unwrap();
    fs::write(&path, "pending").unwrap();
    assert!(save_version(&mut db, &ctx, &scope, &base, EDIT).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "pending");
}

#[test]
fn test_drawio_collection_requires_matching_diagram() {
    let db = ArtifactsDatabase::new_in_memory().unwrap();
    db.create_tables().unwrap();
    db.conn.execute("INSERT INTO artifacts_collection(name,icon,artifact_type,code) VALUES ('flow','','xml',?1)", [FIRST]).unwrap();
    save_collection(&db.conn, 1, FIRST, EDIT).unwrap();
    assert!(save_collection(&db.conn, 1, FIRST, FIRST).is_err());
    assert_eq!(
        db.conn
            .query_row("SELECT code FROM artifacts_collection", [], |row| row.get::<_, String>(0))
            .unwrap(),
        EDIT
    );
    assert!(validate_xml("<html></html>").is_err());
    assert!(validate_xml(EDIT).is_ok());
}
