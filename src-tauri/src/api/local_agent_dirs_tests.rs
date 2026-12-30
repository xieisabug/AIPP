use super::*;

fn setting(name: &str, value: &str) -> LLMProviderConfig {
    LLMProviderConfig { id: 1, llm_provider_id: 2, name: format!("agent_dir_{name}"),
        value: value.into(), append_location: String::new(), is_addition: false }
}

#[test]
fn test_directory_overrides_are_per_process_and_clearable() {
    let path = std::env::temp_dir();
    let path = path.to_str().unwrap();
    for key in NATIVE.iter().copied().chain(["CODEX_HOME", "CLAUDE_CONFIG_DIR", "KIMI_CODE_HOME", "DSH_HOME"]) {
        let mut env = HashMap::from([(key.to_string(), "legacy".into())]);
        apply(&mut env, &[setting(key, "")], &[key]).unwrap();
        assert_eq!(env[key], "legacy");
        apply(&mut env, &[setting(key, path)], &[key]).unwrap();
        assert_eq!(env[key], path);
        assert!(apply(&mut env, &[setting(key, "relative")], &[key]).is_err());
    }
}

#[test]
fn test_missing_directory_does_not_switch_to_default() {
    let path = std::env::temp_dir().join("aipp-missing-agent-dir-30284b29");
    assert!(directory("CODEX_HOME", path.to_str().unwrap()).is_err());
    assert!(!path.exists());
    assert!(directory("KIRO_HOME", "~").is_err());
}

#[test]
fn test_directory_reaches_real_provider_launch_configs() {
    use crate::api::ai::{acp, claude_sdk, codex_app_server};
    let dir = std::env::temp_dir();
    let value = dir.to_str().unwrap();
    let codex = codex_app_server::extract_codex_app_server_config(&[], &[setting("CODEX_HOME", value)], None).unwrap();
    assert_eq!(codex.env_vars["CODEX_HOME"], value);
    let claude = claude_sdk::extract_claude_sdk_config(&[], &[setting("CLAUDE_CONFIG_DIR", value)], None, vec![]).unwrap();
    assert_eq!(claude.env_vars["CLAUDE_CONFIG_DIR"], value);
    let mut cli = setting("", "kimi");
    cli.name = "acp_cli_command".into();
    let env = acp::acp_installation_environment(&[cli, setting("KIMI_CODE_HOME", value), setting("DSH_HOME", "wrong")]).unwrap();
    assert_eq!(env["KIMI_CODE_HOME"], value);
    assert!(!env.contains_key("DSH_HOME"));
}

fn test_db() -> LLMDatabase {
    let db = LLMDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db.conn.execute_batch("INSERT INTO llm_provider (id,name,api_type,description)
        VALUES (1,'A','opencode',''), (2,'B','antigravity',''), (3,'C','antigravity',''),
        (4,'D','antigravity',''), (5,'E','antigravity','')").unwrap();
    db
}

#[test]
fn test_opencode_four_directories_are_one_transaction() {
    let db = test_db();
    let temp = tempfile::tempdir().unwrap();
    let fields = |v: &str| XDG.iter().map(|k| (format!("agent_dir_{k}"), v.to_string())).collect::<HashMap<_,_>>();
    let original = fields(temp.path().to_str().unwrap());
    save_opencode(&db, 1, &original).unwrap();
    let stored = || db.get_llm_provider_config(1).unwrap().into_iter().map(|c| (c.name, c.value)).collect::<HashMap<_,_>>();
    assert_eq!(stored(), original);
    assert!(save_opencode(&db, 2, &original).is_err());
    let mut changed = fields("");
    changed.remove("agent_dir_XDG_DATA_HOME");
    assert!(save_opencode(&db, 1, &changed).is_err());
    changed.insert("agent_dir_XDG_DATA_HOME".into(), "missing".into());
    assert!(save_opencode(&db, 1, &changed).is_err());
    assert_eq!(stored(), original);
    db.conn.execute_batch("CREATE TRIGGER fail_second BEFORE INSERT ON llm_provider_config
        WHEN NEW.name='agent_dir_XDG_DATA_HOME' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert!(save_opencode(&db, 1, &fields("")).is_err());
    assert_eq!(stored(), original);
    db.conn.execute_batch("DROP TRIGGER fail_second").unwrap();
    save_opencode(&db, 1, &fields("")).unwrap();
    assert_eq!(stored(), fields(""));
}

#[test]
fn test_legacy_agy_migration_keeps_profiles_and_blocks_old_key_without_mutating_files() {
    let db = test_db();
    let sessions = rusqlite::Connection::open_in_memory().unwrap();
    crate::db::conversation_db::ensure_agent_session_table(&sessions).unwrap();
    sessions.execute_batch("INSERT INTO acp_session (conversation_id, agent_kind, provider_instance_id, session_id)
        VALUES (1,'antigravity',2,'old'), (2,'antigravity',3,'other')").unwrap();
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("2");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("settings.json"), "unchanged").unwrap();
    db.update_llm_provider_config(2, "acp_env_vars", "GEMINI_API_KEY=\nGOOGLE_API_KEY=\nGOOGLE_GENAI_USE_VERTEXAI=false").unwrap();
    db.conn.execute("INSERT INTO llm_provider (id,name,api_type,description) VALUES (6,'F','antigravity','')", []).unwrap();
    std::fs::create_dir(root.path().join("6")).unwrap();
    db.update_llm_provider_config(6, "acp_env_vars", "GOOGLE_API_KEY=fixture").unwrap();
    db.update_llm_provider_config(3, "antigravity_auth_method", "gemini-api-key").unwrap();
    db.update_llm_provider_config(3, "antigravity_api_key", "fixture").unwrap();
    db.update_llm_provider_config(4, "antigravity_auth_method", "oauth-personal").unwrap();
    db.update_llm_provider_config(5, "agent_dir_GEMINI_HOME", "custom").unwrap();
    let value = |id, key: &str| db.get_llm_provider_config(id).unwrap().into_iter().find(|c| c.name==key).map(|c| c.value);
    migrate_antigravity(&db, &sessions, root.path()).unwrap();
    assert_eq!(value(2,"agent_dir_GEMINI_HOME").unwrap(), home.to_string_lossy());
    assert_eq!(value(6,AGY_PENDING).as_deref(), Some("environment"));
    assert_eq!(value(2,AGY_PENDING).as_deref(), Some(""));
    let configs = db.get_llm_provider_config(2).unwrap();
    let mut env = HashMap::new();
    apply(&mut env, &configs, NATIVE).unwrap();
    let scope = session_scope(&configs, &env, NATIVE);
    assert!(!scope.is_empty());
    let restored = crate::db::conversation_db::ConversationDatabase::get_agent_session_id_for_instance_with_conn(
        &sessions, 1, "antigravity", Some(2), &scope).unwrap();
    assert_eq!(restored.as_deref(), Some("old"));
    assert_eq!(std::fs::read_to_string(home.join("settings.json")).unwrap(), "unchanged");
    assert_eq!(value(3,AGY_PENDING).as_deref(), Some("key"));
    assert!(crate::db::conversation_db::ConversationDatabase::get_agent_session_id_for_instance_with_conn(
        &sessions, 2, "antigravity", Some(3), "").unwrap().is_none());
    assert_eq!(value(3,"antigravity_api_key").as_deref(), Some("fixture"));
    assert!(crate::api::ai::agent_driver::native_agents::configuration(&[], &db.get_llm_provider_config(3).unwrap(), None).is_err());
    assert_eq!(value(4,AGY_PENDING).as_deref(), Some("missing"));
    assert!(!root.path().join("4").exists());
    db.update_llm_provider_config(2, "agent_dir_GEMINI_HOME", "").unwrap();
    db.update_llm_provider_config(3, AGY_PENDING, "").unwrap();
    migrate_antigravity(&db, &sessions, root.path()).unwrap();
    assert_eq!(value(2,"agent_dir_GEMINI_HOME").as_deref(),Some(""));
    assert_eq!(value(3,AGY_PENDING).as_deref(),Some(""));
    assert_eq!(value(5,"agent_dir_GEMINI_HOME").as_deref(), Some("custom"));
}

#[test]
fn test_two_live_homes_never_reuse_the_same_restore_scope() {
    use crate::api::ai::{claude_sdk, codex_app_server};
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let scopes = |path| {
        let codex = codex_app_server::extract_codex_app_server_config(&[], &[setting("CODEX_HOME", path)], None).unwrap();
        let claude = claude_sdk::extract_claude_sdk_config(&[], &[setting("CLAUDE_CONFIG_DIR", path)], None, vec![]).unwrap();
        [codex.directory_scope, claude.directory_scope]
    };
    let first = scopes(a.path().to_str().unwrap());
    let second = scopes(b.path().to_str().unwrap());
    for i in 0..2 {
        assert!(!first[i].is_empty());
        assert_ne!(first[i], second[i]);
        assert_eq!(scopes("")[i], "");
    }
}
