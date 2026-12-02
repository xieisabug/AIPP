use super::*;

struct Fixture {
    _temp: tempfile::TempDir,
    db: PluginDatabase,
    root: PathBuf,
    archive: DownloadedPluginArchive,
    source: PluginInstallRecipeSource,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("plugin");
        let package = temp.path().join("package");
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(package.join("dist")).unwrap();
        fs::write(package.join("dist/main.js"), "// plugin").unwrap();
        let db = PluginDatabase { conn: Connection::open_in_memory().unwrap() };
        db.create_tables().unwrap();
        Self { _temp: temp, root, db, archive: DownloadedPluginArchive {
            _temp_dir: TempPluginExtractDir { path: package.clone() }, repo_root: package,
            archive_sha256: "fixture".into(), download_url: String::new(),
        }, source: serde_json::from_value(serde_json::json!({"type":"github","repo":"fixture/notes"})).unwrap() }
    }
    fn manifest(&self, version: &str, minimum: &str, permissions: &[&str]) {
        fs::write(self.archive.repo_root.join("plugin.json"), serde_json::json!({
            "code":"notes", "name":"Notes", "version":version, "minAippVersion":minimum,
            "pluginTypes":["applicationType"], "permissions":permissions
        }).to_string()).unwrap();
    }
    fn install(&self, permissions: &[&str]) -> Result<i64,String> {
        let approved = HashMap::from([("notes".into(), permissions.iter().map(|p|p.to_string()).collect())]);
        apply_archive(&self.db,&self.root,&self.archive,&self.source,
            &[PluginInstallRecipeDir {from:".".into(),to:"notes".into()}],None,Some(&approved),true)?;
        Ok(self.db.get_plugins().unwrap()[0].plugin_id)
    }
}

#[test]
fn test_plugin_lifecycle_preserves_old_approvals_and_disabled_state() {
    let f = Fixture::new();
    f.manifest("1.0.0","1.0.0",&["plugin.storage"]);
    copy_dir_recursive(&f.archive.repo_root,&f.root.join("notes")).unwrap();
    let id = f.db.add_plugin("Notes","1.0.0","notes",None,None).unwrap();
    f.db.upsert_plugin_status(id,false,None).unwrap();
    sync_discovered_plugins(&f.db,&f.root).unwrap();
    assert_eq!(f.db.grant(id).unwrap(), Some((false, Some("[\"plugin.storage\"]".into()))));
    assert!(!f.db.get_plugin_status(id).unwrap().unwrap().is_active);
}

#[test]
fn test_plugin_lifecycle_updates_require_only_new_permissions_and_keep_old_version_on_failure() {
    let f = Fixture::new();
    f.manifest("1.0.0","1.0.0",&["plugin.storage"]);
    assert!(f.install(&[]).is_err());
    assert!(!f.root.join("notes").exists());
    let id = f.install(&["plugin.storage"]).unwrap();
    assert_eq!(f.db.grant(id).unwrap().unwrap().0,true);
    f.db.upsert_plugin_status(id,false,None).unwrap();
    f.manifest("2.0.0","1.0.0",&["plugin.storage","conversation.read"]);
    assert!(f.install(&[]).is_err());
    assert_eq!(f.db.get_plugin(id).unwrap().unwrap().version,"1.0.0");
    assert_eq!(f.install(&["conversation.read"]).unwrap(),id);
    assert!(!f.db.get_plugin_status(id).unwrap().unwrap().is_active);
    f.manifest("3.0.0","99.0.0",&[]);
    let plan = build_plan_plugin(".","notes",&f.archive.repo_root,&f.root).unwrap();
    assert!(!plan.validation.is_installable);
    assert!(f.install(&[]).unwrap_err().contains("99.0.0"));
    assert_eq!(resolve_plugin_manifest_from_dir(&f.root.join("notes"),"notes").unwrap().version,"2.0.0");
    assert!(check_host_version(Some("1.7.0"),"1.7.0-beta.1").is_err());
    assert!(check_host_version(Some("bad"),"1.7.0").is_err());
}

#[test]
fn test_plugin_lifecycle_same_source_recovers_data_other_source_is_separate_and_purge_removes_it() {
    let mut f = Fixture::new();
    f.manifest("1.0.0","1.0.0",&[]);
    let id = f.install(&[]).unwrap();
    f.db.set_plugin_configuration(id,"favorite",Some("blue")).unwrap();
    let dir = f.root.parent().unwrap().join("plugin_data");
    fs::create_dir(&dir).unwrap();
    let private = private_storage_path(&f.db,&dir,"notes",id).unwrap();
    fs::write(&private,"example private data").unwrap();
    remove_installed(&f.db,&f.root,id,false).unwrap();
    assert!(f.db.get_plugins().unwrap().is_empty());
    assert!(private.is_file());
    f.source.repo = Some("another/notes".into());
    let other = f.install(&[]).unwrap();
    assert_ne!(id,other);
    assert_ne!(private,private_storage_path(&f.db,&dir,"notes",other).unwrap());
    remove_installed(&f.db,&f.root,other,true).unwrap();
    f.source.repo = Some("fixture/notes".into());
    assert_eq!(f.install(&[]).unwrap(),id);
    assert!(f.db.get_plugin_configurations(id).unwrap().iter().any(|v| v.config_key=="favorite"));
    remove_installed(&f.db,&f.root,id,true).unwrap();
    assert!(!private.exists());
    assert!(f.db.get_plugin_configurations(id).unwrap().is_empty());
    assert_ne!(f.install(&[]).unwrap(),id);
}


#[test]
fn test_plugin_lifecycle_recovers_interrupted_file_replacement() {
    let f = Fixture::new();
    let original = f.root.join("existing");
    fs::create_dir(&original).unwrap();
    fs::write(original.join("version"),"old").unwrap();
    let fresh = f.root.join("fresh");
    let parent = f.root.parent().unwrap();
    let mut change = PluginFileChanges::new(parent).unwrap();
    change.stage(&original).unwrap();
    change.stage(&fresh).unwrap();
    fs::create_dir(&original).unwrap();
    fs::write(original.join("version"),"new").unwrap();
    fs::create_dir(&fresh).unwrap();
    std::mem::forget(change); // Process exited before committing the registry.
    file_changes::recover(&f.db,parent).unwrap();
    assert_eq!(fs::read_to_string(original.join("version")).unwrap(),"old");
    assert!(!fresh.exists());
    file_changes::recover(&f.db,parent).unwrap();
}
