use super::*;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Default)]
pub(crate) struct ContactFolders {
    folders: Vec<Folder>,
    stars: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct Folder {
    id: String,
    kind: String,
    name: String,
    members: Vec<String>,
}

/// 只投影「助手」标签。调用方拿到的都是本机助手编号，群聊与助手可有相同名称和编号。
#[derive(Default)]
pub(crate) struct AssistantFolders {
    pub names: Vec<String>,
    pub membership: HashMap<i64, String>,
    pub starred: HashSet<i64>,
}

impl ContactFolders {
    pub(crate) fn assistant_folders(self) -> AssistantFolders {
        fn assistant_id(key: &str) -> Option<i64> {
            key.strip_prefix("assistant:")?.parse().ok()
        }
        let mut result = AssistantFolders::default();
        for folder in self.folders.into_iter().filter(|folder| folder.kind == "assistant") {
            for id in folder.members.iter().filter_map(|key| assistant_id(key)) {
                result.membership.insert(id, folder.name.clone());
            }
            result.names.push(folder.name);
        }
        result.starred = self.stars.iter().filter_map(|key| assistant_id(key)).collect();
        result
    }
}

fn read(db: &Connection) -> Result<ContactFolders, String> {
    let raw: Option<String> = db.query_row(
        "SELECT value FROM feature_config WHERE feature_code='butler_contacts' AND key='folders'",
        [], |row| row.get(0),
    ).optional().map_err(|e| e.to_string())?;
    match raw {
        None => Ok(ContactFolders::default()),
        Some(value) => serde_json::from_str(&value).map_err(|e| format!("读取分组失败：{e}")),
    }
}

impl ContactFolders {
    fn local(&self, sync: &Connection) -> Result<Self, String> {
        let mut result = self.clone();
        let mut assigned = HashSet::new();
        for folder in &mut result.folders {
            folder.members = local_order(sync, &folder.members)?;
            folder.members.retain(|id| assigned.insert(id.clone()));
        }
        let mut unique = HashSet::new();
        result.stars = local_order(sync, &self.stars)?;
        result.stars.retain(|id| unique.insert(id.clone()));
        Ok(result)
    }

    fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        let mut members = HashSet::new();
        for folder in &self.folders {
            if !matches!(folder.kind.as_str(), "assistant" | "group")
                || Uuid::parse_str(&folder.id).is_err() || !ids.insert(&folder.id)
            {
                return Err("无效的分组标识".into());
            }
            let name = folder.name.trim();
            if name.is_empty() || name.chars().count() > 32 || name != folder.name
                || matches!(name, "特别关心" | "未分组") || !names.insert((&folder.kind, name))
            {
                return Err("分组名称无效或已存在".into());
            }
            for member in &folder.members {
                if !member.starts_with(&format!("{}:", folder.kind)) || !members.insert(member) {
                    return Err("分组成员重复或类型不匹配".into());
                }
            }
        }
        Ok(())
    }
}

// A device can receive the folder snapshot before the assistant or conversation.
// Keep those references on edits, but never put a local numeric ID into sync.
fn portable_members(
    sync: &Connection,
    assistants: &Connection,
    groups: &Connection,
    previous: &[String],
    members: &[String],
) -> Result<Vec<String>, String> {
    let mut result = portable_order(sync, assistants, groups, members)?;
    for entry in previous {
        if let Some((kind, uid)) = split_entry(entry) {
            if find_local_id_by_object_id(sync, kind, uid)?.is_none() {
                result.push(entry.clone());
            }
        }
    }
    Ok(result)
}

fn store_folders(
    system: &mut Connection,
    sync: &Connection,
    assistants: &Connection,
    groups: &Connection,
    expected: &ContactFolders,
    mut next: ContactFolders,
) -> Result<(), String> {
    next.validate()?;
    let tx = system.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let previous = read(&tx)?;
    if previous.local(sync)? != *expected {
        return Err("分组已在其他窗口或设备更新，请刷新后重试".into());
    }
    for folder in &mut next.folders {
        let old = previous.folders.iter().find(|f| f.id == folder.id && f.kind == folder.kind)
            .map(|f| f.members.as_slice()).unwrap_or_default();
        folder.members = portable_members(sync, assistants, groups, old, &folder.members)?;
    }
    next.stars = portable_members(sync, assistants, groups, &previous.stars, &next.stars)?;
    let json = serde_json::to_string(&next).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO feature_config(feature_code,key,value,data_type) VALUES('butler_contacts','folders',?1,'string')
         ON CONFLICT(feature_code,key) DO UPDATE SET value=excluded.value",
        [json],
    ).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_butler_contact_folders(app_handle: AppHandle) -> Result<ContactFolders, String> {
    tokio::task::spawn_blocking(move || {
        let system = open_data_db(&get_db_path(&app_handle, "system.db")?)?;
        read(&system)?.local(&order_sync_db(&app_handle)?)
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_butler_contact_folders(
    app_handle: AppHandle,
    expected: ContactFolders,
    folders: ContactFolders,
) -> Result<(), String> {
    let app = app_handle.clone();
    tokio::task::spawn_blocking(move || {
        let mut system = open_data_db(&get_db_path(&app, "system.db")?)?;
        let sync = order_sync_db(&app)?;
        let assistants = open_data_db(&get_db_path(&app, "assistant.db")?)?;
        let groups = open_data_db(&get_db_path(&app, "conversation.db")?)?;
        store_folders(&mut system, &sync, &assistants, &groups, &expected, folders)
    }).await.map_err(|e| e.to_string())??;
    notify_change(&app_handle).await
}

#[cfg(test)]
#[path = "butler_folders_tests.rs"]
mod tests;
