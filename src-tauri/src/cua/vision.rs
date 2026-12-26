//! System 2 Vision Engine for CUA: resolves any user-selected vision-capable LLM,
//! runs high-definition (720p) visual understanding, screen pointing, and interruptible
//! multi-step desktop execution with UIA semantic snapping + pure visual fallback.
use super::{
    capture::Frame,
    diagnostics as diag,
    input::{Action, Kind, Worker},
    session::{Phase, Version},
    source::Source,
    tools::{self, ActSpec, AnnotateSpec, ShapeSpec},
    ui_tree, Runtime,
};
use crate::{
    api::ai::light_model::LightClient,
    db::{
        llm_db::{is_local_agent_api_type, LLMDatabase},
        system_db::{FeatureConfig, SystemDatabase},
    },
};
use genai::{
    adapter::AdapterKind,
    chat::{ChatMessage, ChatOptions, ChatRequest, ContentPart, MessageContent, ReasoningEffort},
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio_util::sync::CancellationToken;

const MAX_OPERATE_STEPS: usize = 8;
const VISION_TIMEOUT: Duration = Duration::from_secs(35);

#[derive(Clone, Debug, serde::Serialize, PartialEq)]
pub struct VisionModel {
    pub name: String,
    pub code: String,
    pub llm_provider_id: i64,
}

impl VisionModel {
    pub fn value(&self) -> String {
        format!("{}%%{}", self.code, self.llm_provider_id)
    }
}

pub fn available(db: &LLMDatabase) -> Result<Vec<VisionModel>, String> {
    let mut stmt = db
        .conn
        .prepare(
            "SELECT p.name || ' / ' || m.name, m.code, p.id, p.api_type
             FROM llm_model m JOIN llm_provider p ON p.id = m.llm_provider_id
             WHERE p.is_enabled = 1 AND m.vision_support = 1
             ORDER BY p.id, m.id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(3)?,
                VisionModel {
                    name: row.get(0)?,
                    code: row.get(1)?,
                    llm_provider_id: row.get(2)?,
                },
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut models = Vec::new();
    for row in rows {
        let (api, model) = row.map_err(|e| e.to_string())?;
        if !is_local_agent_api_type(&api) && !crate::modelbest::is_duplex(&api, &model.code) {
            models.push(model);
        }
    }
    Ok(models)
}

#[tauri::command]
pub fn get_vision_models_for_select(app_handle: AppHandle) -> Result<Vec<VisionModel>, String> {
    available(&LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?)
}

pub fn configured(app: &AppHandle) -> Result<VisionModel, String> {
    let settings = SystemDatabase::new(app).map_err(|_| "无法读取管家设置")?;
    let value = settings
        .get_feature_config("experimental", "butler_cua_vision_model_id")
        .map_err(|_| "无法读取视觉模型设置")?
        .map(|entry| entry.value)
        .unwrap_or_default();
    let db = LLMDatabase::new(app).map_err(|_| "无法读取提供商")?;
    resolve(&db, &value)
}

pub fn resolve(db: &LLMDatabase, value: &str) -> Result<VisionModel, String> {
    if value.trim().is_empty() {
        return Err("请先在总管家设置中选择实时协助视觉模型".into());
    }
    let model = available(db)?
        .into_iter()
        .find(|m| m.value() == value)
        .ok_or("已选视觉模型已移除、停用或未开启视觉能力，请重新选择")?;
    Ok(model)
}

fn load_feature_map(app: &AppHandle) -> HashMap<String, HashMap<String, FeatureConfig>> {
    let Ok(db) = SystemDatabase::new(app) else {
        return HashMap::new();
    };
    let Ok(rows) = db.get_all_feature_config() else {
        return HashMap::new();
    };
    let mut map: HashMap<String, HashMap<String, FeatureConfig>> = HashMap::new();
    for row in rows {
        map.entry(row.feature_code.clone()).or_default().insert(row.key.clone(), row);
    }
    map
}

async fn build_client(app: &AppHandle, vision: &VisionModel, conversation_id: Option<i64>) -> Result<LightClient, String> {
    let detail = {
        let db = LLMDatabase::new(app).map_err(|e| format!("无法读取模型库：{e}"))?;
        db.get_model_for_request(&vision.llm_provider_id, &vision.code)
            .map_err(|e| format!("视觉模型不可用：{e}"))?
    };
    #[cfg(not(test))]
    if !detail.model.vision_support {
        return Err("所选视觉模型未启用视觉能力，请在提供商设置中勾选视觉支持".into());
    }
    let features = load_feature_map(app);
    LightClient::new(app, conversation_id, &detail, &features)
        .await
        .map_err(|e| format!("初始化视觉模型失败：{e}"))
}

#[cfg(test)]
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct VisionMetric {
    pub stage: &'static str,
    pub effort: String,
    pub ttft_ms: Option<u64>,
    pub content_ttft_ms: Option<u64>,
    pub total_ms: u64,
    pub reasoning_chars: usize,
    pub reasoning_tokens: Option<i32>,
    pub prompt_tokens: Option<i32>,
    pub completion_tokens: Option<i32>,
}

#[cfg(test)]
fn metric_store() -> &'static std::sync::Mutex<Vec<VisionMetric>> {
    static STORE: std::sync::OnceLock<std::sync::Mutex<Vec<VisionMetric>>> = std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

#[cfg(test)]
pub(crate) fn clear_metrics() {
    if let Ok(mut guard) = metric_store().lock() {
        guard.clear();
    }
}

#[cfg(test)]
pub(crate) fn take_metrics() -> Vec<VisionMetric> {
    metric_store()
        .lock()
        .map(|mut guard| std::mem::take(&mut *guard))
        .unwrap_or_default()
}

/// Disable thinking by default for all vision models to minimize CUA latency.
/// Note: `rust-genai`'s Gemini adapter omits `thinkingConfig` for `ReasoningEffort::Zero`,
/// so Gemini 2.x uses `Budget(0)` (thinking off) and Gemini 3 / Gemma 4 uses `Minimal`
/// (its lowest non-omitted level). Providers that reject zero thinking fall back via
/// `fallback_effort`.
fn minimal_thinking_effort(adapter: AdapterKind, model_code: &str) -> Option<ReasoningEffort> {
    #[cfg(test)]
    if let Ok(raw) = std::env::var("CUA_VISION_EFFORT") {
        let trimmed = raw.trim().to_ascii_lowercase();
        if matches!(trimmed.as_str(), "default" | "unset") {
            return None;
        }
        if let Some(effort) = ReasoningEffort::from_keyword(&trimmed) {
            return Some(effort);
        }
    }
    match adapter {
        AdapterKind::Gemini | AdapterKind::Vertex => {
            let lower = model_code.to_ascii_lowercase();
            if lower.contains("gemini-3") || lower.contains("gemma-4") {
                Some(ReasoningEffort::Minimal)
            } else {
                Some(ReasoningEffort::Budget(0))
            }
        }
        _ => Some(ReasoningEffort::Zero),
    }
}

fn is_reasoning_effort_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    let is_client_err = lower.contains("400")
        || lower.contains("422")
        || lower.contains("invalid")
        || lower.contains("unsupported")
        || lower.contains("bad request")
        || lower.contains("not allowed")
        || lower.contains("unrecognized");
    let mentions_reasoning = lower.contains("reasoning")
        || lower.contains("thinking")
        || lower.contains("effort")
        || lower.contains("budget");
    is_client_err && mentions_reasoning
}

fn fallback_effort(current: Option<&ReasoningEffort>, err: &str) -> Option<Option<ReasoningEffort>> {
    if !is_reasoning_effort_error(err) {
        return None;
    }
    match current {
        Some(ReasoningEffort::Zero | ReasoningEffort::Minimal | ReasoningEffort::Budget(0)) => {
            Some(Some(ReasoningEffort::Low))
        }
        Some(ReasoningEffort::Low) => Some(None),
        _ => None,
    }
}

fn effort_label(effort: Option<&ReasoningEffort>) -> String {
    effort.map_or_else(|| "default".to_owned(), ToString::to_string)
}

async fn ask_vision(
    version: Version,
    stage: &'static str,
    client: &LightClient,
    effort: &mut Option<ReasoningEffort>,
    system: &str,
    user_text: &str,
    jpeg_b64: &str,
    max_tokens: u32,
) -> Result<String, String> {
    loop {
        let content = MessageContent::from_parts(vec![
            ContentPart::from_text(user_text),
            ContentPart::from_binary_base64("image/jpeg", jpeg_b64, None),
        ]);
        let request = ChatRequest::new(vec![ChatMessage::user(content)]).with_system(system);
        let mut options = ChatOptions::default()
            .with_temperature(0.1)
            .with_max_tokens(max_tokens)
            .with_include_usage(true);
        if let Some(ref e) = *effort {
            options = options.with_reasoning_effort(e.clone());
        }
        let attempt = tokio::time::timeout(
            VISION_TIMEOUT,
            client.stream_with_options(request, Some(&options)),
        )
        .await
        .map_err(|_| "视觉模型响应超时".to_owned())?;
        match attempt {
            Ok(reply) => {
                let reasoning_tokens = reply
                    .usage
                    .completion_tokens_details
                    .as_ref()
                    .and_then(|d| d.reasoning_tokens);
                diag::record(
                    version,
                    "vision_llm",
                    &[
                        ("ttft_ms", reply.ttft_ms.unwrap_or(reply.total_ms)),
                        ("content_ttft_ms", reply.content_ttft_ms.unwrap_or(reply.total_ms)),
                        ("total_ms", reply.total_ms),
                        ("reasoning_chars", reply.reasoning_chars as u64),
                        ("reasoning_tokens", reasoning_tokens.unwrap_or(0).max(0) as u64),
                    ],
                );
                #[cfg(test)]
                {
                    let label = effort_label(effort.as_ref());
                    println!(
                        "  [VISION_LLM] stage={} effort={} ttft={}ms content_ttft={}ms total={}ms reasoning_chars={} reasoning_tokens={:?} prompt_tokens={:?} out_tokens={:?}",
                        stage,
                        label,
                        reply.ttft_ms.map_or_else(|| "-".into(), |v| v.to_string()),
                        reply.content_ttft_ms.map_or_else(|| "-".into(), |v| v.to_string()),
                        reply.total_ms,
                        reply.reasoning_chars,
                        reasoning_tokens,
                        reply.usage.prompt_tokens,
                        reply.usage.completion_tokens,
                    );
                    if let Ok(mut guard) = metric_store().lock() {
                        guard.push(VisionMetric {
                            stage,
                            effort: label,
                            ttft_ms: reply.ttft_ms,
                            content_ttft_ms: reply.content_ttft_ms,
                            total_ms: reply.total_ms,
                            reasoning_chars: reply.reasoning_chars,
                            reasoning_tokens,
                            prompt_tokens: reply.usage.prompt_tokens,
                            completion_tokens: reply.usage.completion_tokens,
                        });
                    }
                }
                let _ = stage;
                return Ok(reply.text);
            }
            Err(err) => {
                if let Some(next_effort) = fallback_effort(effort.as_ref(), &err) {
                    tracing::info!(
                        from = %effort_label(effort.as_ref()),
                        to = %effort_label(next_effort.as_ref()),
                        %err,
                        "CUA vision reasoning effort rejected by provider; downgrading"
                    );
                    #[cfg(test)]
                    println!(
                        "  [VISION_EFFORT_FALLBACK] {} -> {} (reason: {})",
                        effort_label(effort.as_ref()),
                        effort_label(next_effort.as_ref()),
                        err
                    );
                    *effort = next_effort;
                    continue;
                }
                return Err(err);
            }
        }
    }
}

/// Strip `<think>...</think>` blocks and markdown code fences, then extract the first JSON object.
pub(crate) fn extract_json(raw: &str) -> Option<serde_json::Value> {
    let mut cleaned = raw.trim().to_owned();
    while let Some(start) = cleaned.find("<think>") {
        if let Some(end) = cleaned[start..].find("</think>") {
            cleaned.replace_range(start..start + end + "</think>".len(), "");
        } else {
            cleaned.truncate(start);
            break;
        }
    }
    let s = cleaned.trim();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(s) {
        if v.is_object() {
            return Some(v);
        }
    }
    let first = s.find('{')?;
    let last = s.rfind('}')?;
    if last <= first {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(&s[first..=last]).ok()
}

/// 1. High-definition screen description for `see_screen(question)`.
pub async fn see_screen(
    app: &AppHandle,
    version: Version,
    vision: &VisionModel,
    conversation_id: Option<i64>,
    source: Source,
    frame: Arc<Frame>,
    question: &str,
) -> Result<String, String> {
    diag::record(version, "vision_see", &[]);
    let bounds = frame.transform.bounds;
    let jpeg = frame.jpeg()?.to_owned();
    let ui_summary = tokio::task::spawn_blocking(move || ui_tree::summarize(&source, bounds))
        .await
        .unwrap_or_default();
    let client = build_client(app, vision, conversation_id).await?;
    let mut effort = minimal_thinking_effort(client.adapter(), client.model());
    let system = "你是桌面实时协助的视觉分析模块。结合高清截图和本机控件树，用简短、自然、适合口播的中文直接回答用户关于当前屏幕的问题（80字以内）。严禁编造截图和控件树里不存在的文字。";
    let prompt = format!("用户问题：{question}\n\n本机控件树参考：{ui_summary}");
    let text = ask_vision(version, "see_screen", &client, &mut effort, system, &prompt, &jpeg, 800).await?;
    let clean = strip_think(&text);
    if clean.is_empty() {
        Ok("已查看当前画面，但没有获取到文字描述。".into())
    } else {
        Ok(clean)
    }
}

fn strip_think(raw: &str) -> String {
    let mut s = raw.to_owned();
    while let Some(start) = s.find("<think>") {
        if let Some(end) = s[start..].find("</think>") {
            s.replace_range(start..start + end + "</think>".len(), "");
        } else {
            s.truncate(start);
            break;
        }
    }
    s.trim().to_owned()
}

#[derive(Deserialize)]
struct PointResponse {
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    primary: Option<[f64; 2]>,
    #[serde(default)]
    caption: Option<String>,
    #[serde(default)]
    shapes: Option<Vec<PointShape>>,
    #[serde(default)]
    summary: Option<String>,
}

#[derive(Deserialize)]
struct PointShape {
    kind: String,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    rect: Option<[f64; 4]>,
    #[serde(default)]
    caption: Option<String>,
}

/// 2. High-definition visual pointing & shapes for `point_screen(instruction)`.
pub async fn point_screen(
    app: &AppHandle,
    version: Version,
    vision: &VisionModel,
    conversation_id: Option<i64>,
    source: Source,
    frame: Arc<Frame>,
    instruction: &str,
) -> Result<String, String> {
    diag::record(version, "vision_point", &[]);
    let bounds = frame.transform.bounds;
    let map = frame.transform;
    let jpeg = frame.jpeg()?.to_owned();
    let ui_summary = tokio::task::spawn_blocking(move || ui_tree::summarize(&source, bounds))
        .await
        .unwrap_or_default();
    let client = build_client(app, vision, conversation_id).await?;
    let mut effort = minimal_thinking_effort(client.adapter(), client.model());
    let system = r#"你是桌面实时协助的定位标注模块。根据截图和控件树，仅返回一个严格 JSON 对象（不要任何额外解释）：
{
  "target": "可选：主目标控件的精确名称（若在控件树中存在）",
  "primary": [x, y],
  "caption": "显示在指针旁的简短提示（15字以内）",
  "shapes": [{"kind": "rect 或 ellipse", "target": "可选控件名", "rect": [左, 上, 宽, 高], "caption": "可选短标签"}],
  "summary": "用一句话口头告诉用户位置"
}
坐标统一使用 0~1000 归一化比例坐标（左上 [0,0]，右下 [1000,1000]）。"#;
    let prompt = format!("标注要求：{instruction}\n\n本机控件树参考：{ui_summary}");
    let raw = ask_vision(version, "point_screen", &client, &mut effort, system, &prompt, &jpeg, 1200).await?;
    let val = extract_json(&raw).ok_or_else(|| "视觉模型未返回有效的标注 JSON".to_owned())?;
    let parsed: PointResponse =
        serde_json::from_value(val).map_err(|_| "视觉模型标注格式无效".to_owned())?;

    let primary = parsed.primary.and_then(|p| map.norm_point(p));
    let mut shapes = Vec::new();
    for s in parsed.shapes.unwrap_or_default().into_iter().take(8) {
        let kind = match s.kind.to_ascii_lowercase().as_str() {
            "ellipse" | "circle" | "oval" => "ellipse",
            "rect" | "rectangle" | "box" => "rect",
            _ => continue,
        };
        let target = s.target.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let rect = s.rect.and_then(|r| map.norm_rect(r));
        if target.is_none() && rect.is_none() {
            continue;
        }
        shapes.push(ShapeSpec {
            kind,
            target,
            rect,
            caption: s.caption.unwrap_or_default().trim().chars().take(60).collect(),
        });
    }
    let spec = AnnotateSpec {
        target: parsed.target.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()),
        primary,
        caption: parsed.caption.unwrap_or_default().trim().chars().take(80).collect(),
        shapes,
        bounds,
    };
    tools::apply_overlay(app, version, tools::Tool::Point(spec))
        .await
        .map_err(str::to_owned)?;
    Ok(parsed
        .summary
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "已在屏幕上标出目标位置。".into()))
}

#[derive(Deserialize)]
struct StepResponse {
    #[serde(default)]
    done: bool,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    kind: Option<Kind>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    to_target: Option<String>,
    #[serde(default)]
    point: Option<[f64; 2]>,
    #[serde(default)]
    to: Option<[f64; 2]>,
    #[serde(default)]
    value: Option<String>,
}

/// 3. Interruptible multi-step visual desktop execution loop for `operate_screen(instruction)`.
pub async fn operate_screen(
    app: AppHandle,
    worker: Arc<Worker>,
    version: Version,
    vision: VisionModel,
    conversation_id: Option<i64>,
    source: Source,
    cancel: CancellationToken,
    epoch: Arc<AtomicU64>,
    instruction: String,
) -> Result<String, String> {
    diag::record(version, "vision_operate_start", &[]);
    let start_epoch = epoch.load(Ordering::SeqCst);
    let client = build_client(&app, &vision, conversation_id).await?;
    let mut effort = minimal_thinking_effort(client.adapter(), client.model());
    let system = r#"你是桌面实时协助的精准视觉执行器。结合当前 1280×720 高清截图、本机控件树和已执行步骤历史，决定下一步操作，仅返回一个严格 JSON 对象（不要额外文字）：
若目标已全部完成或无法继续，返回：
{"done": true, "summary": "简短中文结果说明"}
否则返回单步动作：
{
  "done": false,
  "kind": "click | double_click | right_click | middle_click | move | drag | scroll_up | scroll_down | scroll_left | scroll_right | type | key | focus",
  "target": "优先填控件树里看到的精确控件名（如 设置、主题、蓝块）",
  "to_target": "drag 终点控件名（如 绿色区域）",
  "point": [x, y],
  "to": [x, y],
  "value": "type 要输入的文字，或 key 组合键如 Enter、Tab、Ctrl+A"
}
规则：
1. 坐标使用 0~1000 归一化比例坐标（左上 [0,0]，右下 [1000,1000]）。
2. 向输入框输入文字时直接用 kind="type" + target/point + value，系统会自动点击聚焦并输入，不必拆成 click 再 type。
3. 拖动时用 kind="drag"，同时提供 target/point 起点和 to_target/to 终点。
4. 若输入框里已有错误或重复文字，可先执行 key="Ctrl+A"，下一步直接 type 新内容覆盖。
5. 观察最新画面和状态文案确认上一步是否生效，任务全部完成后立刻返回 done=true，不要重复执行已成功的步骤。
6. 不得执行支付、转账、永久删除或密码输入。"#;

    let mut history: Vec<String> = Vec::new();
    for step_idx in 1..=MAX_OPERATE_STEPS {
        if cancel.is_cancelled() || epoch.load(Ordering::SeqCst) != start_epoch {
            return Ok("已按你的指示停止当前操作。".into());
        }
        let frame = {
            let runtime = app.state::<Runtime>();
            let d = runtime.0.lock().await;
            if d.session.version.session_id != version.session_id || d.session.phase != Phase::Active {
                return Ok("协助会话已结束。".into());
            }
            d.live.as_ref().and_then(|l| l.current.clone())
        };
        let Some(frame) = frame else {
            return Err("当前暂无可用屏幕画面，请稍后重试".into());
        };
        let bounds = frame.transform.bounds;
        let map = frame.transform;
        let jpeg = frame.jpeg()?.to_owned();
        let src_clone = source.clone();
        let ui_summary = tokio::task::spawn_blocking(move || ui_tree::summarize(&src_clone, bounds))
            .await
            .unwrap_or_default();

        let history_text = if history.is_empty() {
            "无".to_owned()
        } else {
            history.join("\n")
        };
        let prompt = format!(
            "用户总指令：{instruction}\n当前是第 {step_idx}/{MAX_OPERATE_STEPS} 步。\n已执行步骤：\n{history_text}\n\n本机控件树参考：{ui_summary}"
        );
        let raw = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok("已停止当前操作。".into()),
            res = ask_vision(version, "operate_step", &client, &mut effort, system, &prompt, &jpeg, 1200) => res?,
        };
        if cancel.is_cancelled() || epoch.load(Ordering::SeqCst) != start_epoch {
            return Ok("已按你的指示停止当前操作。".into());
        }

        let val = extract_json(&raw).ok_or_else(|| "视觉模型未返回有效的操作 JSON".to_owned())?;
        let step: StepResponse =
            serde_json::from_value(val).map_err(|_| "视觉模型返回的操作字段无效".to_owned())?;
        if step.done {
            return Ok(step
                .summary
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "操作已完成。".into()));
        }
        let Some(kind) = step.kind else {
            return Ok(step.summary.unwrap_or_else(|| "视觉模型未给出下一步动作。".into()));
        };
        let target = step.target.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let to_target = step.to_target.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let point = step.point.and_then(|p| map.norm_point(p));
        let to = step.to.and_then(|p| map.norm_point(p));
        let value = step.value.filter(|v| !v.is_empty());

        let act_spec = ActSpec {
            target: target.clone(),
            to_target: to_target.clone(),
            point,
            action: Action { target_id: String::new(), kind, value: value.clone(), to },
        };
        let outcome = match tools::execute_act(app.clone(), worker.clone(), version, frame, act_spec).await {
            Ok(msg) => msg,
            Err(err) => format!("失败：{err}"),
        };
        let trace_line = format!(
            "第{step_idx}步 {:?} target={:?} to_target={:?} pt={:?} to={:?} val={:?} -> {}",
            kind, target, to_target, point, to, value, outcome
        );
        #[cfg(test)]
        println!("  [VISION_STEP] {trace_line}");
        history.push(trace_line);
        // Give the target app and WGC a brief moment to render the updated state before the next step.
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok("已停止当前操作。".into()),
            _ = tokio::time::sleep(Duration::from_millis(450)) => {}
        }
    }
    Ok(format!("已执行 {} 步操作，请查看当前画面结果。", history.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_minimal_thinking_effort_selection() {
        assert!(matches!(
            minimal_thinking_effort(AdapterKind::DeepSeek, "deepseek-flash"),
            Some(ReasoningEffort::Zero)
        ));
        assert!(matches!(
            minimal_thinking_effort(AdapterKind::OpenAI, "accounts/fireworks/models/deepseek-v4p1-flash-1214"),
            Some(ReasoningEffort::Zero)
        ));
        assert!(matches!(
            minimal_thinking_effort(AdapterKind::Anthropic, "claude-sonnet-4-6"),
            Some(ReasoningEffort::Zero)
        ));
        assert!(matches!(
            minimal_thinking_effort(AdapterKind::Gemini, "gemini-3-flash"),
            Some(ReasoningEffort::Minimal)
        ));
        assert!(matches!(
            minimal_thinking_effort(AdapterKind::Gemini, "gemini-2.5-flash"),
            Some(ReasoningEffort::Budget(0))
        ));
        assert!(matches!(
            minimal_thinking_effort(AdapterKind::Gemini, "gemini-2.5-pro"),
            Some(ReasoningEffort::Budget(0))
        ));
    }

    #[test]
    fn test_fallback_effort_downgrades_only_on_reasoning_rejection() {
        let reject = "HTTP 400 Bad Request: invalid value for reasoning_effort: 'none'";
        assert!(matches!(
            fallback_effort(Some(&ReasoningEffort::Zero), reject),
            Some(Some(ReasoningEffort::Low))
        ));
        assert!(matches!(
            fallback_effort(Some(&ReasoningEffort::Low), reject),
            Some(None)
        ));
        assert!(fallback_effort(None, reject).is_none());

        let transient = "HTTP 503 Service Unavailable";
        assert!(fallback_effort(Some(&ReasoningEffort::Zero), transient).is_none());
        let auth = "HTTP 401 Unauthorized: invalid api key";
        assert!(fallback_effort(Some(&ReasoningEffort::Zero), auth).is_none());
    }
}
