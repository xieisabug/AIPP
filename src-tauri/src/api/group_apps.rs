//! Group apps declare their presentation and member operations in plugin.json.
//! The dispatcher resolves the installed manifest and current actor for every write.
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use super::{
    assistant_api::{MCPServerWithTools, MCPToolInfo},
    butler_group, plugin_api,
};
use crate::db::{
    butler_group as group, conversation_db::ConversationDatabase, group_apps as records,
};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupApp {
    pub title: String,
    pub marker: Option<Marker>,
    #[serde(default)]
    pub decorations: Vec<Decoration>,
    pub receipts: Option<String>,
    pub card: Option<Card>,
    #[serde(skip)]
    pub tools: Vec<MemberTool>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Decoration {
    pub collection: String,
    pub label: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Marker {
    pub add: String,
    pub remove: String,
    pub badge: String,
    pub list: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub create_label: String,
    pub topic_label: String,
    pub close_label: String,
    #[serde(default)]
    pub choices: bool,
    pub submit_tool: String,
    #[serde(default)]
    pub card_only: bool,
    #[serde(default)]
    pub include_user: bool,
}

mod member_tools;
pub use member_tools::{Handler, MemberTool};

pub(crate) fn tool_name(name: &str) -> bool {
    name.starts_with("group_")
        && name.len() > 6
        && name.len() <= 48
        && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

fn permissions(spec: &GroupApp) -> Vec<&'static str> {
    let mut out = vec!["group.records"];
    if spec.card.is_some() {
        out.push("group.post");
    }
    if spec.receipts.is_some() {
        out.push("group.receipts.read");
    }
    out
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    id: i64,
    code: String,
    app: GroupApp,
    enabled: bool,
    error: Option<String>,
    records: Vec<records::Record>,
}

fn manifest(app: &AppHandle, id: i64) -> Result<(String, GroupApp)> {
    let db = crate::db::plugin_db::PluginDatabase::new(app)?;
    let m = plugin_api::authorized_manifest(&db, app, id, "group.records")
        .map_err(anyhow::Error::msg)?;
    let mut spec = m.contributions.group_app.context("插件未声明群应用")?;
    for permission in permissions(&spec).into_iter().skip(1) {
        plugin_api::authorized_manifest(&db, app, id, permission).map_err(anyhow::Error::msg)?;
    }
    spec.tools = m.contributions.agent_tools;
    ensure!(spec.tools.len() <= 64, "一个群应用最多可声明 64 个成员工具");
    let mut names = std::collections::HashSet::new();
    for t in &spec.tools {
        t.validate()?;
        ensure!(names.insert(&t.name), "插件内的成员工具名称重复");
    }
    if let Some(card) = &spec.card {
        ensure!(
            spec.tools
                .iter()
                .any(|t| t.name == card.submit_tool
                    && matches!(t.handler, Handler::CardResponse { .. })),
            "卡片缺少对应的提交工具"
        );
    }
    Ok((m.code, spec))
}

#[tauri::command]
pub async fn list_group_apps(
    app_handle: AppHandle,
    group_id: i64,
) -> Result<Vec<Installed>, String> {
    let app = app_handle.clone();
    butler_group::database(&app_handle, "读取群应用", move |conn| {
        group::get(conn, group_id)?;
        let mut result = Vec::new();
        for m in plugin_api::get_enabled_plugin_manifests(&app).map_err(anyhow::Error::msg)? {
            let Some(spec) = m.contributions.group_app else { continue };
            let id = m.plugin_id.context("群应用缺少插件编号")?;
            let enabled = records::enabled(conn, group_id, &m.code)?;
            let error =
                if enabled { manifest(&app, id).err().map(|e| e.to_string()) } else { None };
            let entries = if enabled && error.is_none() {
                records::list(conn, group_id, &m.code)?
            } else {
                vec![]
            };
            result.push(Installed {
                id,
                code: m.code,
                app: spec,
                enabled,
                error,
                records: entries,
            });
        }
        Ok(result)
    })
    .await
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Enable {
        enabled: bool,
    },
    Mark {
        seq: i64,
        active: bool,
    },
    Receipts {
        seq: i64,
    },
    ReceiptTotals {
        seqs: Vec<i64>,
    },
    Messages {
        uids: Vec<String>,
    },
    Create {
        key: String,
        topic: String,
        members: Vec<i64>,
        #[serde(default)]
        options: Vec<String>,
    },
    Close {
        key: String,
    },
    #[serde(rename_all = "camelCase")]
    Publish {
        key: String,
        body: String,
        card_type: String,
        record_collection: String,
        record_key: String,
        #[serde(default)]
        mentions: Vec<i64>,
    },
    Respond {
        key: String,
        value: String,
    },
    List {
        collection: String,
    },
    Context,
    Locate {
        uid: String,
    },
    // Plugin-private collections for custom views. Host collections begin with @.
    Put {
        collection: String,
        key: String,
        data: Value,
        uid: Option<String>,
    },
    Remove {
        collection: String,
        key: String,
    },
}

fn read_card(conn: &Connection, group: i64, code: &str, key: &str) -> Result<(i64, Value)> {
    let (post, data): (i64, String) = conn
        .query_row(
            "SELECT message_id,data FROM group_app_current
        WHERE group_id=?1 AND plugin=?2 AND collection='@cards' AND record_key=?3 AND deleted=0",
            params![group, code, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .context("本群没有这张卡片")?;
    Ok((post, serde_json::from_str(&data)?))
}

fn custom_collection(collection: &str, key: &str) -> Result<()> {
    ensure!(
        !collection.is_empty() && !collection.starts_with('@') && collection.len() <= 100,
        "群应用集合名无效"
    );
    ensure!(!key.is_empty() && key.len() <= 200, "记录标识无效");
    Ok(())
}

fn close_card(
    conn: &Connection,
    group_id: i64,
    code: &str,
    key: &str,
    card_only: bool,
) -> Result<()> {
    let (post, mut data) = read_card(conn, group_id, code, key)?;
    if data["status"] != "open" {
        return Ok(());
    }
    let answers_collection = format!("@answers/{key}");
    let mut query = conn.prepare("SELECT record_key,data FROM group_app_current
        WHERE group_id=?1 AND plugin=?2 AND collection=?3 AND deleted=0 ORDER BY record_key")?;
    let answers = query
        .query_map(params![group_id, code, answers_collection], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // Store each final answer separately to keep the card record within its size limit.
    let mut snapshot = serde_json::Map::new();
    let mut lines = Vec::new();
    for member in data["participants"].as_array().context("参与名单无效")? {
        let uid = member["uid"].as_str().context("成员标识无效")?;
        let found = answers.iter().find(|(actor, _)| actor == uid);
        let value = found.map(|(_, s)| serde_json::from_str::<String>(s)).transpose()?;
        if let Some(ref value) = value {
            records::put(
                conn,
                group_id,
                code,
                &format!("@closed/{key}"),
                uid,
                Some(post),
                Some(&json!(value)),
            )?;
            snapshot.insert(uid.to_owned(), Value::Bool(true));
        }
        if !card_only {
            lines.push(format!(
                "{}：{}",
                member["name"].as_str().unwrap_or("成员"),
                value.as_deref().unwrap_or("未答").chars().take(160).collect::<String>()
            ));
        }
    }
    data["status"] = json!("closed");
    data["answered"] = Value::Object(snapshot);
    records::put(conn, group_id, code, "@cards", key, Some(post), Some(&data))?;
    if !card_only {
        let summary = format!(
            "{} · 已结束\n{}",
            data["topic"].as_str().unwrap_or("群卡片"),
            lines.join("\n")
        );
        group::notice(conn, group_id, "notice", &summary)?;
    }
    Ok(())
}

fn create_card(
    app: &AppHandle,
    conn: &Connection,
    group_id: i64,
    code: &str,
    spec: &GroupApp,
    key: &str,
    topic: &str,
    ids: &[i64],
    options: &[String],
) -> Result<Value> {
    let card = spec.card.as_ref().context("插件未声明卡片")?;
    uuid::Uuid::parse_str(key).context("卡片编号无效")?;
    let topic = topic.trim();
    ensure!(!topic.is_empty() && topic.chars().count() <= 2000, "请输入 1 至 2000 字的问题");
    ensure!(!ids.is_empty(), "请选择参与成员");
    if card.choices {
        ensure!(
            (2..=30).contains(&options.len())
                && options.iter().all(|o| !o.trim().is_empty() && o.chars().count() <= 160)
                && options.iter().collect::<std::collections::HashSet<_>>().len() == options.len(),
            "需要 2 至 30 个互不重复的选项"
        );
    } else {
        ensure!(options.is_empty(), "本卡片不接受选项");
    }
    let active = group::active_members(conn, group_id)?;
    let mut participants = Vec::new();
    let mut mentions = Vec::new();
    for m in active.iter().filter(|m| ids.contains(&m.id)) {
        let uid =
            crate::sync::assistant_sync_id(app, m.assistant_id).map_err(anyhow::Error::msg)?;
        participants.push(json!({"uid":uid,"name":m.name}));
        mentions.push(format!("@{}", m.name));
    }
    ensure!(participants.len() == ids.len(), "参与名单包含已离群或重复的成员");
    if card.include_user {
        participants.push(json!({"uid":"user","name":"我"}));
    }
    let tool =
        spec.tools.iter().find(|t| t.name == card.submit_tool).context("卡片提交工具不存在")?;
    let Handler::CardResponse { card_parameter, .. } = &tool.handler else {
        anyhow::bail!("提交工具类型无效")
    };
    let choices = if options.is_empty() {
        String::new()
    } else {
        format!("\n可选项：{}", options.join("、"))
    };
    let body = format!(
        "{}\n{}{}\n{}\n请用 {} 提交，{} 为 {}。",
        card.create_label,
        topic,
        choices,
        mentions.join(" "),
        tool.name,
        card_parameter,
        key
    );
    let record = json!({"topic":topic,"participants":participants,"options":options,"status":"open"});
    let message = group::post_user_in(
        conn,
        group_id,
        &format!("group-card-{key}"),
        &body,
        None,
        &[],
        Some(ids),
    )?;
    group::route_in(conn, group_id, message.seq, ids, 1)?;
    let (post, _) = records::post(conn, group_id, message.seq)?;
    // An acknowledged request can be retried after participants have submitted or the card closed.
    let exists:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM group_app_current WHERE group_id=?1 AND plugin=?2 AND collection='@cards' AND record_key=?3)",
        params![group_id,code,key],|r|r.get(0))?;
    if !exists {
        records::put(conn, group_id, code, "@cards", key, Some(post), Some(&record))?;
    }
    Ok(json!({"seq":message.seq}))
}

#[tauri::command]
pub async fn group_app_action(
    app_handle: AppHandle,
    group_id: i64,
    plugin_id: i64,
    action: Action,
) -> Result<Value, String> {
    super::butler_api::ensure_butler_enabled(&app_handle).await?;
    let app = app_handle.clone();
    let publish =
        matches!(action, Action::Create { .. } | Action::Publish { .. } | Action::Close { .. });
    let writing = !matches!(
        action,
        Action::ReceiptTotals { .. }
            | Action::Messages { .. }
            | Action::Receipts { .. }
            | Action::List { .. }
            | Action::Context
            | Action::Locate { .. }
    );
    let value = butler_group::database(&app_handle, "群应用操作", move |conn| {
        apply_action(&app, conn, group_id, plugin_id, action, writing)
    })
    .await?;
    if writing {
        let _ = app_handle.emit("group_apps_changed", group_id);
        if publish {
            butler_group::changed(&app_handle, group_id);
        } else {
            crate::sync::schedule_sync_after_local_change(&app_handle);
        }
    }
    Ok(value)
}

fn apply_action(
    app: &AppHandle,
    conn: &mut Connection,
    group_id: i64,
    plugin_id: i64,
    action: Action,
    writing: bool,
) -> Result<Value> {
    if matches!(action, Action::Enable { enabled: false }) {
        let m = plugin_api::get_enabled_plugin_manifests(app)
            .map_err(anyhow::Error::msg)?
            .into_iter()
            .find(|m| m.plugin_id == Some(plugin_id) && m.contributions.group_app.is_some())
            .context("群应用已卸载")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        group::get(&tx, group_id)?;
        records::put(&tx, group_id, &m.code, "@enabled", "", None, None)?;
        tx.commit()?;
        return Ok(Value::Null);
    }
    let (code, spec) = manifest(app, plugin_id)?;
    let tx = conn.transaction_with_behavior(if writing {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    })?;
    group::get(&tx, group_id)?;
    if !matches!(action, Action::Enable { .. }) {
        ensure!(records::enabled(&tx, group_id, &code)?, "本群已停用该插件");
    }
    let mut result = Value::Null;
    match action {
        Action::Enable { enabled } => {
            records::put(
                &tx,
                group_id,
                &code,
                "@enabled",
                "",
                None,
                enabled.then_some(&Value::Bool(true)),
            )?;
            if enabled && !spec.tools.is_empty() {
                tools_for(app, &tx, group_id)?;
            }
        }
        Action::Mark { seq, active } => {
            ensure!(spec.marker.is_some(), "插件未声明消息标记");
            let (post, uid) = records::post(&tx, group_id, seq)?;
            records::put(
                &tx,
                group_id,
                &code,
                "@markers",
                &uid,
                Some(post),
                active.then_some(&Value::Bool(true)),
            )?;
        }
        Action::Receipts { seq } => {
            ensure!(spec.receipts.is_some(), "插件未声明已读回执");
            result = json!(records::receipts(&tx, group_id, seq)?);
        }
        Action::ReceiptTotals { seqs } => {
            ensure!(spec.receipts.is_some(), "插件未声明已读回执");
            result = json!(records::receipt_totals(&tx, group_id, &seqs)?);
        }
        Action::Messages { uids } => {
            ensure!(uids.len() <= 100, "一次最多读取 100 条群消息");
            let db = crate::db::plugin_db::PluginDatabase::new(app)?;
            plugin_api::authorized_manifest(&db, &app, plugin_id, "conversation.read")
                .map_err(anyhow::Error::msg)?;
            let mut rows = Vec::new();
            for uid in uids {
                let seq: Option<i64> = tx
                    .query_row(
                        "SELECT local_seq FROM butler_group_position WHERE group_id=?1 AND uid=?2",
                        params![group_id, uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(seq) = seq {
                    let m = group::message(&tx, group_id, seq)?;
                    if m.kind == "message" {
                        rows.push(json!({"messageUid":uid,"seq":seq,"body":m.body,"speaker":if m.sender_member.is_none(){"我"}else{&m.sender_name},"createdAt":m.created_at}));
                    }
                }
            }
            result = json!(rows);
        }
        Action::Create { key, topic, members, options } => {
            result =
                create_card(app, &tx, group_id, &code, &spec, &key, &topic, &members, &options)?;
        }
        Action::Publish { key, body, card_type, record_collection, record_key, mentions } => {
            let db = crate::db::plugin_db::PluginDatabase::new(app)?;
            plugin_api::authorized_manifest(&db, app, plugin_id, "group.post")
                .map_err(anyhow::Error::msg)?;
            uuid::Uuid::parse_str(&key).context("卡片编号无效")?;
            custom_collection(&record_collection, &record_key)?;
            ensure!(!card_type.is_empty() && card_type.len() <= 100, "卡片类型无效");
            let roster = group::active_members(&tx, group_id)?;
            ensure!(
                mentions.iter().all(|id| roster.iter().any(|m| m.id == *id)),
                "参与成员已不在群内"
            );
            let request = format!("group-app-{plugin_id}-{key}");
            let post =
                group::post_user_in(&tx, group_id, &request, &body, None, &[], Some(&mentions))?;
            if mentions.is_empty() {
                tx.execute("UPDATE butler_chat_group_message SET route_state='done' WHERE group_id=?1 AND seq=?2 AND route_state='pending'",params![group_id,post.seq])?;
            } else {
                group::route_in(&tx, group_id, post.seq, &mentions, 1)?;
            }
            let (id, _) = records::post(&tx, group_id, post.seq)?;
            records::put(
                &tx,
                group_id,
                &code,
                "@customCards",
                &key,
                Some(id),
                Some(
                    &json!({"cardType":card_type,"collection":record_collection,"key":record_key}),
                ),
            )?;
            result = json!({"seq":post.seq});
        }
        Action::List { collection } => {
            result=json!(records::list(&tx,group_id,&code)?.into_iter().filter(|r|r.collection==collection)
                    .map(|r|json!({"collection":r.collection,"key":r.key,"data":r.data,"messageUid":r.message_uid,"seq":r.seq})).collect::<Vec<_>>());
        }
        Action::Context => {
            let mut members = Vec::new();
            for m in group::active_members(&tx, group_id)? {
                members.push(json!({"assistantId":m.assistant_id,"memberId":m.id,"assistantUid":crate::sync::assistant_sync_id(app,m.assistant_id).map_err(anyhow::Error::msg)?,"name":m.name,"active":true}));
            }
            result = json!({"groupId":group_id,"groupUid":crate::db::conversation_identity::get(&tx,group_id)?,"members":members});
        }
        Action::Locate { uid } => {
            result = json!(tx
                .query_row(
                    "SELECT local_seq FROM butler_group_position WHERE group_id=?1 AND uid=?2",
                    params![group_id, uid],
                    |r| r.get::<_, i64>(0)
                )
                .optional()?
                .context("群消息已不存在")?);
        }
        Action::Respond { key, value } => {
            submit(&tx, group_id, &code, "user", &key, &value)?;
        }
        Action::Close { key } => {
            let card = spec.card.as_ref().context("插件未声明卡片")?;
            close_card(&tx, group_id, &code, &key, card.card_only)?;
        }
        Action::Put { collection, key, data, uid } => {
            custom_collection(&collection, &key)?;
            let post=uid.map(|uid|tx.query_row("SELECT m.id FROM butler_group_position p JOIN butler_chat_group_message m
                    ON m.group_id=p.group_id AND m.seq=p.local_seq WHERE p.group_id=?1 AND p.uid=?2",params![group_id,uid],|r|r.get::<_,i64>(0))).transpose()?;
            records::put(&tx, group_id, &code, &collection, &key, post, Some(&data))?;
        }
        Action::Remove { collection, key } => {
            custom_collection(&collection, &key)?;
            records::put(&tx, group_id, &code, &collection, &key, None, None)?;
        }
    }
    tx.commit()?;
    Ok(result)
}

fn tools_for(
    app: &AppHandle,
    conn: &Connection,
    group: i64,
) -> Result<Vec<(i64, String, MemberTool)>> {
    let mut stmt=conn.prepare("SELECT plugin FROM group_app_current WHERE group_id=?1 AND collection='@enabled' AND deleted=0 ORDER BY plugin")?;
    let codes =
        stmt.query_map([group], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    let mut result = Vec::new();
    if codes.is_empty() {
        return Ok(result);
    }
    let registry = crate::db::plugin_db::PluginDatabase::new(app)?;
    let mut seen = std::collections::HashSet::new();
    for plugin in registry.get_plugins()? {
        if !codes.contains(&plugin.folder_name) || !seen.insert(plugin.folder_name.clone()) {
            continue;
        }
        if !registry.get_plugin_status(plugin.plugin_id)?.is_some_and(|s| s.is_active) {
            continue;
        }
        let id = plugin.plugin_id;
        let (code, spec) = match manifest(app, id) {
            Ok(spec) => spec,
            Err(error) => {
                tracing::warn!(plugin = %plugin.folder_name, %error, "group app tools unavailable");
                continue;
            }
        };
        for (slot, tool) in spec.tools.into_iter().enumerate() {
            ensure!(
                !result.iter().any(|(_, _, t): &(_, _, MemberTool)| t.name == tool.name),
                "已启用的群应用声明了同名工具 {}",
                tool.name
            );
            result.push((id * 64 + slot as i64, code.clone(), tool));
        }
    }
    Ok(result)
}

pub(crate) fn inject(
    app: &AppHandle,
    servers: &mut [MCPServerWithTools],
    kind: &str,
    conversation: Option<i64>,
) -> Result<(), String> {
    if kind != group::MEMBER_KIND {
        return Ok(());
    }
    let Some(id) = conversation else { return Ok(()) };
    let mut inner = || -> Result<()> {
        let db = ConversationDatabase::new(app)?;
        let conn = db.get_connection()?;
        let group:Option<i64>=conn.query_row("SELECT group_id FROM butler_chat_group_member WHERE conversation_id=?1 AND active=1",[id],|r|r.get(0)).optional()?;
        let Some(group) = group else { return Ok(()) };
        let tools = tools_for(app, &conn, group)?;
        if tools.is_empty() {
            return Ok(());
        }
        let server = servers
            .iter_mut()
            .find(|s| s.command.as_deref() == Some("aipp:agent"))
            .context("群成员工具服务不可用")?;
        for (id, _, tool) in tools {
            ensure!(!server.tools.iter().any(|t| t.name == tool.name), "群工具与现有工具重名");
            // Runtime-only identities stay within JS's exact integer range and never enter the global MCP catalog.
            server.tools.push(MCPToolInfo {
                id: (1i64 << 48) + id,
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: tool.input_schema.to_string(),
                is_enabled: true,
                is_auto_run: true,
            });
        }
        Ok(())
    };
    inner().map_err(|e| format!("{e:#}"))
}

fn submit(
    conn: &Connection,
    group: i64,
    code: &str,
    uid: &str,
    key: &str,
    answer: &str,
) -> Result<()> {
    let answer = answer.trim();
    ensure!(!answer.is_empty() && answer.chars().count() <= 4000, "答复应为 1 至 4000 字");
    let (post, card) = read_card(conn, group, code, key)?;
    ensure!(card["status"] == "open", "卡片已结束");
    ensure!(
        card["participants"].as_array().is_some_and(|p| p.iter().any(|m| m["uid"] == uid)),
        "你不在参与名单里"
    );
    if let Some(options) = card["options"].as_array().filter(|v| !v.is_empty()) {
        ensure!(options.iter().any(|v| v == answer), "请选择卡片中的有效选项");
    }
    records::put(
        conn,
        group,
        code,
        &format!("@answers/{key}"),
        uid,
        Some(post),
        Some(&json!(answer)),
    )
}

pub(crate) async fn dispatch(
    app: &AppHandle,
    conversation: i64,
    name: String,
    args: Value,
) -> Result<Value, String> {
    let handle = app.clone();
    let group = butler_group::database(app, "群成员提交", move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (group, assistant): (i64, i64) = tx
            .query_row(
                "SELECT group_id,assistant_id FROM butler_chat_group_member
            WHERE conversation_id=?1 AND active=1 AND EXISTS(SELECT 1 FROM butler_chat_group_turn t
            WHERE t.member_id=butler_chat_group_member.id AND t.state='running')",
                [conversation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .context("只有本群正在执行的成员可以提交")?;
        let (_, code, tool) = tools_for(&handle, &tx, group)?
            .into_iter()
            .find(|(_, _, t)| t.name == name)
            .context("本群未启用该工具")?;
        let uid = crate::sync::assistant_sync_id(&handle, assistant).map_err(anyhow::Error::msg)?;
        tool.apply(&tx, group, &code, &uid, &args)?;
        tx.commit()?;
        Ok(group)
    })
    .await?;
    let _ = app.emit("group_apps_changed", group);
    crate::sync::schedule_sync_after_local_change(app);
    Ok(json!({"saved":true}))
}
