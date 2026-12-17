//! Both contact tabs and assistant settings share one stable order. Folder
//! membership is independent, so settings can reorder without moving contacts.
use super::*;

#[path = "butler_folders.rs"]
pub(crate) mod folders;

fn setting(db: &Connection) -> Result<Option<Vec<String>>, String> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM feature_config WHERE feature_code='butler_contacts' AND key='order'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    raw.map(|s| serde_json::from_str(&s).map_err(|e| format!("读取管家联系人顺序失败：{e}")))
        .transpose()
}

fn split_entry(entry: &str) -> Option<(&str, &str)> {
    let (kind, id) = entry.split_once(':')?;
    match kind {
        "assistant" => Some(("assistant", id)),
        "group" => Some(("conversation", id)),
        _ => None,
    }
}

fn portable_order(
    sync: &Connection,
    assistants: &Connection,
    groups: &Connection,
    local: &[String],
) -> Result<Vec<String>, String> {
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    for entry in local {
        let (kind, number) = split_entry(entry).ok_or("无效的联系人类型")?;
        let id: i64 = number.parse().map_err(|_| "无效的联系人编号")?;
        let (db, sql) = if kind == "assistant" {
            (assistants, "SELECT EXISTS(SELECT 1 FROM assistant WHERE id=?1)")
        } else {
            (groups, "SELECT EXISTS(SELECT 1 FROM conversation WHERE id=?1 AND conversation_kind='butler_group')")
        };
        if !db.query_row(sql, [id], |r| r.get::<_, bool>(0)).map_err(|e| e.to_string())? {
            continue; // The row may have been deleted since the window last refreshed.
        }
        let identity = match kind {
            "conversation" => format!("group:{}", map_conversation_identity(groups, sync, id)?),
            "assistant" if id == 1 => {
                format!("assistant:{}", upsert_official_object_map(sync, kind, kind, id)?)
            }
            _ => format!("assistant:{}", ensure_object_id(sync, kind, kind, id)?),
        };
        if seen.insert(identity.clone()) {
            order.push(identity);
        }
    }
    Ok(order)
}

fn local_order(sync: &Connection, order: &[String]) -> Result<Vec<String>, String> {
    let mut local = Vec::new();
    for entry in order {
        if let Some((kind, uid)) = split_entry(entry) {
            if let Some(id) = find_local_id_by_object_id(sync, kind, uid)? {
                let prefix = if kind == "conversation" { "group" } else { "assistant" };
                local.push(format!("{prefix}:{id}"));
            }
        }
    }
    Ok(local)
}

// 列表接口只调整展示顺序。群聊、尚未同步的助手和旧身份别名都不占用助手名额。
fn sort_assistants<T>(items: &mut [T], order: &[String], id: impl Fn(&T) -> i64) {
    let mut positions = HashMap::new();
    for (index, key) in order.iter().enumerate() {
        if let Some(("assistant", number)) = split_entry(key) {
            if let Ok(assistant) = number.parse::<i64>() {
                positions.entry(assistant).or_insert(index);
            }
        }
    }
    items.sort_by_key(|item| {
        let assistant = id(item);
        (positions.get(&assistant).copied().unwrap_or(usize::MAX), assistant)
    });
}

pub(crate) fn order_assistants<T>(app: &AppHandle, items: &mut [T], id: impl Fn(&T) -> i64) {
    if items.len() < 2 {
        return;
    }
    let read = || -> Result<Vec<String>, String> {
        let system = open_data_db(&get_db_path(app, "system.db")?)?;
        let Some(order) = setting(&system)? else { return Ok(Vec::new()) };
        local_order(&order_sync_db(app)?, &order)
    };
    let order = read().unwrap_or_else(|error| {
        warn!(%error, "读取助手顺序失败，按本机编号显示");
        Vec::new()
    });
    sort_assistants(items, &order, id);
}

// Keep slots for entries still downloading or temporarily absent from this view.
fn merge_visible(previous: &[String], visible: &[String]) -> Vec<String> {
    let included: HashSet<_> = visible.iter().collect();
    let mut next = visible.iter();
    let mut merged = Vec::new();
    for item in previous {
        if included.contains(item) {
            if let Some(replacement) = next.next() {
                merged.push(replacement.clone());
            }
        } else {
            merged.push(item.clone());
        }
    }
    merged.extend(next.cloned());
    merged
}

fn store(
    db: &mut Connection,
    sync: &Connection,
    visible: &[String],
    groups_in_default_order: &[String],
    import_only: bool,
) -> Result<bool, String> {
    if visible.is_empty() {
        return Ok(false);
    }
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let previous = setting(&tx)?;
    if import_only && previous.is_some() {
        return Ok(false);
    }
    // A merged assistant may have an older UUID still present in this setting.
    // Canonicalize known aliases while retaining identities not downloaded yet.
    let mut canonical = Vec::new();
    let mut seen = HashSet::new();
    for entry in previous.iter().flatten() {
        let Some((kind, uid)) = split_entry(entry) else {
            continue;
        };
        let mut key = entry.clone();
        if let Some(id) = find_local_id_by_object_id(sync, kind, uid)? {
            if let Some(current) = find_object_id(sync, kind, id)? {
                let prefix = if kind == "conversation" { "group" } else { "assistant" };
                key = format!("{prefix}:{current}");
            }
        }
        if seen.insert(key.clone()) {
            canonical.push(key);
        }
    }
    // The rail appends new groups before new assistants. When only assistants
    // are shown, reserve those group slots even on the very first reorder.
    for group in groups_in_default_order {
        if seen.insert(group.clone()) {
            canonical.push(group.clone());
        }
    }
    let merged = merge_visible(&canonical, visible);
    if previous.as_ref() == Some(&merged) {
        return Ok(false);
    }
    let json = serde_json::to_string(&merged).map_err(|e| e.to_string())?;
    tx.execute("INSERT INTO feature_config(feature_code,key,value,data_type) VALUES('butler_contacts','order',?1,'string')
        ON CONFLICT(feature_code,key) DO UPDATE SET value=excluded.value", [json]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

#[derive(PartialEq)]
enum OrderSource {
    Legacy,
    Contacts,
    Assistants,
}

fn write(
    app: &AppHandle,
    system: &mut Connection,
    sync: &Connection,
    entries: &[String],
    source: OrderSource,
) -> Result<bool, String> {
    let assistants = open_data_db(&get_db_path(app, "assistant.db")?)?;
    let groups = open_data_db(&get_db_path(app, "conversation.db")?)?;
    let portable = portable_order(sync, &assistants, &groups, entries)?;
    let mut group_order = Vec::new();
    if source == OrderSource::Assistants
        && crate::db::butler_group::table_exists(&groups, "butler_chat_group").map_err(|e| e.to_string())?
    {
        let rows = crate::db::butler_group::list(&groups).map_err(|e| e.to_string())?;
        for group in rows {
            group_order.push(format!("group:{}", map_conversation_identity(&groups, sync, group.id)?));
        }
    }
    store(system, sync, &portable, &group_order, source == OrderSource::Legacy)
}

async fn notify_change(app: &AppHandle) -> Result<(), String> {
    schedule_sync_after_local_change(app);
    emit_sync_domain_events(app, &HashSet::from(["system.feature_config".to_string()])).await
}

fn order_sync_db(app: &AppHandle) -> Result<Connection, String> {
    let db = open_sync_db(app)?;
    let ready: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sync_object_map')",
        [], |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    if !ready {
        ensure_sync_db(app)?;
    }
    Ok(db)
}

#[tauri::command]
pub async fn get_butler_contact_order(
    app_handle: AppHandle,
    legacy: Option<Vec<String>>,
) -> Result<Vec<String>, String> {
    let app = app_handle.clone();
    let (order, changed) = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let mut system = open_data_db(&get_db_path(&app, "system.db")?)?;
        let current = setting(&system)?;
        if current.is_none() && legacy.as_ref().is_none_or(Vec::is_empty) {
            return Ok((Vec::new(), false));
        }
        let sync = order_sync_db(&app)?;
        if let Some(order) = current {
            return Ok((local_order(&sync, &order)?, false));
        }
        let changed = write(&app, &mut system, &sync, legacy.as_deref().unwrap_or_default(), OrderSource::Legacy)?;
        Ok((local_order(&sync, &setting(&system)?.unwrap_or_default())?, changed))
    })
    .await
    .map_err(|e| format!("读取管家联系人顺序失败：{e}"))??;
    if changed {
        notify_change(&app_handle).await?;
    }
    Ok(order)
}

#[tauri::command]
pub async fn save_butler_contact_order(
    app_handle: AppHandle,
    order: Vec<String>,
    assistants_only: Option<bool>,
) -> Result<(), String> {
    let app = app_handle.clone();
    let changed = tokio::task::spawn_blocking(move || {
        let mut system = open_data_db(&get_db_path(&app, "system.db")?)?;
        let source = if assistants_only == Some(true) { OrderSource::Assistants } else { OrderSource::Contacts };
        write(&app, &mut system, &order_sync_db(&app)?, &order, source)
    })
    .await
    .map_err(|e| format!("保存管家联系人顺序失败：{e}"))??;
    if changed {
        notify_change(&app_handle).await?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "butler_order_tests.rs"]
mod tests;
