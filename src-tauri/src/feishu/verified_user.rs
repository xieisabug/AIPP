use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use super::types::{split_allowlist, EXPERIMENTAL_FEATURE_CODE};
use crate::db::{conversation_db::ConversationDatabase, system_db::{FeatureConfig, SystemDatabase}};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerifiedUser {
    pub open_id: String,
    pub verified_at: String,
}

fn legacy_sender(conn: &Connection, verified_at: &str) -> rusqlite::Result<Option<String>> {
    // Old versions recorded the successful reply immediately before writing feishu_verified_app.
    // Only offer a historical account if both the reply and the inbound history identify one sender.
    conn.query_row(
        "SELECT MIN(s.external_user_id) FROM external_channel_message_delivery d
         JOIN external_channel_relay_scope s ON s.id=d.scope_id
         JOIN message m ON m.id=d.local_message_id
         JOIN external_channel_message_link l ON l.channel=s.channel AND l.direction='inbound'
           AND l.external_message_id=s.anchor_external_message_id AND l.external_user_id=s.external_user_id
         WHERE s.channel='feishu' AND s.origin='feishu' AND d.status='sent' AND d.updated_time=?1
           AND m.message_type IN ('assistant','response')
         HAVING COUNT(DISTINCT s.external_user_id)=1 AND
           (SELECT COUNT(DISTINCT external_user_id) FROM external_channel_message_link
            WHERE channel='feishu' AND direction='inbound')=1",
        [verified_at], |r| r.get(0),
    ).optional()
}

pub(super) fn candidate(history: &ConversationDatabase, db: &SystemDatabase, app_id: &str) -> Result<Option<VerifiedUser>, String> {
    let Some(time) = db.conn.query_row(
        "SELECT created_time FROM system_config WHERE key='feishu_verified_app' AND value=?1",
        [app_id], |r| r.get::<_, String>(0),
    ).optional().map_err(|e| e.to_string())? else { return Ok(None) };
    let saved = db.get_config("feishu_verified_sender").map_err(|e| e.to_string())?;
    let id = if !saved.is_empty() {
        let (owner_app, sender): (String, String) = serde_json::from_str(&saved).map_err(|e| e.to_string())?;
        (owner_app == app_id).then_some(sender)
    } else {
        let conn = history.get_connection().map_err(|e| e.to_string())?;
        legacy_sender(&conn, &time).map_err(|e| e.to_string())?
    };
    Ok(id.filter(|id| super::registration::valid_owner(id))
        .map(|open_id| VerifiedUser { open_id, verified_at: time }))
}

pub(super) fn record(db: &SystemDatabase, app_id: &str, open_id: &str) -> rusqlite::Result<bool> {
    if !super::registration::valid_owner(open_id) { return Ok(false); }
    let tx = db.conn.unchecked_transaction()?;
    let changed = tx.execute(
        "INSERT INTO system_config(key,value) SELECT 'feishu_verified_app',?1 WHERE EXISTS
         (SELECT 1 FROM feature_config WHERE feature_code='experimental' AND key='butler_feishu_app_id' AND value=?1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value, created_time=CURRENT_TIMESTAMP", [app_id])?;
    if changed == 0 { return Ok(false); }
    tx.execute("INSERT INTO system_config(key,value) VALUES('feishu_verified_sender',?1)
                ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [serde_json::json!([app_id, open_id]).to_string()])?;
    tx.commit()?;
    Ok(true)
}

fn confirm_account(db: &SystemDatabase, history: &ConversationDatabase, app_id: &str, open_id: &str) -> Result<FeatureConfig, String> {
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let setting = |key| db.get_feature_config(EXPERIMENTAL_FEATURE_CODE, key).map_err(|e| e.to_string());
    if !setting("butler_feishu_app_id")?.is_some_and(|s| s.value == app_id)
        || !candidate(history, db, app_id)?.is_some_and(|u| u.open_id == open_id) {
        return Err("机器人或验证账号已变更，请核对当前显示的账号后再确认。".into());
    }
    let key = "butler_feishu_allowed_open_ids";
    if let Some(current) = setting(key)? {
        let ids = split_allowlist(&current.value);
        if !ids.is_empty() && !ids.contains(open_id) {
            return Err("允许的用户已在其他窗口变更，请在高级设置中核对。".into());
        }
        if ids.contains(open_id) { return Ok(current); }
    }
    tx.execute("INSERT INTO feature_config(feature_code,key,value,data_type,description)
        VALUES('experimental',?1,?2,'string','') ON CONFLICT(feature_code,key) DO UPDATE SET value=excluded.value",
        params![key, open_id]).map_err(|e| e.to_string())?;
    let entry = setting(key)?.ok_or("未能保存飞书用户")?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(entry)
}

#[tauri::command]
pub(crate) async fn confirm_feishu_group_user(app: AppHandle, app_id: String, open_id: String) -> Result<(), String> {
    let state = app.state::<crate::FeatureConfigState>();
    {
        let mut configs = state.configs.lock().await;
        let mut map = state.config_feature_map.lock().await;
        let db = SystemDatabase::new(&app).map_err(|e| e.to_string())?;
        let history = ConversationDatabase::new(&app).map_err(|e| e.to_string())?;
        let entry = confirm_account(&db, &history, &app_id, &open_id)?;
        configs.retain(|c| c.feature_code != EXPERIMENTAL_FEATURE_CODE || c.key != entry.key);
        map.entry(EXPERIMENTAL_FEATURE_CODE.into()).or_default().insert(entry.key.clone(), entry.clone());
        configs.push(entry);
    }
    let _ = app.emit("feature_config_changed", ());
    crate::sync::schedule_sync_after_local_change(&app);
    super::runtime::refresh_runtime(&app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_successful_reply_records_only_the_current_app_and_never_grants_access() {
        let db = SystemDatabase { conn: Connection::open_in_memory().unwrap() };
        db.create_tables().unwrap();
        db.conn.execute("INSERT INTO feature_config(feature_code,key,value,data_type)
            VALUES('experimental','butler_feishu_app_id','cli_bot','string')", []).unwrap();
        assert!(!record(&db, "cli_previous", "ou_user").unwrap());
        assert!(!record(&db, "cli_bot", "").unwrap());
        assert!(db.get_config("feishu_verified_sender").unwrap().is_empty());
        assert!(record(&db, "cli_bot", "ou_user").unwrap());
        assert_eq!(db.get_config("feishu_verified_app").unwrap(), "cli_bot");
        assert_eq!(db.get_config("feishu_verified_sender").unwrap(), r#"["cli_bot","ou_user"]"#);
        assert!(db.get_feature_config(EXPERIMENTAL_FEATURE_CODE, "butler_feishu_allowed_open_ids").unwrap().is_none());
        let (history, _keeper) = ConversationDatabase::shared_in_memory();
        assert!(confirm_account(&db, &history, "cli_previous", "ou_user").is_err());
        assert!(confirm_account(&db, &history, "cli_bot", "ou_other").is_err());
        for _ in 0..2 {
            assert_eq!(confirm_account(&db, &history, "cli_bot", "ou_user").unwrap().value, "ou_user");
        }
        db.conn.execute("UPDATE feature_config SET value='ou_other' WHERE key='butler_feishu_allowed_open_ids'", []).unwrap();
        assert!(confirm_account(&db, &history, "cli_bot", "ou_user").is_err());
        assert_eq!(db.get_feature_config(EXPERIMENTAL_FEATURE_CODE, "butler_feishu_allowed_open_ids").unwrap().unwrap().value, "ou_other");
    }

    #[test]
    fn legacy_account_requires_an_unambiguous_successful_reply_at_verification_time() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE external_channel_message_link(channel,direction,external_message_id,external_user_id);
            CREATE TABLE external_channel_message_delivery(scope_id,local_message_id,status,updated_time);
            CREATE TABLE external_channel_relay_scope(id,channel,origin,anchor_external_message_id,external_user_id);
            CREATE TABLE message(id,message_type);
            INSERT INTO external_channel_message_link VALUES('feishu','inbound','om_dm','ou_person');
            INSERT INTO external_channel_relay_scope VALUES(1,'feishu','feishu','om_dm','ou_person');
            INSERT INTO message VALUES(3,'response');
            INSERT INTO external_channel_message_delivery VALUES(1,3,'failed','then')").unwrap();
        assert_eq!(legacy_sender(&conn, "then").unwrap(), None);
        conn.execute("UPDATE external_channel_message_delivery SET status='sent'", []).unwrap();
        assert_eq!(legacy_sender(&conn, "later").unwrap(), None);
        assert_eq!(legacy_sender(&conn, "then").unwrap().as_deref(), Some("ou_person"));
        conn.execute("INSERT INTO external_channel_message_link VALUES('feishu','inbound','om_2','ou_other')", []).unwrap();
        assert_eq!(legacy_sender(&conn, "then").unwrap(), None);
    }
}
