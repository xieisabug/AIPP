//! 零 AI 成本的用量异常预筛与只读统计分析（仅统计用户已授权的整理范围，显式标注缺失/未知数据）。
use super::{delta, Config};
use anyhow::Result;
use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const HIGH_CONVERSATION_TOKENS: i64 = 80_000;
const HIGH_SINGLE_TURN_TOKENS: i64 = 40_000;
const RELATIVE_SPIKE_MIN_TOKENS: i64 = 25_000;
const HEAVY_REPEAT_TURN_TOKENS: i64 = 15_000;
const HEAVY_REPEAT_WINDOW_SECS: i64 = 2 * 3600;
const HEAVY_REPEAT_MIN_TURNS: usize = 3;
const TOOL_FAIL_MIN_COUNT: i64 = 3;
const TOOL_FAIL_RATE_MIN_CALLS: i64 = 6;
const SCHEDULED_IDLE_MIN_RUNS: i64 = 4;
const SCHEDULED_HIGH_AVG_TOKENS: i64 = 30_000;

#[derive(Debug, Clone, Serialize)]
pub(super) struct TokenCoverage {
    pub total_messages: i64,
    pub measured_messages: i64,
    pub unknown_messages: i64,
    pub total_tokens: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub scope_note: String,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct HighTokenAnomaly {
    pub conversation_id: i64,
    pub kind: String,
    pub title: String,
    pub assistant_id: Option<i64>,
    pub assistant_name: String,
    pub model_name: String,
    pub total_tokens: i64,
    pub max_turn_tokens: i64,
    pub measured_turns: i64,
    pub unknown_turns: i64,
    pub repeated_heavy_turns: usize,
    pub reasons: Vec<String>,
    pub latest_message_id: i64,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct ToolFailureHotspot {
    pub conversation_id: i64,
    pub kind: String,
    pub title: String,
    pub assistant_name: String,
    pub server_name: String,
    pub tool_name: String,
    pub total_calls: i64,
    pub failed_calls: i64,
    pub failure_rate_pct: i64,
    pub sample_error: String,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct ScheduledTaskInefficiency {
    pub task_id: i64,
    pub task_name: String,
    pub assistant_name: String,
    pub total_runs: i64,
    pub failed_runs: i64,
    pub silent_runs: i64,
    pub consecutive_failures: i64,
    pub stuck_or_limit_runs: i64,
    pub avg_measured_tokens: Option<i64>,
    pub unknown_token_runs: i64,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct UsagePrescreen {
    pub window_days: u32,
    pub coverage: TokenCoverage,
    pub has_anomalies: bool,
    pub high_token_conversations: Vec<HighTokenAnomaly>,
    pub tool_failure_hotspots: Vec<ToolFailureHotspot>,
    pub scheduled_task_inefficiencies: Vec<ScheduledTaskInefficiency>,
}

#[derive(Clone)]
struct ScopedConversation {
    kind: String,
    title: String,
    assistant_id: Option<i64>,
    assistant_name: String,
}

fn scope_label(cfg: &Config) -> String {
    let mut parts = Vec::new();
    if cfg.private_chats {
        parts.push("总管家与联系人私聊/独立任务");
    }
    if cfg.groups {
        parts.push("管家群聊");
    }
    if cfg.scheduled_tasks {
        parts.push("定时任务运行");
    }
    if cfg.normal_chats {
        parts.push("普通聊天");
    }
    if parts.is_empty() {
        "无已开启扫描范围".to_string()
    } else {
        format!(
            "仅统计已授权范围（{}）；未纳入范围的会话不读取、不统计；Token 为 0 的原生 Agent 或未上报记录计入 unknown_messages",
            parts.join("、")
        )
    }
}

fn load_scoped_conversations(
    conn: &Connection,
    cfg: &Config,
    assistant_names: &HashMap<i64, String>,
    assistant_filter: Option<i64>,
    conversation_filter: Option<i64>,
) -> Result<HashMap<i64, ScopedConversation>> {
    let sql = format!(
        "SELECT c.id, c.conversation_kind, COALESCE(c.name,''), c.assistant_id
         FROM conversation c
         WHERE {}",
        delta::BROWSE_SCOPE_SQL
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        params![cfg.private_chats, cfg.normal_chats, cfg.groups, cfg.scheduled_tasks],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        },
    )?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, kind, title, assistant_id) = row?;
        if let Some(target_conv) = conversation_filter {
            if id != target_conv {
                continue;
            }
        }
        if let Some(target_assistant) = assistant_filter {
            if assistant_id != Some(target_assistant) {
                continue;
            }
        }
        let assistant_name = assistant_id
            .and_then(|aid| assistant_names.get(&aid).cloned())
            .unwrap_or_default();
        map.insert(
            id,
            ScopedConversation {
                kind,
                title,
                assistant_id,
                assistant_name,
            },
        );
    }
    Ok(map)
}

fn sanitize_error(raw: Option<String>) -> String {
    let Some(text) = raw else { return String::new() };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if delta::sensitive(trimmed) {
        return "[已隐藏敏感报错]".into();
    }
    let mut clipped: String = trimmed.chars().take(160).collect();
    if trimmed.chars().count() > 160 {
        clipped.push('…');
    }
    clipped
}

fn effective_tokens(total: i64, input: i64, output: i64) -> i64 {
    let sum = input.max(0) + output.max(0);
    total.max(0).max(sum)
}

fn max_cluster_in_window(timestamps: &[i64], window_secs: i64) -> usize {
    if timestamps.is_empty() {
        return 0;
    }
    let mut sorted = timestamps.to_vec();
    sorted.sort_unstable();
    let mut best = 0usize;
    let mut left = 0usize;
    for right in 0..sorted.len() {
        while sorted[right] - sorted[left] > window_secs {
            left += 1;
        }
        best = best.max(right - left + 1);
    }
    best
}

fn percentile_90(values: &mut [i64]) -> i64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    let idx = ((values.len() as f64) * 0.9).ceil() as usize;
    values[idx.saturating_sub(1).min(values.len() - 1)]
}

struct MessageMetricRow {
    id: i64,
    conversation_id: i64,
    model_name: String,
    ts: i64,
    total_tokens: i64,
    input_tokens: i64,
    output_tokens: i64,
}

fn load_window_messages(
    conn: &Connection,
    scoped: &HashMap<i64, ScopedConversation>,
    since_ts: i64,
) -> Result<Vec<MessageMetricRow>> {
    if scoped.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT id, conversation_id, COALESCE(llm_model_name,''), COALESCE(unixepoch(created_time),0),
                COALESCE(token_count,0), COALESCE(input_token_count,0), COALESCE(output_token_count,0)
         FROM message
         WHERE message_type IN ('response','assistant')
           AND COALESCE(unixepoch(created_time),0) >= ?1
         ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([since_ts], |r| {
        Ok(MessageMetricRow {
            id: r.get(0)?,
            conversation_id: r.get(1)?,
            model_name: r.get(2)?,
            ts: r.get(3)?,
            total_tokens: r.get(4)?,
            input_tokens: r.get(5)?,
            output_tokens: r.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        let row = row?;
        if scoped.contains_key(&row.conversation_id) {
            out.push(row);
        }
    }
    Ok(out)
}

fn detect_tool_failure_hotspots(
    mcp: &Connection,
    scoped: &HashMap<i64, ScopedConversation>,
    since_ts: i64,
) -> Result<Vec<ToolFailureHotspot>> {
    if scoped.is_empty() {
        return Ok(Vec::new());
    }
    let has_table: bool = mcp.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='mcp_tool_call')",
        [],
        |r| r.get(0),
    )?;
    if !has_table {
        return Ok(Vec::new());
    }
    let mut stmt = mcp.prepare(
        "SELECT conversation_id, server_name, tool_name, status, error
         FROM mcp_tool_call
         WHERE COALESCE(unixepoch(created_time),0) >= ?1
         ORDER BY id DESC",
    )?;
    let mut groups: HashMap<(i64, String, String), (i64, i64, String)> = HashMap::new();
    let rows = stmt.query_map([since_ts], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
        ))
    })?;
    for row in rows {
        let (cid, server, tool, status, err) = row?;
        if !scoped.contains_key(&cid) {
            continue;
        }
        let entry = groups.entry((cid, server, tool)).or_insert((0, 0, String::new()));
        entry.0 += 1;
        if status == "failed" {
            entry.1 += 1;
            if entry.2.is_empty() {
                entry.2 = sanitize_error(err);
            }
        }
    }
    let mut hotspots = Vec::new();
    for ((cid, server_name, tool_name), (total_calls, failed_calls, sample_error)) in groups {
        let failure_rate_pct = if total_calls > 0 {
            (failed_calls * 100) / total_calls
        } else {
            0
        };
        if failed_calls >= TOOL_FAIL_MIN_COUNT
            || (total_calls >= TOOL_FAIL_RATE_MIN_CALLS && failure_rate_pct >= 50)
        {
            if let Some(conv) = scoped.get(&cid) {
                hotspots.push(ToolFailureHotspot {
                    conversation_id: cid,
                    kind: conv.kind.clone(),
                    title: conv.title.clone(),
                    assistant_name: conv.assistant_name.clone(),
                    server_name,
                    tool_name,
                    total_calls,
                    failed_calls,
                    failure_rate_pct,
                    sample_error,
                });
            }
        }
    }
    hotspots.sort_by(|a, b| {
        b.failed_calls
            .cmp(&a.failed_calls)
            .then_with(|| b.failure_rate_pct.cmp(&a.failure_rate_pct))
            .then_with(|| a.conversation_id.cmp(&b.conversation_id))
    });
    hotspots.truncate(8);
    Ok(hotspots)
}

fn detect_scheduled_task_inefficiencies(
    conn: &Connection,
    cfg: &Config,
    assistant_names: &HashMap<i64, String>,
    conv_tokens: &HashMap<i64, (i64, i64, i64)>,
    since_ts: i64,
    assistant_filter: Option<i64>,
) -> Result<Vec<ScheduledTaskInefficiency>> {
    if !cfg.scheduled_tasks {
        return Ok(Vec::new());
    }
    let has_tables: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='scheduled_task')
            AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='scheduled_task_run')",
        [],
        |r| r.get(0),
    )?;
    if !has_tables {
        return Ok(Vec::new());
    }
    let has_outcome: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='scheduled_task_run_outcome')",
        [],
        |r| r.get(0),
    )?;
    let mut task_stmt = conn.prepare(
        "SELECT id, name, assistant_id, COALESCE(consecutive_failures,0), is_enabled
         FROM scheduled_task",
    )?;
    let tasks: Vec<(i64, String, i64, i64, bool)> = task_stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut run_stmt = conn.prepare(
        "SELECT run_id, status, COALESCE(notify,0), conversation_id
         FROM scheduled_task_run
         WHERE task_id=?1 AND COALESCE(unixepoch(started_time),0) >= ?2
         ORDER BY started_time DESC, id DESC LIMIT 40",
    )?;
    let mut outcome_stmt = if has_outcome {
        Some(conn.prepare(
            "SELECT CASE WHEN json_valid(outcome_json) THEN json_extract(outcome_json,'$.end_reason') END
             FROM scheduled_task_run_outcome WHERE run_id=?1",
        )?)
    } else {
        None
    };

    let mut findings = Vec::new();
    for (task_id, task_name, assistant_id, consecutive_failures, is_enabled) in tasks {
        if let Some(target_assistant) = assistant_filter {
            if assistant_id != target_assistant {
                continue;
            }
        }
        let runs: Vec<(String, String, i64, Option<i64>)> = run_stmt
            .query_map(params![task_id, since_ts], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if runs.is_empty() && consecutive_failures < 2 {
            continue;
        }
        let total_runs = runs.len() as i64;
        let mut failed_runs = 0i64;
        let mut silent_runs = 0i64;
        let mut stuck_or_limit_runs = 0i64;
        let mut measured_run_tokens = Vec::new();
        let mut unknown_token_runs = 0i64;

        for (run_id, status, notify, conv_id) in &runs {
            if status == "failed" {
                failed_runs += 1;
            } else if status == "completed" && *notify == 0 {
                silent_runs += 1;
            }
            if let Some(stmt) = outcome_stmt.as_mut() {
                let end_reason: Option<String> = stmt
                    .query_row([run_id], |r| r.get(0))
                    .ok()
                    .flatten();
                if matches!(
                    end_reason.as_deref(),
                    Some("loop_stuck" | "max_rounds" | "timeout")
                ) {
                    stuck_or_limit_runs += 1;
                }
            }
            if let Some(cid) = conv_id {
                match conv_tokens.get(cid) {
                    Some((tokens, measured, _)) if *measured > 0 => measured_run_tokens.push(*tokens),
                    _ => unknown_token_runs += 1,
                }
            } else {
                unknown_token_runs += 1;
            }
        }

        let avg_measured_tokens = if measured_run_tokens.is_empty() {
            None
        } else {
            Some(measured_run_tokens.iter().sum::<i64>() / measured_run_tokens.len() as i64)
        };

        let mut reasons = Vec::new();
        if consecutive_failures >= 2 || failed_runs >= 2 {
            reasons.push(format!(
                "近期失败偏高（窗口内失败 {failed_runs}/{total_runs} 次，连续失败 {consecutive_failures} 次）"
            ));
        }
        if stuck_or_limit_runs > 0 {
            reasons.push(format!("触发空转/超时/轮次上限 {stuck_or_limit_runs} 次"));
        }
        if is_enabled && total_runs >= SCHEDULED_IDLE_MIN_RUNS && silent_runs * 100 / total_runs >= 80 {
            reasons.push(format!(
                "高频低产出空转（{total_runs} 次运行中 {silent_runs} 次无通知输出）"
            ));
        }
        if let Some(avg) = avg_measured_tokens {
            if avg >= SCHEDULED_HIGH_AVG_TOKENS {
                reasons.push(format!("单次平均消耗偏高（约 {avg} tokens/次）"));
            }
        }
        if !reasons.is_empty() {
            findings.push(ScheduledTaskInefficiency {
                task_id,
                task_name,
                assistant_name: assistant_names
                    .get(&assistant_id)
                    .cloned()
                    .unwrap_or_default(),
                total_runs,
                failed_runs,
                silent_runs,
                consecutive_failures,
                stuck_or_limit_runs,
                avg_measured_tokens,
                unknown_token_runs,
                reasons,
            });
        }
    }
    findings.sort_by(|a, b| {
        b.failed_runs
            .cmp(&a.failed_runs)
            .then_with(|| b.stuck_or_limit_runs.cmp(&a.stuck_or_limit_runs))
            .then_with(|| b.silent_runs.cmp(&a.silent_runs))
            .then_with(|| a.task_id.cmp(&b.task_id))
    });
    findings.truncate(6);
    Ok(findings)
}

/// 零 AI 成本程序预筛：在授权范围内检测用量异常、工具高频报错与定时任务低效空转。
pub(super) fn prescreen(
    conn: &Connection,
    mcp: &Connection,
    cfg: &Config,
    assistant_names: &HashMap<i64, String>,
    window_days: u32,
    now_ts: i64,
) -> Result<UsagePrescreen> {
    prescreen_filtered(conn, mcp, cfg, assistant_names, window_days, now_ts, None, None)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prescreen_filtered(
    conn: &Connection,
    mcp: &Connection,
    cfg: &Config,
    assistant_names: &HashMap<i64, String>,
    window_days: u32,
    now_ts: i64,
    assistant_filter: Option<i64>,
    conversation_filter: Option<i64>,
) -> Result<UsagePrescreen> {
    let days = window_days.clamp(1, 30);
    let since_ts = now_ts - i64::from(days) * 86_400;
    let scoped = load_scoped_conversations(conn, cfg, assistant_names, assistant_filter, conversation_filter)?;
    let messages = load_window_messages(conn, &scoped, since_ts)?;

    let mut total_messages = 0i64;
    let mut measured_messages = 0i64;
    let mut total_tokens = 0i64;
    let mut input_tokens = 0i64;
    let mut output_tokens = 0i64;

    // per-conversation accumulation: (total_tok, measured_turns, unknown_turns, max_turn_tok, latest_msg_id, model, heavy_timestamps)
    struct ConvAcc {
        total_tokens: i64,
        measured_turns: i64,
        unknown_turns: i64,
        max_turn_tokens: i64,
        latest_message_id: i64,
        model_name: String,
        heavy_timestamps: Vec<i64>,
    }
    let mut conv_acc: HashMap<i64, ConvAcc> = HashMap::new();
    let mut model_turn_samples: HashMap<String, Vec<i64>> = HashMap::new();

    for m in &messages {
        total_messages += 1;
        let eff = effective_tokens(m.total_tokens, m.input_tokens, m.output_tokens);
        let acc = conv_acc.entry(m.conversation_id).or_insert_with(|| ConvAcc {
            total_tokens: 0,
            measured_turns: 0,
            unknown_turns: 0,
            max_turn_tokens: 0,
            latest_message_id: m.id,
            model_name: m.model_name.clone(),
            heavy_timestamps: Vec::new(),
        });
        acc.latest_message_id = acc.latest_message_id.max(m.id);
        if !m.model_name.is_empty() {
            acc.model_name = m.model_name.clone();
        }
        if eff > 0 {
            measured_messages += 1;
            total_tokens += eff;
            input_tokens += m.input_tokens.max(0);
            output_tokens += m.output_tokens.max(0);
            acc.total_tokens += eff;
            acc.measured_turns += 1;
            acc.max_turn_tokens = acc.max_turn_tokens.max(eff);
            if eff >= HEAVY_REPEAT_TURN_TOKENS {
                acc.heavy_timestamps.push(m.ts);
            }
            let model_key = if m.model_name.is_empty() {
                "unknown".to_string()
            } else {
                m.model_name.clone()
            };
            model_turn_samples.entry(model_key).or_default().push(eff);
        } else {
            acc.unknown_turns += 1;
        }
    }

    let mut model_p90: HashMap<String, i64> = HashMap::new();
    for (model, mut samples) in model_turn_samples {
        if samples.len() >= 4 {
            model_p90.insert(model, percentile_90(&mut samples));
        }
    }

    let mut high_token_conversations = Vec::new();
    let mut conv_token_summary: HashMap<i64, (i64, i64, i64)> = HashMap::new();
    for (cid, acc) in conv_acc {
        conv_token_summary.insert(cid, (acc.total_tokens, acc.measured_turns, acc.unknown_turns));
        let repeated_heavy = max_cluster_in_window(&acc.heavy_timestamps, HEAVY_REPEAT_WINDOW_SECS);
        let mut reasons = Vec::new();
        if acc.total_tokens >= HIGH_CONVERSATION_TOKENS {
            reasons.push(format!("窗口内累计消耗高（{} tokens）", acc.total_tokens));
        }
        if acc.max_turn_tokens >= HIGH_SINGLE_TURN_TOKENS {
            reasons.push(format!("单轮消耗高（峰值 {} tokens）", acc.max_turn_tokens));
        } else if let Some(&p90) = model_p90.get(&acc.model_name) {
            if p90 > 0
                && acc.max_turn_tokens >= RELATIVE_SPIKE_MIN_TOKENS
                && acc.max_turn_tokens >= p90.saturating_mul(3)
            {
                reasons.push(format!(
                    "单轮峰值（{} tokens）显著高于同模型基线（P90={}）",
                    acc.max_turn_tokens, p90
                ));
            }
        }
        if repeated_heavy >= HEAVY_REPEAT_MIN_TURNS {
            reasons.push(format!(
                "2 小时内连续出现 {repeated_heavy} 次大上下文调用（单次 ≥{HEAVY_REPEAT_TURN_TOKENS} tokens）"
            ));
        }
        if !reasons.is_empty() {
            if let Some(conv) = scoped.get(&cid) {
                high_token_conversations.push(HighTokenAnomaly {
                    conversation_id: cid,
                    kind: conv.kind.clone(),
                    title: conv.title.clone(),
                    assistant_id: conv.assistant_id,
                    assistant_name: conv.assistant_name.clone(),
                    model_name: if acc.model_name.is_empty() {
                        "unknown".into()
                    } else {
                        acc.model_name
                    },
                    total_tokens: acc.total_tokens,
                    max_turn_tokens: acc.max_turn_tokens,
                    measured_turns: acc.measured_turns,
                    unknown_turns: acc.unknown_turns,
                    repeated_heavy_turns: repeated_heavy,
                    reasons,
                    latest_message_id: acc.latest_message_id,
                });
            }
        }
    }
    high_token_conversations.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| b.max_turn_tokens.cmp(&a.max_turn_tokens))
            .then_with(|| a.conversation_id.cmp(&b.conversation_id))
    });
    high_token_conversations.truncate(6);

    let tool_failure_hotspots = detect_tool_failure_hotspots(mcp, &scoped, since_ts)?;
    let scheduled_task_inefficiencies = if conversation_filter.is_some() {
        Vec::new()
    } else {
        detect_scheduled_task_inefficiencies(
            conn,
            cfg,
            assistant_names,
            &conv_token_summary,
            since_ts,
            assistant_filter,
        )?
    };

    let has_anomalies = !high_token_conversations.is_empty()
        || !tool_failure_hotspots.is_empty()
        || !scheduled_task_inefficiencies.is_empty();

    Ok(UsagePrescreen {
        window_days: days,
        coverage: TokenCoverage {
            total_messages,
            measured_messages,
            unknown_messages: total_messages - measured_messages,
            total_tokens,
            input_tokens,
            output_tokens,
            scope_note: scope_label(cfg),
        },
        has_anomalies,
        high_token_conversations,
        tool_failure_hotspots,
        scheduled_task_inefficiencies,
    })
}

/// 后台只读工具 `proactive_usage_stats` 的详细统计输出（包含按模型与助手聚合的覆盖率与异常明细）。
pub(super) fn detailed_stats(
    conn: &Connection,
    mcp: &Connection,
    cfg: &Config,
    assistant_names: &HashMap<i64, String>,
    window_days: u32,
    now_ts: i64,
    assistant_filter: Option<i64>,
    conversation_filter: Option<i64>,
) -> Result<Value> {
    let report = prescreen_filtered(
        conn,
        mcp,
        cfg,
        assistant_names,
        window_days,
        now_ts,
        assistant_filter,
        conversation_filter,
    )?;
    let days = report.window_days;
    let since_ts = now_ts - i64::from(days) * 86_400;
    let scoped = load_scoped_conversations(conn, cfg, assistant_names, assistant_filter, conversation_filter)?;
    let messages = load_window_messages(conn, &scoped, since_ts)?;

    // 按模型聚合（含未知占比，不做助手排名）
    let mut by_model: HashMap<String, (i64, i64, i64, HashSet<i64>)> = HashMap::new();
    for m in &messages {
        let key = if m.model_name.trim().is_empty() {
            "unknown".to_string()
        } else {
            m.model_name.clone()
        };
        let eff = effective_tokens(m.total_tokens, m.input_tokens, m.output_tokens);
        let entry = by_model.entry(key).or_insert_with(|| (0, 0, 0, HashSet::new()));
        if eff > 0 {
            entry.0 += eff;
            entry.1 += 1;
        } else {
            entry.2 += 1;
        }
        entry.3.insert(m.conversation_id);
    }
    let mut model_rows: Vec<Value> = by_model
        .into_iter()
        .map(|(model, (tokens, measured, unknown, convs))| {
            json!({
                "model": model,
                "total_tokens": tokens,
                "measured_messages": measured,
                "unknown_messages": unknown,
                "conversations": convs.len(),
            })
        })
        .collect();
    model_rows.sort_by(|a, b| {
        b["total_tokens"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&a["total_tokens"].as_i64().unwrap_or(0))
    });
    model_rows.truncate(12);

    Ok(json!({
        "window_days": report.window_days,
        "coverage": report.coverage,
        "has_anomalies": report.has_anomalies,
        "high_token_conversations": report.high_token_conversations,
        "tool_failure_hotspots": report.tool_failure_hotspots,
        "scheduled_task_inefficiencies": report.scheduled_task_inefficiencies,
        "by_model": model_rows,
    }))
}
