use super::*;

fn device() -> (Connection, Connection, Connection) {
    let system = Connection::open_in_memory().unwrap();
    system.execute_batch("CREATE TABLE feature_config(feature_code TEXT,key TEXT,value TEXT,data_type TEXT,UNIQUE(feature_code,key));").unwrap();
    let data = Connection::open_in_memory().unwrap();
    data.execute_batch("CREATE TABLE assistant(id INTEGER PRIMARY KEY);
        CREATE TABLE conversation(id INTEGER PRIMARY KEY,conversation_kind TEXT);
        INSERT INTO assistant VALUES(17),(22);
        INSERT INTO conversation VALUES(17,'butler_group');").unwrap();
    let sync = Connection::open_in_memory().unwrap();
    sync.execute_batch(SYNC_SCHEMA_SQL).unwrap();
    (system, data, sync)
}

fn folder(kind: &str) -> Folder {
    Folder { id: Uuid::new_v4().to_string(), kind: kind.into(), name: "研发".into(),
        members: vec![format!("{kind}:17")] }
}

#[test]
fn test_contact_folders_restore_across_devices_and_keep_pending_members() {
    let (mut system, data, sync) = device();
    let local = ContactFolders {
        folders: vec![folder("assistant"), folder("group")],
        stars: vec!["assistant:17".into()],
    };
    let empty = ContactFolders::default();
    store_folders(&mut system, &sync, &data, &data, &empty, local.clone()).unwrap();
    let raw = read(&system).unwrap();
    assert_eq!(raw.local(&sync).unwrap(), local);
    assert!(store_folders(&mut system, &sync, &data, &data, &empty, empty.clone()).is_err());
    let (_, other, other_sync) = device();
    let (_, uid) = split_entry(&raw.stars[0]).unwrap();
    save_object_map(&other_sync, "assistant", "assistant", 22, uid).unwrap();
    let partial = raw.local(&other_sync).unwrap();
    assert_eq!(partial.stars, ["assistant:22"]);
    assert_eq!(partial.folders[0].members, ["assistant:22"]);
    assert!(partial.folders[1].members.is_empty());
    let mut moved = partial.clone();
    moved.folders[0].members.clear();
    store_folders(&mut system, &other_sync, &other, &other, &partial, moved).unwrap();
    let restored = read(&system).unwrap().local(&sync).unwrap();
    assert_eq!(restored.stars, local.stars);
    assert!(restored.folders[0].members.is_empty());
    assert_eq!(restored.folders[1], local.folders[1]);
}

#[test]
fn test_contact_folders_reject_duplicate_members_and_wrong_tab() {
    let mut folders = ContactFolders { folders: vec![folder("assistant")], stars: vec![] };
    folders.folders[0].members.push("assistant:17".into());
    assert!(folders.validate().is_err());
    folders.folders[0].members = vec!["group:17".into()];
    assert!(folders.validate().is_err());
}
