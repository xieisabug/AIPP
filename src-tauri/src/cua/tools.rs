//! Model-facing tool schema, forgiving argument parsing, semantic UIA target resolution,
//! and action/annotation execution.
use super::{
    capture::{Frame, Transform},
    diagnostics as diag,
    input::{self, Action, Kind, Reply, Request, Ticket, Worker},
    session::{Phase, Version},
    ui_tree, Runtime,
};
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
            "在用户屏幕上用虚拟大指针和方框/椭圆标出目标位置并配简短提示，不执行点击。用户问某按钮在哪或要求圈出位置时调用。",
            json!({"instruction":{"type":"string","description":"要指出或圈出的目标说明"}}),
            &["instruction"],
        ),
        function(
            "operate_screen",
            "操作用户电脑完成点击、输入文字、按键、滚动、拖动或连续多步操作。把用户完整意图直接传入 instruction，由视觉执行器一步步精准完成。",
            json!({"instruction":{"type":"string","description":"完整、清晰的操作指令，如「点击设置，在主题框输入春天，按回车，再点帮助」或「把蓝块拖动到绿色区域」"}}),
            &["instruction"],
        ),
        function("clear_annotations", "清空当前屏幕上的所有标注和指针", json!({}), &[]),
    ];
    json!({"type":"session.init","payload":{"fc_duplex":true,"generate_audio":true,"system":{
        "segments":[{"kind":"text","text":"你是桌面实时语音协助助手。你只通过语音与用户实时交流，看不到画面，必须通过工具查看和操作屏幕。用简短、自然、口语化的中文回复。1. 用户问界面上有什么、文字、报错或状态时，立即调用 see_screen。2. 用户问位置或要求指出/圈出元素时，立即调用 point_screen。3. 用户要求点击、输入、拖动、滚动或连续多步操作时，立即调用 operate_screen，把完整需求一次传进去，无需逐步询问确认。4. 用户说清除标注时调用 clear_annotations。5. 用户说暂停、继续、停止任务、询问进度时，立即调用 operate_screen，instruction 只填「暂停」「继续」「停止任务」「做到哪了」之一。用户改口时传入修正后的完整目标。预览和只看使用 point_screen。6. 没有新指令时安静等待，绝不编造屏幕内容。"}],
        "tools":tools
    }}})
}

pub enum VoiceTool {
    See(String),
    Point(String),
    Operate(String),
    Clear,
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
            "在画面上显示虚拟指针、气泡说明和框/圈标注。可传 target 控件名自动精确吸附，或传 0~1000 归一化坐标 primary=[x,y]。",
            json!({
                "target":{"type":"string","description":"可选：要指向的控件或文字名称，本机会自动精确吸附"},
                "primary":point,"caption":{"type":"string"},"shapes":{"type":"array","items":{
                    "type":"object","properties":{"kind":{"type":"string","enum":["ellipse","rect"]},"target":{"type":"string"},"caption":{"type":"string","maxLength":60},
                        "rect":{"type":"array","description":"归一化 0~1000 的 [左,上,宽,高]","items":{"type":"number"},"minItems":4,"maxItems":4}},
                    "required":["kind"]}}
            }),
            &["caption"],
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
        "segments":[{"kind":"text","text":"你是实时桌面协助助手。视频流分辨率较低，绝对不要凭画面猜测页面标题或按钮文字！当用户问界面上有什么、或在操作前不确定控件名称与位置时，先调用 inspect_ui 获取当前窗口的真实文字与精确坐标。用简短自然的中文回答。调用 act 时尽量传 target（如 target=\"设置\"、target=\"主题\"、target=\"蓝块\"，拖动终点传 to_target=\"绿色区域\"），也可同时传 0~1000 坐标 point/to；用户要求连续操作时直接逐步调用 act 完成，无需逐步询问确认。向输入框填字直接调用 act(kind=\"type\", target=输入框名, value=文本)。指出位置调用 annotate。不得替用户完成支付、转账、永久删除或填写密码。"}],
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
struct Mark {
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    primary: Option<[f64; 2]>,
    #[serde(default)]
    caption: Option<String>,
    #[serde(default)]
    shapes: Option<Vec<Shape>>,
}

#[derive(Deserialize)]
struct Shape {
    kind: String,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    rect: Option<[f64; 4]>,
    #[serde(default)]
    caption: Option<String>,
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

pub struct AnnotateSpec {
    pub target: Option<String>,
    pub primary: Option<[i32; 2]>,
    pub caption: String,
    pub shapes: Vec<ShapeSpec>,
    pub bounds: super::source::Bounds,
}

pub struct ShapeSpec {
    pub kind: &'static str,
    pub target: Option<String>,
    pub rect: Option<[i32; 4]>,
    pub caption: String,
}

pub const TARGET_CHANGED: &str = "目标位置已变化，正在重新定位";

pub struct ActSpec {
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

fn truncate_chars(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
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
                target,
                to_target,
                point,
                action: Action { target_id: String::new(), kind: op.kind, value, to },
            }))
        }
        "annotate" => {
            let mark: Mark = serde_json::from_value(args).ok()?;
            let target = clean_opt(mark.target);
            let primary = match mark.primary {
                Some(raw) => Some(map.norm_point(raw)?),
                None => None,
            };
            let caption = truncate_chars(mark.caption.as_deref().unwrap_or(""), 80);
            let mut shapes = Vec::new();
            for shape in mark.shapes.unwrap_or_default().into_iter().take(8) {
                let kind = match shape.kind.to_ascii_lowercase().as_str() {
                    "ellipse" | "circle" | "oval" => "ellipse",
                    "rect" | "rectangle" | "box" => "rect",
                    _ => continue,
                };
                let s_target = clean_opt(shape.target);
                let rect = shape.rect.and_then(|r| map.norm_rect(r));
                if s_target.is_none() && rect.is_none() {
                    continue;
                }
                shapes.push(ShapeSpec {
                    kind,
                    target: s_target,
                    rect,
                    caption: truncate_chars(shape.caption.as_deref().unwrap_or(""), 60),
                });
            }
            if target.is_none() && primary.is_none() && shapes.is_empty() {
                return None;
            }
            Some(Tool::Point(AnnotateSpec {
                target,
                primary,
                caption,
                shapes,
                bounds: map.bounds,
            }))
        }
        _ => None,
    }
}

fn action_ink(point: [i32; 2], kind: Kind, name: &str, bounds: super::source::Bounds, scale: f64, pulse: bool) -> Value {
    let caption = if !name.is_empty() && name.chars().count() <= 14 {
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
            live.ink = None;
            live.ink_updated = None;
            desktop.session.seq += 1;
            desktop.publish(app);
            Ok("已清除标注".into())
        }
        Tool::Point(spec) => {
            #[cfg(not(windows))]
            if cfg!(target_os = "macos") || super::portable::wayland() {
                return Err("当前系统不支持悬浮标注，请口述位置");
            }
            let (source, scale) = {
                let desktop = runtime.0.lock().await;
                if desktop.session.version != version || desktop.session.phase != Phase::Active {
                    return Err("未执行，协助会话已变化");
                }
                let live = desktop.live.as_ref().ok_or("协助已结束")?;
                (live.source.clone(), live.scale)
            };
            // Resolve any semantic target names against live UIA tree off-thread.
            let bounds = spec.bounds;
            let resolved = tokio::task::spawn_blocking(move || {
                let primary_pt = spec
                    .target
                    .as_deref()
                    .and_then(|q| ui_tree::resolve_target(&source, bounds, q, None, spec.primary).map(|n| n.center))
                    .or(spec.primary);
                let mut shapes = Vec::new();
                for (i, s) in spec.shapes.into_iter().enumerate() {
                    let rect = s
                        .target
                        .as_deref()
                        .and_then(|q| ui_tree::resolve_target(&source, bounds, q, None, None).map(|n| n.rect))
                        .or(s.rect);
                    let Some(rect) = rect.filter(|r| source.covers(*r)) else { continue };
                    shapes.push(json!({
                        "targetId": i.to_string(),
                        "kind": s.kind,
                        "caption": s.caption,
                        "rect": rect
                    }));
                }
                let primary = primary_pt.filter(|p| source.includes(*p)).map(|[x, y]| json!({"targetId": "pointer", "x": x, "y": y}));
                json!({
                    "primary": primary,
                    "shapes": shapes,
                    "caption": spec.caption,
                    "origin": [bounds.x, bounds.y],
                    "scale": scale,
                    "actionPulse": false
                })
            })
            .await
            .map_err(|_| "标注解析失败")?;

            let mut desktop = runtime.0.lock().await;
            if desktop.session.version != version || desktop.session.phase != Phase::Active {
                return Err("未执行，协助会话已变化");
            }
            let live = desktop.live.as_mut().ok_or("协助已结束")?;
            if live.paused_notice.is_some() || live.current.as_ref().is_some_and(|f| f.transform.bounds != bounds)
                || (resolved["primary"].is_null() && resolved["shapes"].as_array().is_none_or(Vec::is_empty)) {
                return Err("未找到共享范围内的标注目标");
            }
            live.ink = Some(resolved);
            live.ink_updated = Some(Instant::now());
            desktop.session.seq += 1;
            desktop.publish(app);
            Ok("已在屏幕上标出".into())
        }
        Tool::Inspect | Tool::Act(_) => Err("内部工具分派错误"),
    }
}

pub async fn execute_act(
    app: AppHandle,
    worker: Arc<Worker>,
    version: Version,
    frame: Arc<Frame>,
    mut spec: ActSpec,
) -> Result<String, &'static str> {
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
    let (resolved_point, resolved_to, resolved_name) = tokio::task::spawn_blocking(move || {
        let matched = target_query
            .as_deref()
            .and_then(|q| ui_tree::resolve_target(&src_for_resolve, bounds, q, Some(kind), hint_pt));
        let matched_to = to_query
            .as_deref()
            .and_then(|q| ui_tree::resolve_target(&src_for_resolve, bounds, q, None, hint_to));
        let pt = matched
            .as_ref()
            .map(|n| n.center)
            .or(hint_pt)
            .or_else(|| {
                (target_query.is_none() || matches!(kind, Kind::Key | Kind::Type | Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight))
                    .then(|| ui_tree::focused_point(&src_for_resolve, kind))
                    .flatten()
            });
        let to = matched_to.as_ref().map(|n| n.center).or(hint_to);
        let name = matched
            .map(|n| n.name)
            .or(target_query)
            .unwrap_or_default();
        (pt, to, name)
    })
    .await
    .unwrap_or_default();

    let point = match resolved_point {
        Some(p) => p,
        None => {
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
            ("uia_snapped", (!resolved_name.is_empty()) as u64),
        ],
    );
    let (id, uia_name) = match worker.request(Request::Locate(point), ticket.clone()).await {
        Reply::Located { id, name } => (id, name),
        Reply::Status(status) => {
            finish_step(&app, ticket.version, false, Some(status)).await;
            diag::status(ticket.version, "locate_failed", status);
            return Err(status);
        }
        _ => {
            finish_step(&app, ticket.version, false, Some("未能定位目标")).await;
            return Err("未能定位目标");
        }
    };
    diag::record(ticket.version, "located", &[("elapsed_ms", started.elapsed().as_millis() as u64)]);
    let display_name = if !uia_name.is_empty() { uia_name } else { resolved_name };
    spec.action.target_id = id;
    if !input::valid_args(&spec.action) {
        finish_step(&app, ticket.version, false, Some("操作参数无效")).await;
        return Err("操作参数无效");
    }
    if input::is_sensitive(&spec.action, &display_name) {
        // Instead of hard-killing the task, ask the user for a 1-click inline confirmation on the bar.
        let desc = format_action_desc(kind, &display_name, spec.action.value.as_deref(), point);
        let approved = request_inline_confirm(&app, ticket.version, desc).await;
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

    // Show the glowing virtual pointer & action cue on screen before executing.
    {
        let mut desktop = runtime.0.lock().await;
        if desktop.session.version == ticket.version && desktop.session.phase == Phase::Active {
            if let Some(live) = desktop.live.as_mut() {
                live.ink = Some(action_ink(point, kind, &display_name, frame.transform.bounds, scale, false));
                live.ink_updated = Some(Instant::now());
                desktop.session.seq += 1;
                desktop.publish(&app);
            }
        }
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
    let mut act_ticket = ticket.clone();
    act_ticket.deadline = Instant::now() + Duration::from_millis(3500);
    let drag_end = spec.action.to;
    let action_desc = format_action_desc(kind, &display_name, spec.action.value.as_deref(), drag_end.unwrap_or(point));
    diag::record(act_ticket.version, "execute", &[]);
    {
        let mut desktop = runtime.0.lock().await;
        if desktop.session.version != version { return Err("指令已更新"); }
        let live = desktop.live.as_mut().ok_or("共享已结束")?;
        if live.current.as_ref().is_none_or(|now| now.transform != frame.transform) {
            live.sequence.finish(false);
            return Err(TARGET_CHANGED);
        }
        if live.task.hold_until.is_some_and(|t| Instant::now() < t) {
            live.sequence.finish(false);
            return Err("指令已变化，操作未提交");
        }
        live.task.last_point = Some((Instant::now(), drag_end.unwrap_or(point)));
        live.task.ai_cursor = Some((Instant::now(), drag_end.unwrap_or(point)));
    }
    let reply = worker.request(Request::Act(spec.action), act_ticket.clone()).await;
    match &reply {
        Reply::Applied(status) => diag::status(act_ticket.version, "applied", status),
        Reply::Status(status) => diag::status(act_ticket.version, "action_failed", status),
        _ => {}
    }

    let mut desktop = runtime.0.lock().await;
    if desktop.session.version != version {
        return Err("协助已结束");
    }
    let Some(live) = desktop.live.as_mut() else { return Err("协助已结束") };
    match reply {
        Reply::Located { .. } => {
            live.sequence.finish(false);
            Err("控件响应异常")
        }
        Reply::Applied(_) => {
            live.sequence.finish(true);
            let step = live.sequence.steps;
            live.ink = Some(action_ink(drag_end.unwrap_or(point), kind, &display_name, frame.transform.bounds, scale, true));
            live.ink_updated = Some(Instant::now());
            live.task.ai_cursor = Some((Instant::now(), drag_end.unwrap_or(point)));
            live.notice = action_desc.clone();
            live.task.progress = format!("第 {step} 步 · {action_desc}");
            desktop.session.seq += 1;
            desktop.publish(&app);
            Ok(format!("第 {step} 步：{action_desc}"))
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

fn format_action_desc(kind: Kind, name: &str, value: Option<&str>, point: [i32; 2]) -> String {
    let target_label: String = name.trim().chars().take(18).collect();
    match kind {
        Kind::Type => {
            let preview: String = value.unwrap_or("").chars().take(24).collect();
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
        res = tokio::time::timeout(Duration::from_secs(60), rx) => match res {
            Ok(Ok(approved)) => Ok(approved),
            Ok(Err(_)) => Ok(false),
            Err(_) => Err("等待确认超时，已跳过"),
        }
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
        Tool::Act(spec) => execute_act(app, worker, version, frame, spec).await,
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
