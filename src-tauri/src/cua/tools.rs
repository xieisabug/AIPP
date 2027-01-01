//! Model-facing tool schema, forgiving argument parsing, semantic UIA target resolution,
//! and action/annotation execution.
use super::{
    capture::{Frame, Transform},
    diagnostics as diag,
    input::{self, Action, Kind, Reply, Request, Ticket, Worker},
    session::{Phase, Version},
    ui_tree, Runtime,
};
pub use super::drawing::{AnnotateSpec, Mark};
#[path = "motion.rs"]
mod motion;
pub(crate) use motion::Motion;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};

/// Tracks in-flight action serialization without permanently locking a turn on failure.
#[derive(Default)]
pub struct Sequence {
    pub steps: u64,
    pub in_flight: bool,
}

impl Sequence {
    pub fn reserve(&mut self) -> bool {
        if self.in_flight {
            return false;
        }
        self.in_flight = true;
        true
    }

    pub fn finish(&mut self, applied: bool) {
        self.in_flight = false;
        if applied {
            self.steps += 1;
        }
    }
}

/// High-level System 1 toolset for pure-audio full-duplex voice model (MiniCPM-o 5.5 Mode::Audio).
/// All visual understanding, screen pointing, and multi-step execution are delegated to the configured
/// high-resolution Vision LLM (System 2).
pub fn audio_init() -> Value {
    let function = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "type":"function","function":{"name":name,"description":description,"parameters":{
                "type":"object","properties":properties,"required":required
            }}
        })
    };
    let tools = vec![
        function(
            "see_screen",
            "查看用户当前共享的桌面画面并回答画面上的内容、文字、按钮或状态。只要用户询问屏幕上有什么，必须先调用此工具，严禁凭空猜测。",
            json!({"question":{"type":"string","description":"用户关于屏幕内容的问题"}}),
            &["question"],
        ),
        function(
            "point_screen",
            "在用户屏幕上标注目标、画箭头、自由绘图或写字，每次追加绘制，不执行点击。用户问某按钮在哪或要求圈出位置时调用。",
            json!({"instruction":{"type":"string","description":"要指出或圈出的目标说明"}}),
            &["instruction"],
        ),
        function(
            "operate_screen",
            "操作用户电脑完成点击、输入文字、按键、滚动、拖动或连续多步操作。把用户完整意图直接传入 instruction，由视觉执行器一步步精准完成。",
            json!({"instruction":{"type":"string","description":"完整、清晰的操作指令，如「点击设置，在主题框输入春天，按回车，再点帮助」或「把蓝块拖动到绿色区域」"}}),
            &["instruction"],
        ),
        function("clear_annotations", "清空当前屏幕上的所有绘图和标注", json!({}), &[]),
    ];
    json!({"type":"session.init","payload":{"fc_duplex":true,"generate_audio":true,"system":{
        "segments":[{"kind":"text","text":"你是桌面实时语音协助助手。你只通过语音与用户实时交流，看不到画面，必须通过工具查看和操作屏幕。用简短、自然、口语化的中文回复。1. 用户问界面上有什么、文字、报错或状态时，立即调用 see_screen。2. 用户问位置、要求绘图、写屏幕文字或圈出元素时，立即调用 point_screen。3. 用户要求点击、输入、拖动、滚动或连续多步操作时，立即调用 operate_screen，把完整需求一次传进去，无需逐步询问确认。4. 用户说清除标注时调用 clear_annotations。5. 用户说暂停、继续、停止任务、询问进度时，立即调用 operate_screen，instruction 只填「暂停」「继续」「停止任务」「做到哪了」之一。用户改口时传入修正后的完整目标。预览和只看使用 point_screen。6. 没有新指令时安静等待，绝不编造屏幕内容。"}],
        "tools":tools
    }}})
}

pub enum VoiceTool {
    See(String),
    Point(String),
    Operate(String),
    Clear,
}

impl VoiceTool {
    pub fn retained_bytes(&self) -> usize {
        let payload = match self {
            Self::Point(s) | Self::See(s) | Self::Operate(s) => s.capacity(),
            Self::Clear => 0,
        };
        std::mem::size_of::<Self>() + payload
    }
}

pub fn parse_voice_tool(event: &Value) -> Option<VoiceTool> {
    if event["type"] != "response.tool_call.done" || !event["error"].is_null() {
        return None;
    }
    let call: Call = serde_json::from_value(event["call"].clone()).ok()?;
    let args = match call.arguments {
        Value::String(raw) => serde_json::from_str(&raw).unwrap_or_else(|_| json!({})),
        Value::Null => json!({}),
        other => other,
    };
    let text_arg = |keys: &[&str]| -> Option<String> {
        for k in keys {
            if let Some(s) = args.get(*k).and_then(Value::as_str) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            }
        }
        None
    };
    match call.name.as_str() {
        "clear_annotations" => Some(VoiceTool::Clear),
        "see_screen" => Some(VoiceTool::See(
            text_arg(&["question", "instruction", "query"]).unwrap_or_else(|| "描述当前屏幕上的主要内容和按钮".into()),
        )),
        "point_screen" => Some(VoiceTool::Point(text_arg(&["instruction", "target", "question"])?)),
        "operate_screen" => Some(VoiceTool::Operate(text_arg(&["instruction", "command", "task"])?)),
        _ => None,
    }
}

pub fn init() -> Value {
    let point = json!({"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2});
    let function = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "type":"function","function":{"name":name,"description":description,"parameters":{
                "type":"object","properties":properties,"required":required
            }}
        })
    };
    let tools = vec![
        function(
            "inspect_ui",
            "读取当前共享窗口的真实标题、页面文字、所有可见按钮/输入框名称及其精确 0~1000 坐标。凡是用户询问界面上有什么、或需要准确找到控件时必须先调用此工具，严禁靠模糊画面猜测文字。",
            json!({}),
            &[],
        ),
        function(
            "annotate",
            "在画面追加绘图或文字，颜色和填充使用 CSS 颜色，如 #RRGGBB。线条、箭头、自由曲线和多边形用 points 点列，文字用单点 points 和 text。可传 target 控件名自动精确吸附，或传 0~1000 归一化坐标 primary=[x,y]。",
            json!({
                "target":{"type":"string","description":"可选：要指向的控件或文字名称，本机会自动精确吸附"},
                "primary":point,"caption":{"type":"string"},"shapes":{"type":"array","items":{
                    "type":"object","properties":{"kind":{"type":"string","enum":["ellipse","rect","line","arrow","polyline","polygon","path","text"]},
                        "points":{"type":"array","items":point},"text":{"type":"string"},
                        "color":{"type":"string"},"fill":{"type":"string"},"opacity":{"type":"number"},
                        "width":{"type":"number"},"size":{"type":"number"},"target":{"type":"string"},"caption":{"type":"string"},
                        "rect":{"type":"array","description":"归一化 0~1000 的 [左,上,宽,高]","items":{"type":"number"},"minItems":4,"maxItems":4}},
                    "required":["kind"]}}
            }),
            &[],
        ),
        function("clear_annotations", "清空当前屏幕标注", json!({}), &[]),
        function(
            "act",
            "执行一步电脑操作。强烈建议传 target 指定目标控件名称（如「设置」「主题」「蓝块」），拖动时传 to_target 指定终点名称（如「绿色区域」），本机会自动解析精确像素；若无控件名则使用 0~1000 归一化坐标 point 和 to。",
            json!({
                "kind":{"type":"string","enum":["click","double_click","right_click","middle_click","move","drag","scroll_up","scroll_down","scroll_left","scroll_right","type","key","focus"]},
                "target":{"type":"string","description":"目标控件或文字名称（如 设置、主题、蓝块），本机会自动精确匹配"},
                "to_target":{"type":"string","description":"drag 拖动终点的控件或文字名称（如 绿色区域）"},
                "point":point,"to":point,
                "value":{"type":"string","description":"type 传输入文本，key 传 Enter、Tab、Ctrl+A、Ctrl+Enter 等按键组合"}
            }),
            &["kind"],
        ),
    ];
    json!({"type":"session.init","payload":{"fc_duplex":true,"generate_audio":true,"system":{
        "segments":[{"kind":"text","text":"你是实时桌面协助助手。视频流分辨率较低，绝对不要凭画面猜测页面标题或按钮文字！当用户问界面上有什么、或在操作前不确定控件名称与位置时，先调用 inspect_ui 获取当前窗口的真实文字与精确坐标。用简短自然的中文回答。调用 act 时尽量传 target（如 target=\"设置\"、target=\"主题\"、target=\"蓝块\"，拖动终点传 to_target=\"绿色区域\"），也可同时传 0~1000 坐标 point/to；用户要求连续操作时直接逐步调用 act 完成，无需逐步询问确认。向输入框填字直接调用 act(kind=\"type\", target=输入框名, value=文本)。指出位置、绘图、在屏幕上标字调用 annotate。不得替用户完成支付、转账、永久删除或填写密码。"}],
        "tools":tools
    }}})
}

#[derive(Deserialize)]
struct Call {
    name: String,
    #[serde(default)]
    arguments: Value,
}

#[derive(Deserialize)]
struct Operation {
    kind: input::Kind,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    to_target: Option<String>,
    #[serde(default)]
    point: Option<[f64; 2]>,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    to: Option<[f64; 2]>,
}

pub const TARGET_CHANGED: &str = "目标位置已变化，正在重新定位";

// Only implicit keyboard operations depend on the focused widget at planning time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Focus {
    window: isize,
    point: Option<[i32; 2]>,
}

impl Focus {
    pub async fn read(source: &super::source::Source) -> Option<Self> {
        let source = source.clone();
        tokio::task::spawn_blocking(move || {
            let window = input::foreground();
            let point = ui_tree::focused_point(&source, Kind::Type);
            Self { window, point }
        }).await.ok()
    }
}

pub struct ActSpec {
    pub focus: Option<Focus>,
    pub target: Option<String>,
    pub to_target: Option<String>,
    pub point: Option<[i32; 2]>,
    pub action: Action,
}

pub enum Tool {
    Inspect,
    Point(AnnotateSpec),
    Clear,
    Act(ActSpec),
}

fn clean_opt(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

pub fn parse(event: &Value, map: Transform) -> Option<Tool> {
    if event["type"] != "response.tool_call.done" || !event["error"].is_null() {
        return None;
    }
    let call: Call = serde_json::from_value(event["call"].clone()).ok()?;
    let args = match call.arguments {
        Value::String(raw) => serde_json::from_str(&raw).unwrap_or_else(|_| json!({})),
        Value::Null => json!({}),
        other => other,
    };
    match call.name.as_str() {
        "inspect_ui" => Some(Tool::Inspect),
        "clear_annotations" => Some(Tool::Clear),
        "act" => {
            let op: Operation = serde_json::from_value(args).ok()?;
            let target = clean_opt(op.target);
            let to_target = clean_opt(op.to_target);
            let point = match op.point {
                Some(raw) => Some(map.norm_point(raw)?),
                None => None,
            };
            let to = match op.to {
                Some(raw) => Some(map.norm_point(raw)?),
                None => None,
            };
            // Need at least a target name or a coordinate (unless Key which acts on current focus).
            if target.is_none() && point.is_none() && op.kind != Kind::Key {
                return None;
            }
            if op.kind == Kind::Drag && to_target.is_none() && to.is_none() {
                return None;
            }
            let value = op.value.filter(|v| !v.is_empty());
            // For `permitted()` check before resolution, pass dummy `to` if `to_target` will supply it.
            let check_action = Action {
                target_id: String::new(),
                kind: op.kind,
                value: value.clone(),
                to: to.or_else(|| to_target.as_ref().map(|_| [0, 0])),
            };
            if !input::permitted(&check_action, target.as_deref().unwrap_or("")) {
                return None;
            }
            Some(Tool::Act(ActSpec {
                focus: None,
                target,
                to_target,
                point,
                action: Action { target_id: String::new(), kind: op.kind, value, to },
            }))
        }
        "annotate" => {
            let mark: Mark = serde_json::from_value(args).ok()?;
            let spec = mark.project(map);
            if spec.target.is_none() && spec.primary.is_none() && spec.shapes.is_empty() {
                return None;
            }
            Some(Tool::Point(spec))
        }
        _ => None,
    }
}

fn action_ink(point: [i32; 2], kind: Kind, name: &str, bounds: super::source::Bounds, scale: f64, pulse: bool) -> Value {
    let caption = if !name.is_empty() {
        format!("{} · {}", kind.label(), name)
    } else {
        kind.label().to_owned()
    };
    json!({
        "primary": {"targetId": "action", "x": point[0], "y": point[1]},
        "caption": caption,
        "shapes": [],
        "origin": [bounds.x, bounds.y],
        "scale": scale,
        "actionPulse": pulse
    })
}

/// Inspect active window UIA controls off the async executor so the stream never blocks.
pub async fn inspect_screen(app: &AppHandle, version: Version, bounds: super::source::Bounds) -> Result<String, &'static str> {
    let source = {
        let runtime = app.state::<Runtime>();
        let desktop = runtime.0.lock().await;
        if desktop.session.version != version || desktop.session.phase != Phase::Active {
            return Err("协助状态已变化");
        }
        desktop.live.as_ref().ok_or("协助已结束")?.source.clone()
    };
    let summary = tokio::task::spawn_blocking(move || ui_tree::summarize(&source, bounds))
        .await
        .map_err(|_| "读取控件失败")?;
    Ok(summary)
}

/// Fast UI-only execution for annotate / clear_annotations without blocking behind `act`.
pub async fn apply_overlay(app: &AppHandle, version: Version, tool: Tool) -> Result<String, &'static str> {
    let runtime = app.state::<Runtime>();
    match tool {
        Tool::Clear => {
            let mut desktop = runtime.0.lock().await;
            if desktop.session.version != version || desktop.session.phase != Phase::Active {
                return Err("未执行，协助会话已变化");
            }
            let live = desktop.live.as_mut().ok_or("协助已结束")?;
            live.clear_annotations();
            desktop.session.seq += 1;
            desktop.publish(app);
            Ok("已清除标注".into())
        }
        Tool::Point(spec) => {
            let pending = {
                let desktop = runtime.0.lock().await;
                desktop.live.as_ref().ok_or("协助已结束")?.drawing.pending.clone()
            };
            stream_overlay(app, version, spec, &pending, true).await
        }
        Tool::Inspect | Tool::Act(_) => Err("内部工具分派错误"),
    }
}

pub async fn stream_overlay(
    app: &AppHandle, version: Version, spec: AnnotateSpec,
    pending: &tokio_util::sync::CancellationToken, publish: bool,
) -> Result<String, &'static str> {
    #[cfg(not(windows))]
    if super::portable::wayland() {
        return Err("当前系统不支持悬浮标注，请口述位置");
    }
    let runtime = app.state::<Runtime>();
    let source = {
        let desktop = runtime.0.lock().await;
        if desktop.session.version != version || desktop.session.phase != Phase::Active {
            return Err("未执行，协助会话已变化");
        }
        let live = desktop.live.as_ref().ok_or("协助已结束")?;
        live.source.clone()
    };
    // Resolve any semantic target names against live UIA tree off-thread.
    let bounds = spec.bounds;
    let resolved = tokio::task::spawn_blocking(move || {
        let primary_pt = spec
            .target
            .as_deref()
            .and_then(|q| ui_tree::resolve_target(&source, bounds, q, None, spec.primary).map(|n| n.center))
            .or(spec.primary);
        let shapes: Vec<_> = spec.shapes.into_iter()
            .filter_map(|shape| shape.resolve(&source, bounds)).collect();
        let pointer = primary_pt.filter(|p| source.includes(*p)).map(|[x, y]| json!({
            "primary": {"targetId": "pointer", "x": x, "y": y},
            "caption": spec.caption,
            "actionPulse": false
        }));
        (pointer, shapes)
    })
    .await
    .map_err(|_| "标注解析失败")?;

    let mut desktop = runtime.0.lock().await;
    if desktop.session.version != version || desktop.session.phase != Phase::Active {
        return Err("未执行，协助会话已变化");
    }
    let live = desktop.live.as_mut().ok_or("协助已结束")?;
    if pending.is_cancelled() { return Err("已清除标注"); }
    let (pointer, shapes) = resolved;
    if live.paused_notice.is_some() || live.current.as_ref().is_some_and(|f| f.transform.bounds != bounds)
        || (pointer.is_none() && shapes.is_empty()) {
        return Err("未找到共享范围内的标注目标");
    }
    live.drawing.append(shapes)?;
    if pointer.is_some() { live.ink = pointer; }
    desktop.session.seq += 1;
    // Avoid emitting the entire accumulated canvas for every line of a single network chunk.
    // Dispatch also publishes the final state when the stream ends.
    if publish { desktop.publish(app); }
    Ok("已在屏幕上标出".into())
}

pub(super) struct AppliedAction {
    pub summary: String,
    pub click_name_mismatch: bool,
}

pub(super) async fn execute_act(
    app: AppHandle,
    worker: Arc<Worker>,
    version: Version,
    frame: Arc<Frame>,
    spec: ActSpec,
    motion: Option<&mut Motion>,
) -> Result<AppliedAction, &'static str> {
    super::replay::save(version, "action_request", || {
        let b = frame.transform.bounds;
        json!({
            "kind": spec.action.kind, "value": spec.action.value,
            "target": spec.target, "to_target": spec.to_target,
            "point": spec.point, "to": spec.action.to,
            "bounds": [b.x, b.y, b.width, b.height],
        })
    });
    // Capture every exit, including checks before the native worker sees a request.
    let result = execute_checked(app, worker, version, frame, spec, motion).await;
    super::replay::save(version, "action_result", || json!({
        "result": result.as_ref().map(|action| &action.summary),
    }));
    result
}

// Completion of destructive or externally visible operations still needs a
// fresh, independent verdict, including when the control did not need a prompt.
fn review_required(kind: Kind, name: &str) -> bool {
    if matches!(kind, Kind::Key | Kind::Type | Kind::Drag) { return true; }
    let label = name.to_lowercase();
    ["删除", "提交", "发送", "下单", "转账", "投币", "授权", "确认", "确定", "发布", "清空",
     "send", "submit", "delete", "confirm", "publish"].iter().any(|s| label.contains(s))
}

fn confirm_mismatched_click(action: &Action, requested: &str, actual: &str) -> bool {
    [requested, actual].iter().any(|name| {
        input::is_sensitive(action, name) || review_required(action.kind, name)
    })
}

async fn execute_checked(
    app: AppHandle,
    worker: Arc<Worker>,
    version: Version,
    frame: Arc<Frame>,
    mut spec: ActSpec,
    mut motion: Option<&mut Motion>,
) -> Result<AppliedAction, &'static str> {
    let runtime = app.state::<Runtime>();
    let (ticket, source, scale) = {
        let mut desktop = runtime.0.lock().await;
        let stale = "未执行，协助状态已变化";
        if desktop.session.version != version
            || desktop.session.phase != Phase::Active
        {
            return Err(stale);
        }
        let live = desktop.live.as_mut().ok_or(stale)?;
        let bounds = frame.transform.bounds;
        diag::record(
            version,
            "frame_check",
            &[
                ("action", spec.action.kind as u64),
                ("age_ms", frame.sampled.elapsed().as_millis() as u64),
                ("width", bounds.width as u64),
                ("height", bounds.height as u64),
            ],
        );
        if live.paused_notice.is_some() || live.task.paused {
            return Err("操作已暂缓，等待确认当前指令");
        }
        if live.current.as_ref().is_some_and(|f| f.transform != frame.transform) {
            return Err("共享区域已变化，请重新定位");
        }
        if !live.sequence.reserve() {
            return Err("上一步仍在执行中，请稍候");
        }
        let ticket = Ticket {
            cancel: live.task.token.clone(),
            foreground_allowed: live.task.foreground.clone(),
            epoch: live.epoch.clone(),
            version,
            deadline: Instant::now() + Duration::from_millis(1500),
            bounds,
        };
        (ticket, live.source.clone(), live.scale)
    };

    // Resolve semantic target / to_target names to exact UIA centers before locating.
    // Always fall back to the model's visual coordinate (`hint_pt` / `hint_to`) when UIA
    // does not expose or cannot uniquely match the control — never discard a valid coordinate.
    let bounds = frame.transform.bounds;
    let kind = spec.action.kind;
    let src_for_resolve = source.clone();
    let target_query = spec.target.clone();
    let to_query = spec.to_target.clone();
    let hint_pt = spec.point;
    let hint_to = spec.action.to;
    let implicit = matches!(kind, Kind::Key | Kind::Type) && hint_pt.is_none() && target_query.is_none();
    let (resolved_point, resolved_to, resolved_name, snapped, exact, exact_to) = tokio::task::spawn_blocking(move || {
        let matched = target_query.as_deref().and_then(|q| {
            let node = ui_tree::resolve_target(&src_for_resolve, bounds, q, Some(kind), hint_pt)?;
            // Don't redirect a visual click to a different, loosely related control.
            if cfg!(windows) && kind.is_click() && hint_pt.is_some() && !input::target_matches(q, &node.name) {
                return None;
            }
            Some(node)
        });
        let matched_to = to_query
            .as_deref()
            .and_then(|q| ui_tree::resolve_target(&src_for_resolve, bounds, q, None, hint_to));
        let snapped = matched.is_some();
        let exact = matched.as_ref().is_some_and(|node| target_query.as_ref() == Some(&node.name));
        let exact_to = matched_to.as_ref().is_some_and(|node| to_query.as_ref() == Some(&node.name));
        let pt = matched
            .as_ref()
            .map(|n| n.center)
            .or(hint_pt)
            .or_else(|| {
                (target_query.is_none() || (!cfg!(target_os = "macos") && matches!(kind, Kind::Key | Kind::Type))
                    || matches!(kind, Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight))
                    .then(|| ui_tree::focused_point(&src_for_resolve, kind))
                    .flatten()
            });
        let to = matched_to.as_ref().map(|n| n.center).or(hint_to);
        let name = matched
            .map(|n| n.name)
            .or(target_query)
            .unwrap_or_default();
        (pt, to, name, snapped, exact, exact_to)
    })
    .await
    .unwrap_or_default();

    super::replay::save(version, "target_resolution", || json!({
        "point": resolved_point, "to": resolved_to, "name": resolved_name,
        "exact": exact, "exact_to": exact_to, "implicit_focus": implicit,
        "included": resolved_point.map(|pt| source.includes(pt)),
        "to_included": resolved_to.map(|pt| source.includes(pt)),
    }));
    let point = match resolved_point {
        Some(p) => p,
        None => {
            diag::record(version, "target_unresolved", &[("action", kind as u64), ("implicit", implicit as u64)]);
            if implicit {
                let reason = "无法在共享范围内定位键盘焦点，请先按截图坐标点击输入位置";
                finish_step(&app, ticket.version, false, Some(reason)).await;
                return Err(reason);
            }
            finish_step(&app, ticket.version, false, Some("未在屏幕上找到该目标")).await;
            return Err("未在屏幕上找到该目标，请改用明确屏幕坐标重试");
        }
    };
    spec.action.to = resolved_to;
    if kind == Kind::Drag && spec.action.to.is_none() {
        finish_step(&app, ticket.version, false, Some("未找到拖动终点")).await;
        return Err("未找到拖动终点，请结合最新截图坐标重试");
    }
    if !source.includes(point) || spec.action.to.is_some_and(|p| !source.includes(p)) {
        finish_step(&app, ticket.version, false, Some("目标不在共享范围内")).await;
        return Err("目标不在共享范围内");
    }

    // A newly located named control can move. Unnamed coordinates still refer to
    // the image the planner actually saw, including later actions in a batch.
    let located_frame = {
        let desktop = runtime.0.lock().await;
        desktop.live.as_ref().and_then(|live| live.current.clone()).unwrap_or_else(|| frame.clone())
    };
    let point_frame = if exact { &located_frame } else { &frame };
    let end_frame = if exact_to { &located_frame } else { &frame };
    let check_point = hint_pt.is_some() || spec.target.is_some();
    let changed = check_point && !point_frame.stable_at(&located_frame, point);
    let end_changed = spec.action.to.is_some_and(|to| !end_frame.stable_at(&located_frame, to));
    if end_changed || (changed && (motion.is_none() || !motion::Target::eligible(&spec))) {
        diag::record(version, "target_changed_before_locate", &[]);
        super::replay::save(version, "target_changed", || json!({
            "check": "before_locate", "point_changed": changed, "end_changed": end_changed,
        }));
        finish_step(&app, ticket.version, false, Some(TARGET_CHANGED)).await;
        return Err(TARGET_CHANGED);
    }
    let started = Instant::now();
    diag::record(
        ticket.version,
        "locate",
        &[
            ("action", kind as u64),
            ("px", point[0].max(0) as u64),
            ("py", point[1].max(0) as u64),
            ("to_x", spec.action.to.map_or(0, |p| p[0].max(0) as u64)),
            ("to_y", spec.action.to.map_or(0, |p| p[1].max(0) as u64)),
            ("uia_snapped", snapped as u64),
        ],
    );
    // Preserve the original name even when the resolver chose a fuzzy match.
    let expected_click = spec.target.clone().filter(|name| !name.trim().is_empty() &&
        (kind.is_click() || matches!(kind, Kind::Drag | Kind::Focus | Kind::Type)));
    let visual_click = cfg!(windows) && kind.is_click() && hint_pt == Some(point);
    let locate = Request::Locate {
        point, expected_click,
        #[cfg(windows)]
        visual_click,
        #[cfg(target_os = "macos")]
        focus_window: implicit.then(|| spec.focus.map_or(0, |focus| focus.window)),
    };
    let (id, uia_name, aipp, surface) = match worker.request(locate, ticket.clone()).await {
        Reply::Located { id, name, aipp, surface } => (id, name, aipp, surface),
        Reply::Status(status) | Reply::Rejected(status) => {
            diag::status(ticket.version, "locate_failed", status);
            let reason = if status == "foreground_unverified" {
                "定位时无法核实目标窗口焦点，尚未输入，请重新点击输入位置"
            } else { status };
            finish_step(&app, ticket.version, false, Some(reason)).await;
            return Err(reason);
        }
        _ => {
            finish_step(&app, ticket.version, false, Some("未能定位目标")).await;
            return Err("未能定位目标");
        }
    };
    diag::record(ticket.version, "located", &[("elapsed_ms", started.elapsed().as_millis() as u64)]);
    let requested = spec.target.as_deref().unwrap_or_default();
    let mismatch = visual_click && !requested.trim().is_empty() && !input::target_matches(requested, &uia_name);
    if mismatch {
        diag::record(version, "visual_click_name_mismatch", &[]);
        super::replay::save(version, "visual_click", || json!({
            "expected": requested, "actual": uia_name, "point": point,
        }));
    }
    let confirm_aipp = aipp && (input::needs_aipp_confirmation(&spec.action, &uia_name)
        || (mismatch && input::needs_aipp_confirmation(&spec.action, requested)));
    let display_name = if !uia_name.is_empty() { uia_name } else { resolved_name };
    spec.action.target_id = id;
    if !input::valid_args(&spec.action) {
        let reason = if kind == Kind::Key { "不支持该快捷键，未发送，请勿更换拼写重试" } else { "操作参数无效" };
        finish_step(&app, ticket.version, false, Some(reason)).await;
        return Err(reason);
    }
    let sensitive = if mismatch {
        confirm_mismatched_click(&spec.action, requested, &display_name)
    } else {
        input::is_sensitive(&spec.action, &display_name)
    };
    let candidate = motion.as_ref().and_then(|_| motion::Target::new(&spec, point, surface, &display_name, aipp));
    if changed && !motion.as_deref_mut().zip(candidate.as_ref())
        .is_some_and(|(retry, target)| retry.pin(target, point_frame, &located_frame)) {
        diag::record(version, "target_changed_at_locate", &[("retryable", candidate.is_some() as u64)]);
        finish_step(&app, ticket.version, false, Some(TARGET_CHANGED)).await;
        return Err(TARGET_CHANGED);
    }
    super::replay::save(version, "native_target", || json!({
        "name": display_name, "sensitive": sensitive, "aipp": aipp, "confirm_aipp": confirm_aipp,
    }));
    if sensitive || confirm_aipp {
        // Instead of hard-killing the task, ask the user for a 1-click inline confirmation on the bar.
        let mut desc = format_action_desc(kind, &display_name, spec.action.value.as_deref(), point);
        if mismatch {
            desc = format!("原目标「{requested}」，实际将{desc}");
        }
        let approved = request_inline_confirm(&app, ticket.version, desc).await;
        super::replay::save(version, "confirmation", || json!({"decision": approved}));
        match approved {
            Ok(true) => {}
            Ok(false) => {
                finish_step(&app, ticket.version, false, Some("用户跳过了敏感操作")).await;
                return Err("用户跳过了该敏感操作");
            }
            Err(reason) => {
                finish_step(&app, ticket.version, false, Some(reason)).await;
                return Err(reason);
            }
        }
    }

    // Animate the overlay, not the user's hardware cursor. Revalidate after the flight.
    let travel_ms = {
        let mut desktop = runtime.0.lock().await;
        desktop.session.check(version, Phase::Active).map_err(|_| "协助状态已变化")?;
        let live = desktop.live.as_mut().ok_or("共享已结束")?;
        let bounds = frame.transform.bounds;
        let from = live.ink.as_ref().and_then(|ink| {
            let p = &ink["primary"];
            Some([p["x"].as_i64()? as i32, p["y"].as_i64()? as i32])
        }).or_else(|| live.task.last_point.map(|(_, pt)| pt))
          .unwrap_or([bounds.x + bounds.width / 2, bounds.y + bounds.height / 2]);
        let distance = (from[0] as f64 - point[0] as f64).hypot(from[1] as f64 - point[1] as f64);
        let ms = if distance < 2. { 0 } else { (115. + distance / scale.max(1.) / 8.).min(260.) as u64 };
        let mut ink = action_ink(point, kind, &display_name, bounds, scale, false);
        ink["primary"]["travelMs"] = json!(ms);
        live.ink = Some(ink);
        desktop.session.seq += 1;
        desktop.publish(&app);
        ms
    };
    if travel_ms > 0 {
        tokio::time::sleep(Duration::from_millis(travel_ms + 25)).await;
    }

    // Local voice activity is a soft hold. Let it expire or let a new command
    // invalidate this ticket before committing any input.
    loop {
        let wait = {
            let desktop = runtime.0.lock().await;
            if desktop.session.version != version { return Err("指令已更新"); }
            let live = desktop.live.as_ref().ok_or("共享已结束")?;
            live.task.hold_until.and_then(|t| t.checked_duration_since(Instant::now()))
        };
        let Some(duration) = wait else { break };
        tokio::time::sleep(duration.min(Duration::from_millis(40))).await;
    }
    let retrying = motion.as_ref().zip(candidate.as_ref()).is_some_and(|(retry, target)| retry.repeats(target, point_frame));
    if (implicit || retrying) && spec.focus.is_some() && Focus::read(&source).await != spec.focus {
        diag::record(version, "target_focus_changed", &[]);
        super::replay::save(version, "target_changed", || json!({"check": "keyboard_focus"}));
        finish_step(&app, ticket.version, false, Some(TARGET_CHANGED)).await;
        return Err(TARGET_CHANGED);
    }
    let mut act_ticket = ticket.clone();
    // Include per-character pacing and focus checks in the worker deadline.
    let typing = if spec.action.kind == Kind::Type {
        let chars = spec.action.value.as_deref().unwrap_or("").chars().count();
        Duration::from_millis(chars as u64 * 65)
    } else { Duration::ZERO };
    act_ticket.deadline = Instant::now() + Duration::from_millis(3500) + typing;
    let drag_end = spec.action.to;
    let action_desc = format_action_desc(kind, &display_name, spec.action.value.as_deref(), drag_end.unwrap_or(point));
    diag::record(act_ticket.version, "execute", &[]);
    {
        let mut desktop = runtime.0.lock().await;
        desktop.session.check(version, Phase::Active).map_err(|_| "指令已更新")?;
        let live = desktop.live.as_mut().ok_or("共享已结束")?;
        if live.paused_notice.is_some() || live.task.paused {
            live.sequence.finish(false);
            return Err("协助已暂停，操作未提交");
        }
        if live.current.as_ref().is_none_or(|now| now.transform != frame.transform
            || drag_end.is_some_and(|to| !end_frame.stable_at(now, to))
            || ((sensitive || check_point) && !motion::accepts_point(point_frame, now, point,
                motion.as_deref_mut(), candidate.as_ref()))) {
            diag::record(version, "target_changed_before_input", &[]);
            super::replay::save(version, "target_changed", || json!({"check": "before_input"}));
            live.sequence.finish(false);
            return Err(TARGET_CHANGED);
        }
        if live.task.hold_until.is_some_and(|t| Instant::now() < t) {
            live.sequence.finish(false);
            return Err("指令已变化，操作未提交");
        }
        if motion.as_ref().is_some_and(|retry| retry.pinned) {
            diag::record(version, "motion_frame_pinned", &[("action", kind as u64)]);
        }
        live.task.last_point = Some((Instant::now(), drag_end.unwrap_or(point)));
        live.task.hover_frame = None;
        #[cfg(any(windows, target_os = "macos"))]
        { live.task.hover_point = (kind == Kind::Move).then_some(point); }
        live.task.ledger.sent_input |= kind != Kind::Move;
        if sensitive || confirm_aipp || review_required(kind, &display_name) {
            live.task.ledger.requires_review = true;
        }
    }
    let reply = worker.request(Request::Act(spec.action), act_ticket.clone()).await;
    match &reply {
        Reply::Applied(status) => diag::status(act_ticket.version, "applied", status),
        Reply::Status(status) | Reply::Rejected(status) => diag::status(act_ticket.version, "action_failed", status),
        _ => {}
    }

    let mut desktop = runtime.0.lock().await;
    if desktop.session.version != version {
        return Err("协助已结束");
    }
    let Some(live) = desktop.live.as_mut() else { return Err("协助已结束") };
    #[cfg(any(windows, target_os = "macos"))]
    { live.task.hover_point = None; }
    match reply {
        Reply::Located { .. } => {
            live.sequence.finish(false);
            Err("控件响应异常")
        }
        Reply::Applied(_) => {
            live.sequence.finish(true);
            if !matches!(kind, Kind::Move | Kind::Focus) { live.trail.progress(); }
            let step = live.sequence.steps;
            let pulse = kind.is_click() || kind == Kind::Drag;
            let mut ink = action_ink(drag_end.unwrap_or(point), kind, &display_name, frame.transform.bounds, scale, pulse);
            if drag_end.is_none() { ink["primary"]["travelMs"] = json!(travel_ms); }
            live.ink = Some(ink);
            live.notice = action_desc.clone();
            live.task.progress = format!("第 {step} 步 · {action_desc}");
            desktop.session.seq += 1;
            desktop.publish(&app);
            let feedback = action_feedback(kind, &display_name, &action_desc, frame.transform, drag_end.unwrap_or(point));
            Ok(AppliedAction {
                summary: format!("第 {step} 步：{feedback}"),
                click_name_mismatch: mismatch,
            })
        }
        Reply::Rejected(status) | Reply::Status(status) => {
            live.sequence.finish(false);
            if status == "foreground_unverified" {
                live.notice = "未发送，无法核实目标窗口焦点".into();
            } else if status == "foreground_required" {
                live.task.needs_foreground = true;
                live.notice = "需要使用前台键鼠，请在悬浮条确认".into();
            } else {
                live.notice = status.into();
            }
            desktop.session.seq += 1;
            desktop.publish(&app);
            Err(if status == "foreground_unverified" { "未发送，无法核实目标窗口焦点" } else { status })
        }
    }
}

pub(super) fn action_feedback(kind: Kind, name: &str, description: &str, map: Transform, point: [i32; 2]) -> String {
    if matches!(kind, Kind::Type | Kind::Key) { return description.to_owned(); }
    let [horizontal, vertical] = map.normalized(point);
    let label = if name.trim().is_empty() { kind.label() } else { description };
    format!("{label}（截图归一化坐标 {horizontal} {vertical}）")
}

fn format_action_desc(kind: Kind, name: &str, value: Option<&str>, point: [i32; 2]) -> String {
    let target_label = name.trim();
    match kind {
        Kind::Type => {
            let preview = value.unwrap_or("");
            if target_label.is_empty() {
                format!("输入「{preview}」")
            } else {
                format!("在「{target_label}」输入「{preview}」")
            }
        }
        Kind::Key => format!("按键 {}", value.unwrap_or("")),
        _ => {
            if target_label.is_empty() {
                format!("{} ({},{})", kind.label(), point[0], point[1])
            } else {
                format!("{}「{target_label}」", kind.label())
            }
        }
    }
}

async fn request_inline_confirm(app: &AppHandle, version: Version, prompt: String) -> Result<bool, &'static str> {
    let runtime = app.state::<Runtime>();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let token = {
        let mut desktop = runtime.0.lock().await;
        if desktop.session.version != version || desktop.session.phase != Phase::Active {
            return Err("协助状态已变化");
        }
        let live = desktop.live.as_mut().ok_or("协助已结束")?;
        let token = live.task.token.clone();
        live.task.confirm = Some(super::task::PendingConfirm { prompt: prompt.clone(), responder: tx });
        live.notice = format!("请确认：{prompt}");
        live.task.progress = format!("等待确认：{prompt}");
        desktop.session.seq += 1;
        desktop.publish(app);
        token
    };
    let decision = tokio::select! {
        biased;
        _ = token.cancelled() => Err("操作已取消"),
        // Only an explicit answer can authorize this step. Ending, pausing or replacing
        // the task drops the sender or cancels the token, with no worker thread held.
        res = rx => Ok(res.unwrap_or(false)),
    };
    let mut desktop = runtime.0.lock().await;
    if desktop.session.version == version {
        if let Some(live) = desktop.live.as_mut() {
            live.task.confirm = None;
            desktop.session.seq += 1;
            desktop.publish(app);
        }
    }
    decision
}

pub async fn execute(
    app: AppHandle,
    worker: Arc<Worker>,
    version: Version,
    frame: Arc<Frame>,
    tool: Tool,
) -> Result<String, &'static str> {
    match tool {
        Tool::Inspect => inspect_screen(&app, version, frame.transform.bounds).await,
        Tool::Point(_) | Tool::Clear => apply_overlay(&app, version, tool).await,
        Tool::Act(spec) => execute_act(app, worker, version, frame, spec, None).await.map(|action| action.summary),
    }
}

async fn finish_step(app: &AppHandle, version: Version, applied: bool, notice: Option<&str>) {
    let runtime = app.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    if desktop.session.version == version {
        if let Some(live) = desktop.live.as_mut() {
            live.sequence.finish(applied);
            if let Some(text) = notice {
                live.notice = text.to_owned();
                desktop.session.seq += 1;
                desktop.publish(app);
            }
        }
    }
}

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
