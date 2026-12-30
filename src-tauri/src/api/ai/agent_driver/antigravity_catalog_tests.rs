use super::*;

#[test]
fn test_model_catalog_antigravity_reopen_and_failed_refresh_preserve_account_models() {
    let db = LLMDatabase { conn: Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let first = Catalog::bind(&db.conn, 7, "account-a").unwrap();
    let models = vec![("a".into(), "Account A".into())];
    first.save(&db.conn, &models, false).unwrap();
    let reopened = Catalog::bind(&db.conn, 7, "account-a").unwrap();
    assert!(reopened.save(&db.conn, &vec![], true).is_err());
    assert_eq!(reopened.read(&db.conn).unwrap(), Some(models.clone()));
    assert!(Catalog::bind(&db.conn, 8, "account-a").unwrap().read(&db.conn).unwrap().is_none());
    let changed = Catalog::bind(&db.conn, 7, "account-b").unwrap();
    assert!(first.save(&db.conn, &models, false).is_err());
    assert!(changed.read(&db.conn).unwrap().is_none());
}

#[tokio::test]
async fn test_antigravity_effort_cache_reopens_per_account_and_model() {
    let mut db = LLMDatabase { conn: Connection::open_in_memory().unwrap() };
    db.conn.execute_batch("CREATE TABLE antigravity_model_catalog (
        provider_id INTEGER PRIMARY KEY, scope TEXT NOT NULL, generation TEXT NOT NULL, models TEXT);
        INSERT INTO antigravity_model_catalog VALUES (7, 'a', 'old-generation', '[[\"a\",\"A\"]]');").unwrap();
    db.create_tables().unwrap();
    let first = Catalog::bind(&db.conn, 7, "a").unwrap();
    assert_eq!(first.generation, "old-generation");
    let model = "family/v2.0";
    let advertised = serde_json::json!([{"value": "high", "label": "High"}]);
    let levels = first.effort_options(&mut db.conn, model, async { Ok(advertised) }).await.unwrap();
    assert_eq!(levels[0].value, "high");
    let fixed = first.effort_options(&mut db.conn, "fixed", async { Ok(serde_json::json!([])) }).await.unwrap();
    assert!(fixed.is_empty());

    let reopened = Catalog::bind(&db.conn, 7, "a").unwrap();
    let models = reopened.read(&db.conn).unwrap().unwrap();
    reopened.save(&db.conn, &models, false).unwrap();
    assert!(reopened.save(&db.conn, &vec![], true).is_err());
    for (code, expected) in [(model, levels), ("fixed", fixed)] {
        assert_eq!(reopened.effort_options(&mut db.conn, code, async { panic!("unexpected probe") }).await.unwrap(), expected);
    }

    let other = Catalog::bind(&db.conn, 8, "a").unwrap();
    let changed = Catalog::bind(&db.conn, 7, "b").unwrap();
    for account in [other, changed] {
        assert_eq!(account.effort_options(&mut db.conn, model, async { Err("probe failed".into()) }).await.unwrap_err(), "probe failed");
    }
    assert!(first.effort_options(&mut db.conn, model, async { Ok(serde_json::json!([])) }).await.is_err());
}

#[tokio::test]
async fn test_antigravity_effort_cache_retries_after_error_and_manual_refresh() {
    let mut db = LLMDatabase { conn: Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let catalog = Catalog::bind(&db.conn, 7, "a").unwrap();
    let code = super::super::DEFAULT_MODEL;
    for result in [Err("offline".into()), Ok(serde_json::json!([{}]))] {
        assert!(catalog.effort_options(&mut db.conn, code, async { result }).await.is_err());
    }
    catalog.effort_options(&mut db.conn, code, async { Ok(serde_json::json!([])) }).await.unwrap();
    catalog.save(&db.conn, &vec![("a".into(), "A".into())], true).unwrap();
    assert!(catalog.save(&db.conn, &vec![("old".into(), "Stale".into())], false).is_err());
    let refreshed = Catalog::bind(&db.conn, 7, "a").unwrap();
    assert_ne!(catalog.generation, refreshed.generation);
    assert_eq!(refreshed.read(&db.conn).unwrap().unwrap()[0].0, "a");
    let levels = refreshed.effort_options(&mut db.conn, code, async {
        Ok(serde_json::json!([{"value": "low", "label": "Low"}]))
    }).await.unwrap();
    assert_eq!(levels[0].value, "low");
}
