//! 主动整理执行引擎：支持普通 LLM（无头 Agentic Loop）与原生 Agent（ACP / Claude Code / Codex / NativeAgents）。
//!
//! 两种执行路径共享同一套主动整理工具集（`aipp:agent` 下的 `proactive_*`）、全局 MCP 工具、
//! 以及 `proactive/gate.rs` 无人值守安全审核门禁。
use super::{gate::ProactiveToolGate, Config};
use crate::api::ai::config::{
    get_network_proxy_from_config, get_request_timeout_from_config, ConfigBuilder,
};
use crate::api::ai::conversation::{build_chat_request_from_messages, ToolCallStrategy};
use crate::api::ai::unattended_loop::{
    build_tool_config_for_mcp, run_unattended_loop, AgenticLoopStatus, LoopLimits,
    UnattendedLoopContext, UnattendedLoopObserver,
};
use crate::api::{ai, butler_api, genai_client};
use crate::db::conversation_db::{ConversationDatabase, Repository as _};
use crate::db::llm_db::LLMDatabase;
use crate::mcp::{collect_mcp_info_for_assistant, format_mcp_prompt};
use crate::skills::format_skills_prompt;
use anyhow::{anyhow, ensure, Context, Result};
use genai::chat::ChatResponse;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tokio_util::sync::CancellationToken;

const PROACTIVE_MAX_ROUNDS: usize = 40;
const PROACTIVE_PER_TOOL_TIMEOUT_SECS: u64 = 120;
const PROACTIVE_TOTAL_TIMEOUT_SECS: u64 = 600;
const LIGHT_SCOUT_MAX_ROUNDS: usize = 16;
const LIGHT_SCOUT_PER_TOOL_TIMEOUT_SECS: u64 = 90;
const LIGHT_SCOUT_TOTAL_TIMEOUT_SECS: u64 = 300;
const PROACTIVE_MIN_MAX_TOKENS: u32 = 8192;
const PROACTIVE_RETRY_DELAYS_SECS: [u64; 2] = [5, 15];

pub(super) const NATIVE_ASSISTANT_PREFIX: &str = "assistant:";

pub(super) struct ExecutionOutput {
    pub final_text: String,
    pub tool_calls_total: usize,
}

/// 轻量单轮文本调用：用于联系人提醒文案润色。
pub(super) async fn chat_simple(
    app: &AppHandle,
    session: Option<i64>,
    selection: &str,
    system: &str,
    input: &str,
) -> Result<String> {
    let (code, provider) = resolve_llm_selection(app, selection).await?;
    let cfg = app.state::<crate::FeatureConfigState>().config_feature_map.lock().await.clone();
    let detail = LLMDatabase::new(app)?
        .get_light_model(&provider, &code)
        .with_context(|| format!("读取模型 {code} / {provider}"))?;
    let db = ConversationDatabase::new(app)?;
    if let Some(reason) = ai::unattended_quota::blocked(&db.get_connection()?, provider, &code)? {
        anyhow::bail!("{reason}");
    }
    let client = ai::light_model::LightClient::new(app, session, &detail, &cfg).await?;
    let request = build_chat_request_from_messages(
        &[("system".into(), system.into(), Vec::new()), ("user".into(), input.into(), Vec::new())],
        ToolCallStrategy::NonNative,
        None,
    )
    .chat_request;
    let reply = match client.complete(request).await {
        Ok(reply) => reply,
        Err(error) => {
            let reason = ai::unattended_quota::record(&db.get_connection()?, provider, &code, &error)?;
            anyhow::bail!("{}", reason.unwrap_or(error));
        }
    };
    if let Some(sid) = session {
        record_usage(app, sid, detail.model.id, &detail.model.name, &reply.usage);
    }
    Ok(reply.text)
}

fn record_usage(app: &AppHandle, session: i64, model_id: i64, model_name: &str, usage: &genai::chat::Usage) {
    if let Ok(db) = ConversationDatabase::new(app) {
        crate::api::token_statistics_api::record_auxiliary_usage(
            &db,
            crate::api::token_statistics_api::auxiliary_usage_from_genai(
                session,
                "butler_proactive",
                Some(model_id),
                model_name,
                usage,
            ),
        );
    }
}

pub(super) async fn resolve_llm_selection(app: &AppHandle, selection: &str) -> Result<(String, i64)> {
    let trimmed = selection.trim();
    if trimmed.is_empty() {
        let m = butler_api::get_butler_model_selection(app).await.map_err(anyhow::Error::msg)?;
        Ok((m.model_code, m.provider_id))
    } else {
        let (code, id) = trimmed.rsplit_once("%%").context("请选择模型及供应商")?;
        Ok((code.to_owned(), id.parse()?))
    }
}

pub(super) fn parse_native_assistant_id(selection: &str) -> Option<i64> {
    selection
        .trim()
        .strip_prefix(NATIVE_ASSISTANT_PREFIX)
        .and_then(|id| id.trim().parse::<i64>().ok())
        .filter(|id| *id > 0)
}

/// 轻量侦察多轮执行入口：使用全局轻量/管家辅助模型运行完整多轮循环（动态 MCP + 全量 Skills + 充足 max_tokens），
/// 注入 `proactive_escalate` 以便遇到复杂/高风险线索时无缝交接给主力整理执行者。
/// 本机智能体通过独立后台会话执行，模型选择只对本轮生效。
pub(super) async fn execute_light_scout(
    app: &AppHandle,
    session: i64,
    selection: &str,
    cfg: &Config,
    chief: i64,
    system: &str,
    user_input: &str,
) -> Result<ExecutionOutput> {
    let (code, provider_id) = resolve_llm_selection(app, selection).await?;
    let local = {
        let db = LLMDatabase::new(app)?;
        let provider = db.get_provider_for_request(provider_id)?;
        let local = crate::db::llm_db::is_local_agent_api_type(&provider.api_type);
        if local {
            db.get_light_model(&provider_id, &code)?;
        }
        local
    };
    if local {
        let model = format!("{code}%%{provider_id}");
        return execute_native_agent(app, session, chief, system, user_input, Some(model)).await;
    }
    execute_llm_loop_with_selection(
        app,
        session,
        selection,
        cfg,
        chief,
        system,
        user_input,
        true,
        LoopLimits {
            max_rounds: LIGHT_SCOUT_MAX_ROUNDS,
            per_tool_timeout_secs: LIGHT_SCOUT_PER_TOOL_TIMEOUT_SECS,
            total_timeout_secs: LIGHT_SCOUT_TOTAL_TIMEOUT_SECS,
            retry_delays_secs: &PROACTIVE_RETRY_DELAYS_SECS,
        },
    )
    .await
}

/// 统一深度执行入口：根据 `cfg.deep_model` 自动路由到原生 Agent 或普通 LLM 无头循环。
pub(super) async fn execute(
    app: &AppHandle,
    session: i64,
    cfg: &Config,
    chief: i64,
    system: &str,
    user_input: &str,
) -> Result<ExecutionOutput> {
    let native = if cfg.deep_model.trim().is_empty()
        && butler_api::get_butler_model_selection(app).await.map_err(anyhow::Error::msg)?.local_agent {
        Some(chief)
    } else {
        parse_native_assistant_id(&cfg.deep_model)
    };
    if let Some(assistant_id) = native {
        execute_native_agent(app, session, assistant_id, system, user_input, None).await
    } else {
        execute_llm_loop_with_selection(
            app,
            session,
            &cfg.deep_model,
            cfg,
            chief,
            system,
            user_input,
            false,
            LoopLimits {
                max_rounds: PROACTIVE_MAX_ROUNDS,
                per_tool_timeout_secs: PROACTIVE_PER_TOOL_TIMEOUT_SECS,
                total_timeout_secs: PROACTIVE_TOTAL_TIMEOUT_SECS,
                retry_delays_secs: &PROACTIVE_RETRY_DELAYS_SECS,
            },
        )
        .await
    }
}

struct UsageObserver<'a> {
    app: &'a AppHandle,
    session: i64,
    model_id: i64,
    model_name: String,
}

impl UnattendedLoopObserver for UsageObserver<'_> {
    fn on_response(&self, response: &ChatResponse) {
        record_usage(self.app, self.session, self.model_id, &self.model_name, &response.usage);
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_llm_loop_with_selection(
    app: &AppHandle,
    session: i64,
    selection: &str,
    cfg: &Config,
    chief: i64,
    system: &str,
    user_input: &str,
    include_escalate: bool,
    limits: LoopLimits,
) -> Result<ExecutionOutput> {
    let (code, provider_id) = resolve_llm_selection(app, selection).await?;
    let feature_config_map = app.state::<crate::FeatureConfigState>().config_feature_map.lock().await.clone();
    let model_detail = LLMDatabase::new(app)?
        .get_model_for_request(&provider_id, &code)
        .with_context(|| format!("读取整理模型 {code} / {provider_id}"))?;

    let mut mcp_info = collect_mcp_info_for_assistant(app, chief, None, None)
        .await
        .map_err(|e| anyhow!("加载主动整理工具失败：{e}"))?;
    // 主动整理始终使用动态 MCP 目录加载：固定保留核心整理/加载工具，其余全局 MCP 按需 load_mcp_server / load_mcp_tool / call_mcp_tool。
    mcp_info.dynamic_loading_enabled = true;
    crate::mcp::butler_tools::prepare_proactive_run_tools(
        app,
        &mut mcp_info.enabled_servers,
        cfg.allow_notifications,
        cfg.scheduled_tasks,
        include_escalate,
    )
    .map_err(|e| anyhow!("准备主动整理工具失败：{e}"))?;

    let mut full_system = if !mcp_info.enabled_servers.is_empty()
        && (mcp_info.dynamic_loading_enabled || !mcp_info.use_native_toolcall)
    {
        format_mcp_prompt(system.to_string(), &mcp_info).await
    } else {
        system.to_string()
    };
    let skills_info = crate::skills::collect_all_skills_for_assistant(app, chief, &[])
        .await
        .map_err(|e| anyhow!("加载 Skills 失败：{e}"))?;
    if !skills_info.enabled_skills.is_empty() {
        full_system = format_skills_prompt(app, full_system, &skills_info).await;
    }

    let network_proxy = get_network_proxy_from_config(&feature_config_map);
    let request_timeout = get_request_timeout_from_config(&feature_config_map);
    let proxy_enabled = model_detail
        .configs
        .iter()
        .find(|c| c.name == "proxy_enabled")
        .and_then(|c| c.value.parse::<bool>().ok())
        .unwrap_or(false);
    let provider_configs = crate::api::copilot_token_manager::prepare_provider_configs(
        app,
        &model_detail.provider.api_type,
        &model_detail.configs,
        network_proxy.as_deref(),
    )
    .await
    .map_err(anyhow::Error::msg)?;
    let client = genai_client::create_client_with_config(
        Some((app, session)),
        &provider_configs,
        &model_detail.model.code,
        &model_detail.provider.api_type,
        Some(&model_detail.model.request_mode),
        network_proxy.as_deref(),
        proxy_enabled,
        Some(request_timeout),
        false,
        &feature_config_map,
    )
    .map_err(|e| anyhow!("创建整理模型客户端失败：{e}"))?;

    let merged_configs = ConfigBuilder::merge_model_configs(Vec::new(), &model_detail, None);
    let mut config_map: HashMap<String, String> = merged_configs
        .iter()
        .filter_map(|c| c.value.as_ref().map(|v| (c.name.clone(), v.clone())))
        .collect();
    // 保证主动整理（含轻量多轮侦察）有足够的 max_tokens 空间，不截断复杂工具参数或调研简报。
    let effective_max_tokens = config_map
        .get("max_tokens")
        .and_then(|v| v.parse::<u32>().ok())
        .map(|v| v.max(PROACTIVE_MIN_MAX_TOKENS))
        .unwrap_or(PROACTIVE_MIN_MAX_TOKENS);
    config_map.insert("max_tokens".to_string(), effective_max_tokens.to_string());
    let model_name = config_map.get("model").cloned().unwrap_or_else(|| model_detail.model.code.clone());
    let provider_api_type_lc = model_detail.provider.api_type.to_lowercase();
    let is_openai_like = provider_api_type_lc == "openai" || provider_api_type_lc == "openai_api";
    let has_tools = mcp_info.use_native_toolcall && !mcp_info.enabled_servers.is_empty();
    let capture_reasoning = is_openai_like && has_tools && config_map.contains_key("reasoning_effort");
    let chat_options = ConfigBuilder::build_chat_options(&config_map, None, None)
        .with_normalize_reasoning_content(true)
        .with_include_reasoning(capture_reasoning)
        .with_stream_accumulation(has_tools);
    let tool_call_strategy = if has_tools { ToolCallStrategy::Native } else { ToolCallStrategy::NonNative };
    let tool_config = build_tool_config_for_mcp(&mcp_info, has_tools);
    let tool_name_mapping = tool_config.as_ref().map(|c| c.tool_name_mapping.clone()).unwrap_or_default();

    let conversation_db = ConversationDatabase::new(app)?;
    let now = chrono::Utc::now();
    crate::api::ai_api::save_message_with_metadata(
        &conversation_db,
        None,
        session,
        "system".into(),
        full_system,
        Some(model_detail.model.id),
        Some(model_detail.model.code.clone()),
        Some(now),
        Some(now),
        0,
        None,
        None,
        None,
    )?;
    crate::api::ai_api::save_message_with_metadata(
        &conversation_db,
        None,
        session,
        "user".into(),
        user_input.to_string(),
        Some(model_detail.model.id),
        Some(model_detail.model.code.clone()),
        Some(now),
        Some(now),
        0,
        None,
        None,
        None,
    )?;

    let gate = ProactiveToolGate { app, conversation_id: session };
    let observer = UsageObserver {
        app,
        session,
        model_id: model_detail.model.id,
        model_name: model_detail.model.name.clone(),
    };
    let cancel_token = CancellationToken::new();
    let run_label = format!("proactive-{session}");
    let ctx = UnattendedLoopContext {
        result_reader: crate::mcp::tool_result::enabled(&mcp_info),
        app_handle: app,
        client: &client,
        model_name: &model_name,
        chat_options: &chat_options,
        conversation_id: session,
        conversation_db: &conversation_db,
        tool_name_mapping: &tool_name_mapping,
        tool_config,
        tool_call_strategy,
        provider_id,
        llm_model_id: model_detail.model.id,
        llm_model_code: model_detail.model.code.clone(),
        run_label: &run_label,
        limits,
        cancel_token,
        gate: &gate,
        observer: &observer,
    };
    let loop_result = run_unattended_loop(&ctx).await;
    match loop_result.status {
        AgenticLoopStatus::Completed { .. } => Ok(ExecutionOutput {
            final_text: loop_result.final_text,
            tool_calls_total: loop_result.tool_calls_total,
        }),
        AgenticLoopStatus::MaxRoundsReached | AgenticLoopStatus::LoopStuck(_) => Ok(ExecutionOutput {
            final_text: loop_result.final_text,
            tool_calls_total: loop_result.tool_calls_total,
        }),
        AgenticLoopStatus::Timeout => Err(anyhow!("主动整理超过 {} 秒", limits.total_timeout_secs)),
        AgenticLoopStatus::Cancelled => Err(anyhow!("主动整理被取消")),
        AgenticLoopStatus::Error(err) => Err(anyhow!("{err}")),
    }
}

async fn execute_native_agent(
    app: &AppHandle,
    session: i64,
    assistant_id: i64,
    system: &str,
    user_input: &str,
    scout_model: Option<String>,
) -> Result<ExecutionOutput> {
    if cfg!(mobile) {
        anyhow::bail!("移动端不支持使用本地原生 Agent 执行主动整理");
    }
    let assistant_detail = crate::api::assistant_api::get_assistant(app.clone(), assistant_id)
        .map_err(|e| anyhow!("读取原生 Agent 助手 #{assistant_id} 失败：{e}"))?;
    ensure!(
        scout_model.is_some() || assistant_detail.assistant.assistant_type == Some(4),
        "所选助手「{}」不是原生 Agent 助手",
        assistant_detail.assistant.name
    );

    // 将隐藏运行会话绑定到该原生 Agent 助手，并写入触发消息
    let conversation_db = ConversationDatabase::new(app)?;
    if let Some(mut conv) = conversation_db.conversation_repo()?.read(session)? {
        conv.assistant_id = Some(assistant_id);
        conversation_db.conversation_repo()?.update(&conv)?;
    }
    let now = chrono::Utc::now();
    let user_msg = crate::api::ai_api::save_message_with_metadata(
        &conversation_db,
        None,
        session,
        "user".into(),
        user_input.to_string(),
        Some(0),
        Some(assistant_detail.assistant.name.clone()),
        Some(now),
        Some(now),
        0,
        None,
        None,
        None,
    )?;

    let window = butler_api::resolve_or_create_butler_execution_window(app)
        .map_err(|e| anyhow!("获取原生 Agent 执行窗口失败：{e}"))?;
    let feature_configs = app.state::<crate::FeatureConfigState>().config_feature_map.lock().await.clone();
    let messages = vec![("user".to_string(), user_input.to_string(), Vec::new())];
    let timeout_secs = if scout_model.is_some() {
        LIGHT_SCOUT_TOTAL_TIMEOUT_SECS
    } else {
        PROACTIVE_TOTAL_TIMEOUT_SECS
    };
    let overrides = None;
    let request = crate::api::ai::agent_driver::AgentTurnRequest {
        assistant: &assistant_detail,
        conversation_id: session,
        native_butler_role: Some(system.to_string()),
        source_message_id: Some(user_msg.id),
        prompt: user_input.to_string(),
        display_prompt: user_input.to_string(),
        override_model_id: scout_model,
        overrides: &overrides,
        feature_configs: &feature_configs,
        messages: &messages,
    };

    let dispatch_res = crate::api::ai::agent_driver::send_turn(app.clone(), window, request).await;
    let result = match dispatch_res {
        Ok(resp) => {
            if let Some(err) = resp.error_message {
                Err(anyhow!("原生 Agent 启动失败：{err}"))
            } else {
                wait_native_turn_completion(app, session, user_msg.id, timeout_secs).await
            }
        }
        Err(err) => Err(anyhow!("原生 Agent 派发失败：{err}")),
    };
    // 后台临时整理会话结束后主动释放原生子进程，避免常驻泄漏。
    release_native_session(app, session).await;
    result
}

async fn wait_native_turn_completion(app: &AppHandle, session: i64, user_msg_id: i64, timeout_secs: u64) -> Result<ExecutionOutput> {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let activity = app.state::<crate::ConversationActivityManager>();
    loop {
        if Instant::now() >= deadline {
            ai::agent_driver::unattended::stop_background_turn(app, session).await;
            anyhow::bail!("原生 Agent 主动整理超过 {timeout_secs} 秒");
        }
        if !activity.get_runtime_state(session).await.is_running {
            let conn = super::connection(app)?;
            if let Some(output) = native_turn_result(&conn, session, user_msg_id)? {
                return Ok(output);
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}

pub(super) fn native_turn_result(
    conn: &rusqlite::Connection,
    session: i64,
    user_msg_id: i64,
) -> Result<Option<ExecutionOutput>> {
    let reply = ai::agent_driver::unattended::finished_reply(conn, session, user_msg_id)?;
    let Some(reply) = reply else { return Ok(None) };
    ensure!(reply.message_type != "error", "原生 Agent 执行失败：{}", reply.content);
    let tool_calls_total = conn
        .query_row("SELECT count(*) FROM mcp_tool_call WHERE conversation_id=?1", [session], |r| r.get(0))
        .unwrap_or(0);
    Ok(Some(ExecutionOutput { final_text: reply.content, tool_calls_total }))
}

async fn release_native_session(app: &AppHandle, conversation_id: i64) {
    crate::api::ai::agent_driver::unattended::release_background_session(app, conversation_id).await;
}
