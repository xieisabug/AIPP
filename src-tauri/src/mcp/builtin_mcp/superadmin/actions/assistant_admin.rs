//! Butler configuration entry points. Every action uses the existing audit pipeline.
use async_trait::async_trait;
use serde_json::{json, Value};
use tauri::AppHandle;
use crate::api::assistant_api::management::{self, channel};
use crate::db::{assistant_db::AssistantDatabase, llm_db::LLMDatabase};
use super::super::{registry::{ActionHandler, ActionRegistry}, types::*};

pub(super) async fn profile_action(app: &AppHandle, op: &str, args: Value, dry_run: bool) -> Result<Value,String> {
    if op == "update" {
        if let (Some(id), Some(target)) = (args["assistant_id"].as_i64(), args["assistant_type"].as_i64()) {
            let old = AssistantDatabase::new(app).and_then(|db| db.get_assistant(id)).map_err(|e| e.to_string())?;
            if matches!((old.assistant_type.unwrap_or(0),target), (0,4)|(4,0)) {
                return crate::api::assistant_api::type_switch::switch(app,&args,dry_run,true).await;
            }
        }
    }
    let result = if op == "create" {
        management::create_in_app(app, &args, dry_run).await?
    } else {
        management::profile_in_app(app,op,&args,dry_run)?
    };
    if !dry_run { management::changed(app,result["assistant_id"].as_i64().ok_or("操作未返回助手 ID")?).await; }
    Ok(result)
}

struct Handler(&'static str);
impl Handler {
    async fn run(&self, app: &AppHandle, mut args: Value, dry_run: bool, approved: Option<&Value>, caller_conversation_id: Option<i64>) -> Result<Value,String> {
        if matches!(self.0,"update"|"copy") { return profile_action(app,self.0,args,dry_run).await; }
        if self.0.starts_with("group_") { return group_action(app,self.0,args,dry_run,caller_conversation_id).await; }
        let id = args["assistant_id"].as_i64().ok_or("需要 assistant_id")?;
        if self.0 == "reset_conversation" {
            return reset_conversation(app, id, dry_run, caller_conversation_id).await;
        }
        let result = {
            let db = AssistantDatabase::new(app).map_err(|e|e.to_string())?;
            let llm = LLMDatabase::new(app).map_err(|e|e.to_string())?;
            db.get_assistant(id).map_err(|e|format!("助手 #{id} 不存在：{e}"))?;
            match self.0 {
                "channel_get" => channel::read(&db,&llm,id)?,
                "channel_patch"|"permission_patch" => channel::patch_managed(&db,&llm,id,&args["set"],&args["remove"],dry_run,Some(approved.map(management::permissions::Policy::Approved).unwrap_or(management::permissions::Policy::Ordinary)))?,
                "workspace"|"workspace_grant" => {
                    if self.0=="workspace_grant" {args["action"]=json!("add");}
                    channel::workspace_managed(&db,&llm,id,&args,dry_run,Some(approved.map(management::permissions::Policy::Approved).unwrap_or(management::permissions::Policy::Ordinary)))?
                },
                "mcp_get" => {
                    let mcp = crate::db::mcp_db::MCPDatabase::new(app).map_err(|e|e.to_string())?;
                    let servers = mcp.get_mcp_servers().map_err(|e|e.to_string())?;
                    let bindings = db.get_assistant_mcp_configs(id).map_err(|e|e.to_string())?;
                    let available = servers.iter().map(|s|json!({"id":s.id,"name":s.name,
                        "globally_enabled":s.is_enabled,"assistant_binding":bindings.iter().find(|c|c.mcp_server_id==s.id).map(|c|c.is_enabled)})).collect::<Vec<_>>();
                    json!({"assistant_id":id,"dynamic_override":management::config_value(&db,id,"dynamic_mcp_loading_enabled")?,
                        "available_servers":available,"bindings":bindings,
                        "tool_bindings":db.get_assistant_mcp_tool_configs(id).map_err(|e|e.to_string())?,
                        "runtime_note":"此处为助手显式配置；动态发现继续受全局启用、连接、工具开关与审核约束。管家运行时统一注入能力，不代表助手显式绑定。"})
                },
                "mcp_mode" => {
                    management::set_mcp_mode(&db,id,args["mode"].as_str().ok_or("需要 mode=dynamic 或 static")?,dry_run)?
                },
                "skills_get" => {
                    let skill_db = crate::db::skill_db::SkillDatabase::new(app).map_err(|e|e.to_string())?;
                    let available = crate::api::skill_api::create_scanner(app).scan_all();
                    let configs = skill_db.get_assistant_skill_configs(id).map_err(|e|e.to_string())?;
                    json!({"assistant_id":id,"available_skills":available,"bindings":configs,
                        "load_skill_ready":crate::mcp::registry_api::is_agent_load_skill_ready(app,id)?,
                        "runtime_note":"此处仅为助手显式设置；管家自动注入的全局 Skills 与此区分，不会安装或下载外部技能。"})
                },
                _ => return Err(format!("未知助手配置操作：{}",self.0)),
            }
        };
        if !dry_run && matches!(self.0,"channel_patch"|"permission_patch"|"workspace"|"workspace_grant"|"mcp_mode") { management::changed(app,id).await; }
        if self.0=="mcp_get" {
            let mut result = result;
            result["dynamic_effective"] = json!(crate::mcp::is_dynamic_mcp_loading_enabled_for_assistant(app,id).await);
            return Ok(result);
        }
        Ok(result)
    }
}

async fn reset_conversation(app: &AppHandle, assistant_id: i64, dry_run: bool, caller_conversation_id: Option<i64>) -> Result<Value, String> {
    use crate::api::butler_api;
    let assistant = AssistantDatabase::new(app).and_then(|db| db.get_assistant(assistant_id))
        .map_err(|e| format!("读取助手 {assistant_id} 失败：{e}"))?;
    let chief = butler_api::is_butler_system_assistant(&assistant);
    let kind = if chief { "butler_main" } else { "butler_contact" };
    if dry_run {
        return Ok(json!({"dry_run": true, "assistant_id": assistant_id, "name": assistant.name,
            "would_reopen": kind}));
    }
    if chief {
        let (conversation, archived) = butler_api::reopen_butler_main_conversation(app.clone()).await?;
        Ok(json!({"assistant_id": assistant_id, "conversation_kind": kind,
            "conversation_id": conversation.id, "archived_conversation_ids": archived.as_slice()}))
    } else {
        let result = butler_api::reset_butler_contact_conversation_from(app.clone(), assistant_id, caller_conversation_id).await?;
        Ok(json!({"assistant_id": assistant_id, "conversation_kind": kind,
            "conversation_id": result.conversation_id, "archived_conversation_ids": result.archived_conversation_ids,
            "stop_notes": result.stop_notes}))
    }
}

#[async_trait]
impl ActionHandler for Handler {
    async fn execute(&self, app: &AppHandle, args: Value, dry_run: bool) -> Result<Value,String> {
        self.execute_in_conversation(app, args, dry_run, None).await
    }
    async fn execute_in_conversation(&self, app: &AppHandle, args: Value, dry_run: bool, caller_conversation_id: Option<i64>) -> Result<Value,String> {
        if !dry_run && matches!(self.0,"permission_patch"|"workspace_grant") {
            return Err("扩大权限的操作必须经 superadmin_execute 请求用户本次批准；未修改配置".into());
        }
        self.run(app,args,dry_run,None,caller_conversation_id).await
    }
    async fn snapshot_before(&self, app: &AppHandle, args: &Value) -> Option<Value> {
        if !matches!(self.0,"permission_patch"|"workspace_grant") {return None;}
        Some(match self.run(app,args.clone(),true,None,None).await {
            Ok(value) => value["permission_change"].clone(),
            Err(error) => json!({"error":error}),
        })
    }
    async fn execute_approved(&self, app: &AppHandle, args: Value, snapshot: Option<&Value>, _approved_in: i64) -> Result<Value,String> {
        if !matches!(self.0,"permission_patch"|"workspace_grant") {return Err("该动作不是权限授予入口".into());}
        let snapshot = snapshot.ok_or("权限批准缺少操作对象快照；未执行，请重新预览")?;
        if let Some(error)=snapshot["error"].as_str() {return Err(format!("权限预览失败：{error}；未执行"));}
        self.run(app,args,false,Some(snapshot),None).await
    }
}

async fn group_action(app: &AppHandle, op: &str, args: Value, dry_run: bool, caller_conversation_id: Option<i64>) -> Result<Value,String> {
    use crate::api::butler_group as api;
    let result = match op {
        "group_list" => json!({"groups":api::list_butler_groups(app.clone()).await?.into_iter().map(|g|json!({"group_id":g.id,"name":g.name,"members":g.members})).collect::<Vec<_>>()}),
        "group_create" => {
            if dry_run { return Err("建群不支持 dry_run；未创建群聊".into()); }
            let name = args["name"].as_str().ok_or("需要群名称 name")?;
            let name = crate::db::butler_group::validate_name(name).map_err(|e|e.to_string())?;
            let ids = args["assistant_ids"].as_array().ok_or("需要 assistant_ids 数组")?.iter()
                .map(|v|v.as_i64().filter(|v|*v>0).ok_or("assistant_ids 必须为正整数"))
                .collect::<Result<Vec<_>,_>>()?;
            let chief = match args.get("include_chief") {None=>false,Some(v)=>v.as_bool().ok_or("include_chief 须为布尔值")?};
            json!(api::create_butler_group(app.clone(),Some(name),ids,chief).await?)
        },
        "group_get"|"group_rename" => {
            let id = args["group_id"].as_i64().ok_or("需要 group_id")?;
            let current = api::get_butler_group(app.clone(),id).await?;
            if op=="group_rename" {
                let name = crate::db::butler_group::validate_name(args["name"].as_str().ok_or("需要 name")?).map_err(|e|e.to_string())?;
                if dry_run { return Ok(json!({"group_id":id,"dry_run":true,"would_set_name":name})); }
                api::rename_butler_group(app.clone(),id,name).await?;
                let updated = api::get_butler_group(app.clone(),id).await?;
                json!({"group_id":updated.id,"name":updated.name,"members":updated.members,"saved":true})
            } else { json!({"group_id":current.id,"name":current.name,"members":current.members}) }
        },
        "group_reset_member" => {
            let group_id = args["group_id"].as_i64().ok_or("需要 group_id")?;
            let assistant_id = args["assistant_id"].as_i64().ok_or("需要 assistant_id")?;
            let current = api::get_butler_group(app.clone(), group_id).await?;
            let member = current.members.iter().find(|m| m.assistant_id == assistant_id)
                .ok_or_else(|| format!("助手 #{assistant_id} 不是群聊 #{group_id} 的当前成员"))?;
            if dry_run {
                return Ok(json!({
                    "dry_run": true,
                    "group_id": group_id,
                    "group_name": current.name,
                    "assistant_id": assistant_id,
                    "member_id": member.id,
                    "name": member.name,
                    "current_conversation_id": member.conversation_id,
                }));
            }
            json!(api::reset_butler_group_member_context(app, group_id, assistant_id, caller_conversation_id).await?)
        },
        _ => return Err(format!("未知群管理操作：{op}")),
    };
    Ok(result)
}

fn register_action(registry: &mut ActionRegistry, id: &str, op: &'static str, summary: &str, description: &str, schema: Value, write: bool, scope: ActionScope) {
    register_action_with_tags(registry, id, op, summary, description, schema, write, scope, &["configuration"]);
}

fn register_action_with_tags(registry: &mut ActionRegistry, id: &str, op: &'static str, summary: &str, description: &str, schema: Value, write: bool, scope: ActionScope, extra_tags: &[&str]) {
    let domain = id.split('.').next().unwrap();
    let grant = matches!(op,"permission_patch"|"workspace_grant");
    let mut tags = vec![domain.into(), if write {"write".into()} else {"read".into()}];
    for tag in extra_tags {
        if !tags.iter().any(|existing| existing == tag) {
            tags.push((*tag).into());
        }
    }
    registry.register(ActionMeta {
        action_id:id.into(),domain:domain.into(),summary:summary.into(),description:description.into(),
        risk_level:if grant {RiskLevel::HIGH}else if write {RiskLevel::MEDIUM}else{RiskLevel::SAFE},requires_approval:grant,
        approval_policy:if grant {ApprovalPolicy::UserApprovalRequired}else if write {ApprovalPolicy::AllowInScope}else{ApprovalPolicy::AutoAllow},
        allowed_scopes:vec![scope],tags,
        args_schema:schema,result_schema:json!({"type":"object"}),supports_dry_run:write && op!="group_create",rollback_hint:None,
    },Box::new(Handler(op)));
}

pub fn register(registry: &mut ActionRegistry) {
    let mut profile = json!({"type":"object","required":["assistant_id"],"properties":{
        "assistant_id":{"type":"integer"},"name":{"type":"string"},"description":{"type":"string"},
        "assistant_type":{"type":"integer","enum":[0,1,2,3,4]},"prompt":{"type":"string"},
        "provider_id":{"type":"integer"},"model_code":{"type":"string"},"alias":{"type":"string"}}});
    register_action(registry,"assistant.update","update","修改助手基础资料","仅修改显式字段，保留其他配置；模型绑定须同时提供 provider_id 和 model_code，非法/不兼容类型变更拒绝。",profile.clone(),true,ActionScope::Assistant);
    profile["properties"]["assistant_id"]["description"] = json!("来源助手 ID；复制全部配置，不复制聊天、记忆或工作状态");
    register_action(registry,"assistant.copy","copy","复制助手配置","保留来源模型参数、MCP、Skills、工作区及提示词参数，可覆盖基础资料；不应用新建默认值。",profile,true,ActionScope::Assistant);
    let assistant = json!({"type":"object","required":["assistant_id"],"properties":{"assistant_id":{"type":"integer"}}});
    register_action_with_tags(
        registry, "assistant.reset_conversation", "reset_conversation", "为指定助手重开新会话（新上下文）",
        "按 assistant_id 重开指定助手的管家联系人私聊或总管家主会话（重开上下文/重置会话/清空上下文重新开始）。旧会话归档可检索，长期记忆保留。重开联系人私聊会停止旧私聊进行中的工作并清除排队消息。如需重开群聊中某位成员的群内上下文，请用 conversation.group_reset_member。",
        assistant.clone(), true, ActionScope::Assistant, &["conversation", "reset", "context", "session"],
    );
    register_action(registry,"assistant.get_channel_config","channel_get","查询通道配置与合法值","返回适用字段、合法值、助手覆盖、provider 默认、最终值与来源；不启动 Agent。",assistant.clone(),false,ActionScope::Assistant);
    register_action(registry,"assistant.patch_channel_config","channel_patch","修改或清除助手通道参数","先查询支持字段；普通修改与收紧可直接保存，扩大权限须使用 assistant.patch_agent_permissions 请求用户批准。remove 恢复继承也校验权限变化。",json!({"type":"object","required":["assistant_id","set","remove"],"properties":{"assistant_id":{"type":"integer"},"set":{"type":"object"},"remove":{"type":"array","items":{"type":"string"}}}}),true,ActionScope::Assistant);
    register_action(registry,"assistant.get_mcp_config","mcp_get","查询助手 MCP 可用项与设置","返回服务与工具显式绑定，区分管家自动注入与助手设置。",assistant.clone(),false,ActionScope::Assistant);
    register_action(registry,"assistant.get_skill_config","skills_get","查询助手 Skills 可用项与设置","返回发现的技能及当前启停、优先级；设置使用独立的 assistant.update_skill_config。",assistant,false,ActionScope::Assistant);
    register_action(registry,"assistant.set_mcp_mode","mcp_mode","设置助手 MCP 加载模式","只修改动态/静态 MCP，不改变服务开关或 Skills；服务设置使用 assistant.update_mcp_config。",json!({"type":"object","required":["assistant_id","mode"],"properties":{"assistant_id":{"type":"integer"},"mode":{"enum":["dynamic","static"]}}}),true,ActionScope::Assistant);
    register_action(registry,"assistant.workspace","workspace","管理助手工作区与执行目录","list 查询、add 注册路径、remove 按 workspace_id 撤销路径信任、set_directory 显式设置 Agent cwd。移除当前 cwd 前必须先显式改目录。新增可信范围须使用 assistant.grant_workspace 请求用户批准；工作目录扩大范围须使用 assistant.patch_agent_permissions。",json!({"type":"object","required":["assistant_id","action"],"properties":{"assistant_id":{"type":"integer"},"action":{"enum":["list","add","remove","set_directory"]},"path":{"type":"string"},"workspace_id":{"type":"integer"}}}),true,ActionScope::Assistant);
    let channel_schema = registry.get_meta("assistant.patch_channel_config").unwrap().args_schema.clone();
    register_action(registry,"assistant.patch_agent_permissions","permission_patch","批准助手权限变更","仅本次用户批准后保存持久沙箱、审批或执行目录等配置；显示前后权限并在执行时复核，配置/路径变化即失效。普通参数或收紧权限仍用 assistant.patch_channel_config。",channel_schema,true,ActionScope::Assistant);
    register_action(registry,"assistant.grant_workspace","workspace_grant","批准新增可信工作区","新增持久可信范围需用户亲自批准本次目录。确认前后范围和路径；执行时重新核对权限及规范路径，变化即失效。已被信任路径覆盖的目录可用 assistant.workspace 添加。",json!({"type":"object","required":["assistant_id","path"],"properties":{"assistant_id":{"type":"integer"},"path":{"type":"string"}}}),true,ActionScope::Assistant);
    register_action(registry,"conversation.group_list","group_list","查询管家群聊","返回群 ID 与名称，以 ID 消歧同名群。",json!({"type":"object"}),false,ActionScope::App);
    register_action(registry,"conversation.group_get","group_get","查询管家群详情","按 group_id 查询当前名称及成员。",json!({"type":"object","required":["group_id"],"properties":{"group_id":{"type":"integer"}}}),false,ActionScope::App);
    register_action(registry,"conversation.group_create","group_create","创建命名管家群","指定名称和成员，使用现有群聊服务；不支持 dry_run。",json!({"type":"object","required":["name","assistant_ids"],"properties":{"name":{"type":"string"},"assistant_ids":{"type":"array","items":{"type":"integer"}},"include_chief":{"type":"boolean"}}}),true,ActionScope::App);
    register_action(registry,"conversation.group_rename","group_rename","修改管家群名","仅按 group_id 定位；保留成员、历史、执行上下文和记忆。",json!({"type":"object","required":["group_id","name"],"properties":{"group_id":{"type":"integer"},"name":{"type":"string"}}}),true,ActionScope::App);
    register_action_with_tags(
        registry, "conversation.group_reset_member", "group_reset_member", "重开群聊成员的执行上下文",
        "按 group_id 和 assistant_id 为群聊中的指定成员重开全新的群执行上下文（重开上下文/重置会话/清空上下文重新开始）。群公开聊天记录、该成员的历史回复和群记忆均保留；重开会停止该成员在群里进行中的回复，后续群发言从新上下文开始。",
        json!({"type":"object","required":["group_id","assistant_id"],"properties":{"group_id":{"type":"integer","description":"群聊 ID"},"assistant_id":{"type":"integer","description":"要重开群内上下文的成员助手 ID"}}}),
        true, ActionScope::Conversation, &["assistant", "group", "reset", "context", "session"],
    );
}
