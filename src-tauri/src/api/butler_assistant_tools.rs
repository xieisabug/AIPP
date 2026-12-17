//! Read-only discovery and bounded collaboration inspection for every Butler assistant.
use anyhow::{ensure, Context};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use crate::db::{assistant_db::AssistantDatabase, conversation_db::ConversationDatabase};
use crate::mcp::builtin_mcp::templates::BuiltinToolInfo;
use crate::db::assistant_db::Assistant;
use crate::sync::butler_order::folders::{get_butler_contact_folders, AssistantFolders};
use std::collections::HashMap;

pub fn definitions() -> Vec<BuiltinToolInfo> {
    vec![
        BuiltinToolInfo {
            name: "list_assistants".into(),
            description: "查找管家助手。folders 返回助手分组和人数，folder 按组名精确筛选，可叠加姓名或简介关键词。返回职责、分组、特别关心、是否自己、私聊工作状态和收件人 to。按组协作时用 message_bot 逐人传 to 和 folder，跳过自己。查询不会创建会话。".into(),
            input_schema: json!({"type":"object","properties":{
                "folder": folder_schema(),
                "folders_only":{"type":"boolean","description":"只列分组及人数，不读取各助手状态。"},
                "query":{"type":"string","maxLength":512,"description":"在选定范围内按助手姓名或简介搜索。"},
                "after_id":{"type":"integer","minimum":0,"description":"下一页填上次返回的 next_after_id，保留原筛选条件。"},
                "limit":{"type":"integer","minimum":1,"maximum":50}
            }}),
        },
        BuiltinToolInfo { name:"get_assistant_details".into(), description:"按需查看助手详情。默认 profile/runtime；可选 tools、skills、prompt。工具状态区分直接注入和动态发现，不代表已验证外部服务可用。prompt 仅返回配置正文，非会话历史。".into(), input_schema:json!({"type":"object","required":["assistant_id"],"properties":{
            "assistant_id":{"type":"integer","minimum":1},"sections":{"type":"array","items":{"type":"string","enum":["profile","runtime","tools","skills","prompt"]}},
            "offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":50},
            "prompt_offset":{"type":"integer","minimum":0},"prompt_limit":{"type":"integer","minimum":1,"maximum":12000}}}) },
        BuiltinToolInfo { name:"get_assistant_exchange".into(), description:"查看自己参与的助手协作。传 exchange_id 查看该次协作的轮次、状态和可选往来正文；省略则分页列出最近协作。答复会自动回流，不要轮询。".into(), input_schema:json!({"type":"object","properties":{
            "exchange_id":{"type":"integer","minimum":1},"include_context":{"type":"boolean","default":false},
            "before_id":{"type":"integer","minimum":1},"limit":{"type":"integer","minimum":1,"maximum":50}}}) },
        BuiltinToolInfo { name:"stop_assistant_exchange".into(), description:"停止自己参与的某次协作所在的整条工作链：撤销尚未投递的请求/答复，打断链上正在运行的回合、待执行工具与待答问题，并停止它派出的独立任务；记录原因。已提交的外部操作无法撤销，返回的 report 会写明实际打断了什么、哪些无法确认已停止。重复调用幂等。".into(), input_schema:json!({"type":"object","required":["exchange_id","reason"],"properties":{
            "exchange_id":{"type":"integer","minimum":1},"reason":{"type":"string","minLength":1,"maxLength":1000}}}) },
    ]
}

pub fn is_tool(name: &str) -> bool {
    matches!(name,"list_assistants"|"get_assistant_details"|"get_assistant_exchange"|"stop_assistant_exchange")
}

fn number(args: &Value, key: &str, default: usize, max: usize) -> anyhow::Result<usize> {
    let Some(value) = args.get(key) else { return Ok(default) };
    let value = value.as_u64().context(format!("{key} 必须为非负整数"))?;
    ensure!(value <= max as u64, "{key} 最大为 {max}");
    Ok(value as usize)
}
fn limit(args: &Value) -> anyhow::Result<usize> {
    let value = number(args,"limit",20,50)?;
    ensure!(value>0,"limit 必须大于 0"); Ok(value)
}
fn positive(args: &Value, key: &str) -> anyhow::Result<i64> {
    args[key].as_i64().filter(|v| *v>0).context(format!("{key} 必须为正整数"))
}
fn page(items: Vec<Value>, offset: usize, limit: usize) -> Value {
    let total=items.len();
    let next=(offset.saturating_add(limit)<total).then_some(offset.saturating_add(limit));
    json!({"items":items.into_iter().skip(offset).take(limit).collect::<Vec<_>>(),"total":total,"next_offset":next})
}
fn clip(s: &str, limit: usize) -> String { s.chars().take(limit).collect() }

fn contact(conn: &Connection, assistant_id: i64) -> anyhow::Result<Option<i64>> {
    let main = conn.query_row("SELECT c.id FROM butler_main_state s JOIN conversation c
        ON c.id=s.butler_conversation_id WHERE c.assistant_id=?1 AND c.conversation_kind='butler_main'",
        [assistant_id], |r| r.get(0)).optional()?;
    if main.is_some() { return Ok(main); }
    Ok(crate::db::butler_contact::current(conn, assistant_id)?)
}

async fn runtime(app: &AppHandle, assistant_id: i64) -> anyhow::Result<Value> {
    let (conversation_id,queued,waiting_reply)={
        let conn=ConversationDatabase::new(app)?.get_connection()?;
        let id=contact(&conn,assistant_id)?;
        let queued: i64=conn.query_row("SELECT count(*) FROM butler_peer_exchange WHERE target=?1 AND state='queued'",[id],|r|r.get(0))?;
        let waiting_reply: i64=conn.query_row("SELECT count(*) FROM butler_peer_exchange WHERE owner=?1 AND watch_completion IS NULL AND state IN ('queued','sending','waiting','returning','reply_sending')",[id],|r|r.get(0))?;
        (id,queued,waiting_reply)
    };
    let Some(id)=conversation_id else { return Ok(json!({"conversation_id":null,"state":"not_started"})) };
    let running=app.state::<crate::state::activity_state::ConversationActivityManager>().get_runtime_state(id).await;
    let waiting_permission=!app.state::<crate::mcp::builtin_mcp::OperationState>().list_permission_requests_for_conversation(id).await.is_empty()
        || !app.state::<crate::api::ai::acp::AcpPermissionState>().list_requests_for_conversation(id).await.is_empty();
    let waiting_user=!app.state::<crate::mcp::builtin_mcp::interaction::InteractionState>().list_requests_for_conversation(id).await.is_empty();

    let state=if waiting_permission {"waiting_permission"} else if waiting_user {"waiting_user"} else if running.is_running {"running"} else if queued>0 {"queued"} else if waiting_reply>0 {"waiting_assistant"} else {"idle"};
    Ok(json!({"conversation_id":id,"state":state,"runtime_phase":running.phase,"queued_requests":queued,"waiting_replies":waiting_reply,"observed_at":chrono::Utc::now()}))
}

pub(crate) fn folder_schema() -> Value {
    json!({"type":"string","minLength":1,"maxLength":32,
        "description":"助手分组全名，也可填「特别关心」或「未分组」。与群聊无关。"})
}

pub(super) async fn assistant_folders(app: &AppHandle) -> anyhow::Result<AssistantFolders> {
    let local = get_butler_contact_folders(app.clone()).await.map_err(anyhow::Error::msg)?;
    Ok(local.assistant_folders())
}

fn folder_filter<'a>(args: &'a Value, folders: &AssistantFolders) -> anyhow::Result<Option<&'a str>> {
    let Some(raw) = args.get("folder") else { return Ok(None) };
    let name = raw.as_str().context("folder 必须是助手分组名称")?.trim();
    ensure!(!name.is_empty() && name.chars().count() <= 32, "folder 必须为 1 至 32 个字符");
    ensure!(matches!(name, "特别关心" | "未分组") || folders.names.iter().any(|f| f == name),
        "未找到助手分组「{name}」，请用 list_assistants(folders_only=true) 核对分组名称");
    Ok(Some(name))
}

fn in_folder(folders: &AssistantFolders, assistant: &Assistant, name: &str) -> bool {
    if super::butler_api::is_butler_system_assistant(assistant) {
        return false;
    }
    match name {
        "特别关心" => folders.starred.contains(&assistant.id),
        "未分组" => !folders.membership.contains_key(&assistant.id),
        _ => folders.membership.get(&assistant.id).is_some_and(|folder| folder == name),
    }
}

pub(super) fn check_recipient_folder(args: &Value, folders: &AssistantFolders, assistant: &Assistant) -> anyhow::Result<()> {
    if let Some(name) = folder_filter(args, folders)? {
        ensure!(in_folder(folders, assistant, name),
            "助手 #{} 不在「{name}」中，未发起协作。请重新查询该分组", assistant.id);
    }
    Ok(())
}

pub(super) async fn verify_recipient(app: &AppHandle, args: &Value, assistant: &Assistant) -> anyhow::Result<()> {
    if args.get("folder").is_none() { return Ok(()); }
    let folders = assistant_folders(app).await?;
    check_recipient_folder(args, &folders, assistant)
}

fn search_assistants(
    args: &Value,
    mut assistants: Vec<Assistant>,
    names: &HashMap<i64, String>,
    folders: &AssistantFolders,
    caller: Option<i64>,
) -> anyhow::Result<Value> {
    let filter = folder_filter(args, folders)?;
    let only = args.get("folders_only").map(|v| v.as_bool().context("folders_only 必须为布尔值"))
        .transpose()?.unwrap_or(false);
    let query = args.get("query").map(|q| q.as_str().context("query 必须为字符串"))
        .transpose()?.unwrap_or("").trim().to_lowercase();
    ensure!(query.chars().count() <= 512, "query 最多 512 字符");
    let after = number(args, "after_id", 0, i64::MAX as usize)? as i64;
    let limit = limit(args)?;
    // 先按本机实际存在的助手统计，已删除或尚未同步的成员不计入人数。
    let mut counts = HashMap::<&str, usize>::new();
    for assistant in &assistants {
        if super::butler_api::is_butler_system_assistant(assistant) { continue; }
        let folder = folders.membership.get(&assistant.id).map(String::as_str).unwrap_or("未分组");
        *counts.entry(folder).or_default() += 1;
        if folders.starred.contains(&assistant.id) {
            *counts.entry("特别关心").or_default() += 1;
        }
    }
    let catalog: Vec<_> = std::iter::once("特别关心")
        .chain(folders.names.iter().map(String::as_str))
        .chain(std::iter::once("未分组"))
        .map(|name| json!({"name":name, "count":counts.get(name).copied().unwrap_or(0)}))
        .collect();
    if only {
        return Ok(json!({"folders":catalog}));
    }

    assistants.sort_by_key(|a| a.id);
    let mut items = Vec::new();
    let mut next = None;
    for assistant in assistants {
        if assistant.id <= after || filter.is_some_and(|name| !in_folder(folders, &assistant, name)) {
            continue;
        }
        let id = assistant.id;
        let name = names.get(&id).unwrap_or(&assistant.name);
        let description = assistant.description.as_deref().unwrap_or_default();
        if !format!("{name}\n{description}").to_lowercase().contains(&query) { continue; }
        if items.len() == limit {
            next = items.last().map(|item: &Value| item["assistant_id"].clone());
            break;
        }
        let is_self = caller == Some(id);
        items.push(json!({
            "assistant_id":id, "name":name, "description":clip(description, 300),
            "assistant_type":assistant.assistant_type,
            "is_chief":super::butler_api::is_butler_system_assistant(&assistant),
            "is_self":is_self, "to":(!is_self).then(|| format!("#{id}")),
            "folder":folders.membership.get(&id), "starred":folders.starred.contains(&id)
        }));
    }
    Ok(json!({"folders":catalog,"assistants":items,"next_after_id":next}))
}

pub async fn tool(app: &AppHandle, current: i64, caller: Option<i64>, name: &str, args: &Value) -> anyhow::Result<Value> {
    // Called only after the shared Butler conversation guard in butler_peer::tool.
    if matches!(name,"get_assistant_exchange"|"stop_assistant_exchange") {
        let conn=ConversationDatabase::new(app)?.get_connection()?;
        let args=args.clone(); let name=name.to_owned();
        let mut result=tokio::task::spawn_blocking(move || exchange_tool(&conn,current,&name,&args)).await??;
        if name_is_stop(result.get("operation")) {
            let chain=result["chain"].as_i64().context("停止协作缺少工作链")?;
            let note=super::butler_peer::stop_chain_work(app,chain,Some(current)).await?;
            result["stopped"]=json!(true);
            result["report"]=json!(note);
            result["instruction"]=json!("这项工作及其下级协作已停止；report 写明实际打断了哪些执行、哪些无法确认已停止，向用户如实说明，不要声称全部已撤销。");
        }
        return Ok(result);
    }
    let names = super::butler_peer::bot_names(app).await?;
    let db = AssistantDatabase::new(app)?;
    if name == "list_assistants" {
        let folders = assistant_folders(app).await?;
        let mut result = search_assistants(args, db.get_assistants()?, &names, &folders, caller)?;
        if let Some(items) = result.get_mut("assistants").and_then(Value::as_array_mut) {
            for item in items {
                let id = item["assistant_id"].as_i64().context("缺少助手编号")?;
                item["runtime"] = runtime(app, id).await?;
            }
        }
        return Ok(result);
    }
    ensure!(name=="get_assistant_details","未知助手工具 {name}");
    let id=positive(args,"assistant_id")?;
    let assistant=db.get_assistant(id).with_context(||format!("找不到助手 #{id}"))?;
    let sections=sections(args)?;
    let offset=number(args,"offset",0,1_000_000)?; let limit=limit(args)?;
    let mut result=json!({"assistant_id":id,"name":names.get(&id).unwrap_or(&assistant.name)});
    for section in sections {
        match section.as_str() {
            "profile"=> {
                let folders = assistant_folders(app).await?;
                let models=db.get_assistant_model(id)?;
                result["profile"]=json!({"folder":folders.membership.get(&id),"starred":folders.starred.contains(&id),
                    "description":assistant.description,"assistant_type":assistant.assistant_type,
                    "is_chief":super::butler_api::is_butler_system_assistant(&assistant),
                    "models":models.iter().map(|m|json!({"provider_id":m.provider_id,"model_code":m.model_code,"alias":m.alias})).collect::<Vec<_>>()});
            },
            "runtime"=> {result["runtime"]=runtime(app,id).await?;},
            "prompt"=> {
                let text=db.get_assistant_prompt(id)?.into_iter().map(|p|p.prompt).collect::<Vec<_>>().join("\n\n");
                let start=number(args,"prompt_offset",0,10_000_000)?;
                let count=number(args,"prompt_limit",6000,12000)?; ensure!(count>0,"prompt_limit 必须大于 0");
                let total=text.chars().count();
                result["prompt"]=json!({"text":text.chars().skip(start).take(count).collect::<String>(),"total_chars":total,"next_offset":(start+count<total).then_some(start+count),"source":"configured_assistant_prompt"});
            },
            "skills"=> {
                let mut skills=super::skill_api::get_enabled_assistant_skills_internal(app,id).await?;
                skills.sort_by(|a,b|a.identifier.cmp(&b.identifier));
                result["skills"]=page(skills.into_iter().map(|s|json!({"identifier":s.identifier,"name":s.display_name,"description":s.metadata.description,"source":s.source_type,"available":s.exists})).collect(),offset,limit);
            },
            "tools"=> {
                let mut info=crate::mcp::collect_mcp_info_for_assistant(app,id,None,None).await?;
                if assistant.assistant_type == Some(4) && !info.dynamic_loading_enabled {
                    info.enabled_servers=super::assistant_api::get_assistant_mcp_servers_with_tools(app.clone(),id).await
                        .map_err(anyhow::Error::msg)?.into_iter().filter(|s|s.is_enabled).collect();
                }
                crate::mcp::butler_tools::inject(app,&mut info.enabled_servers,"butler_contact")?;
                let contact_id=contact(&ConversationDatabase::new(app)?.get_connection()?,id)?;
                let mcp_db=crate::db::mcp_db::MCPDatabase::new(app)?;
                let mut tools=Vec::new();
                for server in info.enabled_servers {
                    for tool in server.tools.into_iter().filter(|t|t.is_enabled) {
                        let direct=crate::mcp::builtin_mcp::templates::is_dynamic_loading_fixed_tool(server.command.as_deref(),&tool.name,true);
                        let loaded=if info.dynamic_loading_enabled&&!direct {
                            contact_id.map(|cid|mcp_db.is_tool_loaded_for_conversation(cid,server.id,&tool.name)).transpose()?.unwrap_or(false)
                        } else {false};
                        tools.push(json!({"server_id":server.id,"server":server.name,"name":tool.name,"description":clip(&tool.description,800),
                            "availability":if !info.dynamic_loading_enabled||direct {"direct"} else if loaded {"loaded_via_call_mcp_tool"} else {"requires_loading"},
                            "injected_by_butler":crate::mcp::butler_tools::is_direct_tool("butler_contact",server.command.as_deref(),&tool.name)}));
                    }
                }
                tools.sort_by_key(|t|(t["server_id"].as_i64().unwrap_or(0),t["name"].as_str().unwrap_or("").to_owned()));
                result["tools"]=page(tools,offset,limit);
                result["tools"]["scope"]=json!("Butler MCP configuration; external service connectivity and native-agent tools are not probed");
            },
            _=> unreachable!(),
        }
    }
    Ok(result)
}

fn name_is_stop(operation: Option<&Value>) -> bool { operation.and_then(Value::as_str)==Some("stop") }
fn sections(args: &Value) -> anyhow::Result<Vec<String>> {
    let values=match args.get("sections") {
        Some(v)=>v.as_array().context("sections 必须为数组")?.clone(),
        None=>vec![json!("profile"),json!("runtime")],
    };
    let mut result=Vec::new();
    for value in values {
        let name=value.as_str().context("section 必须为字符串")?;
        ensure!(matches!(name,"profile"|"runtime"|"tools"|"skills"|"prompt"),"未知详情分区 {name}");
        if !result.iter().any(|v|v==name) {result.push(name.to_owned())}
    }
    Ok(result)
}

pub(super) fn exchange_tool(conn: &Connection, current: i64, name: &str, args: &Value) -> anyhow::Result<Value> {
    let id=args.get("exchange_id").map(|_|positive(args,"exchange_id")).transpose()?;
    let root=if let Some(id)=id {
        Some(conn.query_row("SELECT root FROM butler_peer_exchange WHERE id=?1 AND (owner=?2 OR target=?2)",params![id,current],|r|r.get::<_,i64>(0))
            .optional()?.context(format!("协作 #{id} 不存在或当前会话 #{current} 未参与"))?)
    } else {None};
    if name=="stop_assistant_exchange" {
        let root=root.context("停止协作需要 exchange_id")?;
        let reason=args["reason"].as_str().map(str::trim).filter(|s|!s.is_empty()&&s.chars().count()<=1000).context("reason 必须为 1 至 1000 字符")?;
        let chain:i64=conn.query_row("SELECT coalesce(chain,root) FROM butler_peer_exchange WHERE root=?1 LIMIT 1",[root],|r|r.get(0))?;
        let tx=conn.unchecked_transaction()?;
        crate::db::butler_peer::stop(&tx,root,current)?;
        tx.execute("INSERT OR IGNORE INTO butler_peer_stop(root,conversation_id,reason) VALUES (?1,?2,?3)",params![root,current,reason])?;
        tx.commit()?;
        // 打断仍在运行的下级执行由异步调用方完成（重复停止是幂等的）。
        return Ok(json!({"operation":"stop","root":root,"chain":chain,"stopped":true}));
    }
    let limit=limit(args)?;
    let before=args.get("before_id").map(|_|positive(args,"before_id")).transpose()?.unwrap_or(i64::MAX);
    let context=args.get("include_context").map(|v|v.as_bool().context("include_context 必须为布尔值")).transpose()?.unwrap_or(false);
    let body=if context {"body,reply"} else {"NULL,NULL"};
    let mut stmt=conn.prepare(&format!("SELECT id,root,owner,target,sender,recipient,state,round_no,max_rounds,stop_requested,error,{body},watch_completion FROM butler_peer_exchange WHERE (?1 IS NOT NULL AND root=?1 OR ?1 IS NULL AND (owner=?2 OR target=?2)) AND id<?3 ORDER BY id DESC LIMIT ?4"))?;
    let mut items=stmt.query_map(params![root,current,before,limit as i64+1],|r| Ok(json!({
        "exchange_id":r.get::<_,i64>(0)?,"root":r.get::<_,i64>(1)?,"sender_conversation_id":r.get::<_,i64>(2)?,"recipient_conversation_id":r.get::<_,i64>(3)?,
        "sender":r.get::<_,String>(4)?,"recipient":r.get::<_,String>(5)?,"state":r.get::<_,String>(6)?,"round":r.get::<_,i64>(7)?,"max_rounds":r.get::<_,i64>(8)?,"stop_requested":r.get::<_,bool>(9)?,"error":r.get::<_,Option<String>>(10)?,
        "watch_completion":r.get::<_,Option<bool>>(13)?.unwrap_or(true),"request":r.get::<_,Option<String>>(11)?,"reply":r.get::<_,Option<String>>(12)?,
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let more=items.len()>limit; items.truncate(limit);
    let next=if more {items.last().and_then(|v|v["exchange_id"].as_i64())} else {None};
    for item in &mut items {
        for key in ["request","reply"] {
            if let Some(text)=item[key].as_str() {
                let total=text.chars().count();
                if total>6000 {
                    item[key]=json!(clip(text,6000));
                    item[format!("{key}_truncated")]=json!(true);
                }
            }
        }
    }
    let stop_reason=root.map(|root|conn.query_row("SELECT reason FROM butler_peer_stop WHERE root=?1",[root],|r|r.get::<_,String>(0)).optional()).transpose()?.flatten();
    let user_message=if context {
        root.map(|root|conn.query_row("SELECT content FROM message WHERE id=?1 AND message_type='user'",[root],|r|r.get::<_,String>(0)).optional()).transpose()?.flatten()
            .map(|s|clip(crate::utils::turn_context::visible(&s),6000))
    } else {None};
    Ok(json!({"exchanges":items,"next_before_id":next,"stop_reason":stop_reason,"user_message":user_message}))
}

#[cfg(test)]
#[path="butler_assistant_tools_tests.rs"]
mod tests;
