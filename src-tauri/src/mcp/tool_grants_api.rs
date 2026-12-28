use super::*;

fn read_task(app: &AppHandle, id: Option<i64>) -> Result<Option<ScheduledTask>, String> {
    let Some(id) = id else { return Ok(None) };
    ScheduledTaskDatabase::new(app)
        .map_err(|e| e.to_string())?
        .read_task(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "定时任务已删除".to_string())
        .map(Some)
}

fn fields(tool: &MCPServerTool) -> Vec<String> {
    let schema: Value =
        serde_json::from_str(tool.parameters.as_deref().unwrap_or("{}")).unwrap_or_default();
    schema["properties"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default()
}

#[tauri::command]
pub(crate) fn tool_grant_catalog(
    app: AppHandle,
    assistant_id: Option<i64>,
    server_id: Option<i64>,
    task_id: Option<i64>,
) -> Result<Value, String> {
    let task = read_task(&app, task_id)?;
    let task_hash = task.as_ref().map(task_key).unwrap_or_default();
    let assistant_id = task.as_ref().map(|t| t.assistant_id).or(assistant_id);
    let db = MCPDatabase::new(&app).map_err(|e| e.to_string())?;
    super::super::apps::init(&db.conn)?;
    let assistants = AssistantDatabase::new(&app)
        .and_then(|db| db.get_assistants())
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|a| assistant_id.is_none_or(|id| id == a.id))
        .map(|a| json!({"id":a.id,"name":a.name}))
        .collect::<Vec<_>>();
    let mut servers = Vec::new();
    for server in db.get_mcp_servers().map_err(|e| e.to_string())? {
        if server.is_builtin || server_id.is_some_and(|id| id != server.id) {
            continue;
        }
        let mut tools = Vec::new();
        if let Ok(connection) = connection_key(&db, &server) {
            for tool in db.get_mcp_server_tools(server.id).map_err(|e| e.to_string())? {
                if tool.is_enabled && grantable_tool(&tool.tool_name) {
                    tools.push(json!({"name":tool.tool_name,"description":tool.tool_description,
                        "fingerprint":approval_key(&connection,&tool,&task_hash),"fields":fields(&tool),
                        "schema":serde_json::from_str::<Value>(tool.parameters.as_deref().unwrap_or("{}")).unwrap_or_default()}));
                }
            }
        }
        servers.push(json!({"id":server.id,"name":server.name,"tools":tools}));
    }
    let mut stmt = db
        .conn
        .prepare(
            "SELECT id,assistant,server,tool,conversation,fingerprint,conditions,expires,last_used
        FROM tool_grant WHERE task=?1 AND (?1<>0 OR ?2 IS NULL OR assistant=?2) AND (?3 IS NULL OR server=?3)
        AND (session='' OR session=?4) ORDER BY last_used DESC,id DESC",
        )
        .map_err(|e| e.to_string())?;
    let rules = stmt.query_map(params![task_id.unwrap_or_default(),assistant_id,server_id,SESSION.as_str()],|row|{
        let raw:String=row.get(6)?;
        Ok(json!({"id":row.get::<_,i64>(0)?,"assistant_id":row.get::<_,i64>(1)?,"server_id":row.get::<_,i64>(2)?,
            "tool":row.get::<_,String>(3)?,"conversation_id":row.get::<_,i64>(4)?,"fingerprint":row.get::<_,String>(5)?,
            "conditions":serde_json::from_str::<Value>(&raw).unwrap_or_default(),
            "expires":row.get::<_,Option<i64>>(7)?,"last_used":row.get::<_,Option<i64>>(8)?}))
    }).map_err(|e|e.to_string())?.collect::<rusqlite::Result<Vec<_>>>().map_err(|e|e.to_string())?;
    let mut stmt = db.conn.prepare("SELECT grant_id,assistant,server,tool,conversation,reason,used FROM tool_grant_use
        WHERE task=?1 AND (?1<>0 OR ?2 IS NULL OR assistant=?2) AND (?3 IS NULL OR server=?3) ORDER BY id DESC LIMIT 50").map_err(|e|e.to_string())?;
    let history = stmt.query_map(params![task_id.unwrap_or_default(),assistant_id,server_id],|r|Ok(json!({
        "id":r.get::<_,i64>(0)?,"assistant_id":r.get::<_,i64>(1)?,"server_id":r.get::<_,i64>(2)?,"tool":r.get::<_,String>(3)?,
        "conversation_id":r.get::<_,i64>(4)?,"reason":r.get::<_,String>(5)?,"used":r.get::<_,i64>(6)?
    }))).map_err(|e|e.to_string())?.collect::<rusqlite::Result<Vec<_>>>().map_err(|e|e.to_string())?;
    Ok(json!({"assistants":assistants,"servers":servers,"rules":rules,"history":history}))
}

#[derive(Deserialize)]
pub(crate) struct Selection {
    name: String,
    fingerprint: String,
    conditions: Value,
}

#[derive(Deserialize)]
pub(crate) struct Change {
    assistant_id: i64,
    server_id: i64,
    task_id: Option<i64>,
    conversation_id: Option<i64>,
    expires: Option<i64>,
    tools: Vec<Selection>,
    source: Option<Source>,
    edit_id: Option<i64>,
}

fn validate_conditions(conditions: &Value) -> Result<(), String> {
    let fields = conditions.as_object().ok_or("请使用参数名和精确值组成的 JSON 对象")?;
    for (name, value) in fields {
        let key = name.to_lowercase();
        if key.trim().is_empty()
            || [
                "password",
                "secret",
                "token",
                "authorization",
                "credential",
                "api_key",
                "apikey",
                "cookie",
            ]
            .iter()
            .any(|s| key.contains(s))
            || value.as_str().is_some_and(|s| s.contains("<vault:") || s.contains("vault://"))
        {
            return Err("请勿把凭据或保险箱引用作为授权条件".into());
        }
        if !value.is_boolean() && !value.is_number() && !value.is_string() {
            return Err("参数限制只支持文本、数字和布尔值".into());
        }
    }
    Ok(())
}

fn save(
    db: &MCPDatabase,
    change: &Change,
    task_hash: &str,
    pending: Option<&Context>,
) -> Result<(), String> {
    let cid = change.conversation_id.unwrap_or_default();
    let task = change.task_id.unwrap_or_default();
    if change.edit_id.is_some() && change.tools.len() != 1 {
        return Err("请一次编辑一条规则".into());
    }
    if change.tools.is_empty()
        || change.expires.is_some_and(|v| v <= chrono::Utc::now().timestamp())
    {
        return Err("请选择工具并设置未来的到期时间".into());
    }
    if cid < 0 || task < 0 || (cid != 0 && task != 0) || (task != 0 && pending.is_some()) {
        return Err("授权范围无效".into());
    }
    if let Some(ctx) = pending {
        if ctx.assistant_id != change.assistant_id
            || ctx.server_id != change.server_id
            || (cid != 0 && cid != ctx.conversation_id)
            || !change.tools.iter().any(|t| t.name == ctx.tool && t.fingerprint == ctx.fingerprint)
        {
            return Err("请求与所选工具不符，请重新审批".into());
        }
    } else if cid != 0 && change.edit_id.is_none() {
        return Err("本会话允许须从审批卡发起".into());
    }
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let server = db.get_mcp_server(change.server_id).map_err(|e| e.to_string())?;
    let key = connection_key(db, &server)?;
    let all = db.get_mcp_server_tools(server.id).map_err(|e| e.to_string())?;
    let session = if cid != 0 { SESSION.as_str() } else { "" };
    for selected in &change.tools {
        validate_conditions(&selected.conditions)?;
        let tool = all
            .iter()
            .find(|t| t.tool_name == selected.name && t.is_enabled)
            .ok_or("工具已禁用或移除")?;
        if !grantable_tool(&selected.name)
            || all.iter().filter(|t| t.tool_name == selected.name).count() != 1
            || approval_key(&key, tool, task_hash) != selected.fingerprint
        {
            return Err("连接、工具或任务已变化，请重新打开授权设置".into());
        }
        // Never widen an existing restriction from the one-click approval path.
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM tool_grant WHERE assistant=? AND server=? AND tool=?
            AND conversation=? AND session=? AND task=?",
                params![change.assistant_id, server.id, tool.tool_name, cid, session, task],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if existing != change.edit_id {
            return Err("该工具已有规则或规则已变化，请在管理授权中编辑或撤销后重试".into());
        }
        if let Some(id) = existing {
            tx.execute("DELETE FROM tool_grant WHERE id=?", [id]).map_err(|e| e.to_string())?;
        }
        tx.execute("INSERT INTO tool_grant(assistant,server,tool,conversation,session,task,fingerprint,conditions,expires)
            VALUES(?,?,?,?,?,?,?,?,?)",params![change.assistant_id,server.id,tool.tool_name,cid,session,task,selected.fingerprint,
                selected.conditions.to_string(),change.expires]).map_err(|e|e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "tool_grants_tests.rs"]
mod tests;

#[tauri::command]
pub(crate) async fn save_tool_grants(window: tauri::WebviewWindow, app: AppHandle, mut change: Change) -> Result<(), String> {
    if !matches!(window.label(), "config" | "schedule" | "chat_ui" | "ask" | "butler_experiment")
        || (change.task_id.is_some() && window.label() != "schedule")
    {
        return Err("请在对应窗口核对授权".into());
    }
    let pending = match change.source.take() {
        Some(source) => {
            Some(tool_grant_context(app.clone(), source).await.ok_or("审批已结束，请刷新")?)
        }
        None => None,
    };
    let task = read_task(&app, change.task_id)?;
    if task.as_ref().is_some_and(|t| t.assistant_id != change.assistant_id) {
        return Err("任务执行助手已变化".into());
    }
    AssistantDatabase::new(&app)
        .and_then(|db| db.get_assistant(change.assistant_id))
        .map_err(|e| e.to_string())?;
    let db = MCPDatabase::new(&app).map_err(|e| e.to_string())?;
    save(&db, &change, &task.as_ref().map(task_key).unwrap_or_default(), pending.as_ref())
}

#[tauri::command]
pub(crate) fn revoke_tool_grants(window: tauri::WebviewWindow, app: AppHandle, ids: Vec<i64>) -> Result<(), String> {
    if !matches!(window.label(), "config" | "schedule" | "chat_ui" | "ask" | "butler_experiment") {
        return Err("请在授权管理窗口操作".into());
    }
    let db = MCPDatabase::new(&app).map_err(|e| e.to_string())?;
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    for id in ids {
        tx.execute("DELETE FROM tool_grant WHERE id=?", [id]).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}
