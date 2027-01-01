use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tauri::{Emitter, EventId, Listener, Manager};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::artifacts::code_utils::{
    extract_component_name, extract_vue_component_name, is_react_component, is_vue_component,
};
use crate::artifacts::react_preview::{create_react_preview, create_react_preview_for_artifact};
use crate::artifacts::versions::ArtifactVersionRef;
use crate::artifacts::vue_preview::create_vue_preview_for_artifact;
use crate::artifacts::workspace::list_published_artifacts;
use crate::artifacts::{applescript::run_applescript, powershell::run_powershell};
use crate::errors::AppError;
use crate::utils::bun_utils::BunUtils;

// 缓存最后一次预览的 artifact 信息，用于刷新恢复
#[derive(Debug, Clone, Default)]
struct ArtifactPreviewInput {
    lang: String,
    input_str: String,
    db_id: Option<String>,
    assistant_id: Option<i64>,
    conversation_id: Option<i64>,
    artifact_key: Option<String>,
    entry_file: Option<String>,
    version: Option<i64>,
    read_only: bool,
    source_window: Option<String>,
}

impl ArtifactPreviewInput {
    fn for_pop_out(displayed: Option<ArtifactVersionRef>, cached: Option<&Self>) -> Option<Self> {
        if let Some(snapshot) = displayed {
            return Some(Self {
                conversation_id: Some(snapshot.conversation_id),
                artifact_key: Some(snapshot.artifact_key),
                version: Some(snapshot.version),
                ..Self::default()
            });
        }
        let mut input = cached?.clone();
        input.source_window = None;
        Some(input)
    }

    async fn open(self, app_handle: tauri::AppHandle) -> Result<String, String> {
        run_artifacts(
            app_handle,
            &self.lang,
            &self.input_str,
            self.source_window,
            self.conversation_id,
            self.db_id,
            self.assistant_id,
            self.artifact_key,
            self.entry_file,
            self.version,
        )
        .await
        .map_err(|error| error.to_string())
    }
}

// 使用 LazyLock 延迟初始化全局状态
use std::sync::LazyLock;
static LAST_ARTIFACT_CACHE: LazyLock<Arc<Mutex<HashMap<String, ArtifactPreviewInput>>>> =
    LazyLock::new(|| Arc::new(Mutex::new(HashMap::new())));

pub(crate) fn resolve_preview_language<'a>(lang: &'a str, input: &str) -> &'a str {
    if lang != "xml" {
        return lang;
    }

    let mut xml = input.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if let Some(declaration) = xml.strip_prefix("<?xml").filter(|s| s.starts_with(char::is_whitespace)) {
        let Some((_, remaining)) = declaration.split_once("?>") else {
            return lang;
        };
        xml = remaining.trim_start();
    }
    while let Some(comment) = xml.strip_prefix("<!--") {
        let Some((_, remaining)) = comment.split_once("-->") else {
            return lang;
        };
        xml = remaining.trim_start();
    }

    if xml.strip_prefix("<mxfile").or_else(|| xml.strip_prefix("<mxGraphModel")).is_some_and(|suffix| {
        suffix.starts_with(char::is_whitespace) || suffix.starts_with('>') || suffix.starts_with("/>")
    }) {
        "drawio"
    } else {
        lang
    }
}

/// 会话 Artifact 的身份（key、版本、标题、入口）并入预览数据，查看器据此显示版本与加载多文件工程。
fn with_identity(mut data: serde_json::Value, identity: &Option<serde_json::Value>) -> serde_json::Value {
    if let (Some(target), Some(serde_json::Value::Object(fields))) = (data.as_object_mut(), identity) {
        for (key, value) in fields {
            target.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    data
}

/// 保存完成时只推进仍在显示原版的窗口，避免刷新后恢复旧图。
pub(crate) async fn advance_drawio_preview(window: &str, base: &ArtifactVersionRef, version: i64) {
    let mut cache = LAST_ARTIFACT_CACHE.lock().await;
    if let Some(current) = cache.get_mut(window) {
        if current.conversation_id == Some(base.conversation_id)
            && current.artifact_key.as_ref() == Some(&base.artifact_key)
            && current.version == Some(base.version)
        {
            current.version = Some(version);
        }
    }
}

/// 预览显示在哪个窗口：侧栏窗口、聊天窗口里的分栏，其余都用独立预览窗口。
fn preview_cache_key(source_window: Option<&str>) -> &'static str {
    match source_window {
        Some("sidebar") => "sidebar",
        Some("chat_ui") => "chat_ui",
        _ => "artifact_preview",
    }
}

/// 预览嵌在发起窗口里（侧栏、聊天窗口分栏），不打开独立预览窗口。
fn is_embedded_preview(source_window: Option<&str>) -> bool {
    preview_cache_key(source_window) != "artifact_preview"
}

/// 这些类型由查看器直接展示，历史原生脚本只发送源码。
fn viewer_only_type(lang: &str, multi_file: bool, read_only: bool) -> Option<&str> {
    if read_only && matches!(lang, "powershell" | "applescript") {
        Some(lang)
    } else {
        multi_file.then_some("project")
    }
}

fn cached_artifact_matches(
    artifact_key: &str,
    cached_entry_file: Option<&str>,
    candidate_key: &str,
    candidate_entry_file: &str,
) -> bool {
    if candidate_key != artifact_key {
        return false;
    }
    match cached_entry_file {
        Some(entry_file) => {
            candidate_entry_file == entry_file
                || candidate_entry_file == format!("{artifact_key}/{entry_file}")
                || candidate_entry_file
                    .rsplit_once('/')
                    .map(|(_, suffix)| suffix == entry_file)
                    .unwrap_or(false)
        }
        None => true,
    }
}

fn refresh_published_artifact_input(
    app_handle: &tauri::AppHandle,
    mut resolved: ArtifactPreviewInput,
) -> Result<ArtifactPreviewInput, String> {
    let Some(conversation_id) = resolved.conversation_id else {
        return Ok(resolved);
    };
    let Some(artifact_key) = resolved.artifact_key.as_deref() else {
        return Ok(resolved);
    };

    let artifacts = list_published_artifacts(app_handle, conversation_id)?;
    if let Some(item) = artifacts.into_iter().find(|item| {
        cached_artifact_matches(
            artifact_key,
            resolved.entry_file.as_deref(),
            &item.artifact_key,
            &item.entry_file,
        )
    }) {
        resolved.lang = item.language;
        resolved.input_str = item.code;
        resolved.db_id = item.db_id;
        resolved.assistant_id = item.assistant_id;
        resolved.conversation_id = Some(conversation_id);
        resolved.artifact_key = Some(item.artifact_key);
        resolved.entry_file = Some(item.entry_file);
        // 重新发布后恢复显示最新版本
        resolved.version = None;
    }

    Ok(resolved)
}

/// Wait for the ArtifactPreview window to register its event listeners before sending data.
///
/// The frontend now continuously sends ready signals every 200ms until it receives data,
/// so we just need to wait for any ready signal to arrive.
///
/// Improved mechanism:
/// 1. Extended timeout from 2s to 10s for slow machines or first-time loads
/// 2. The frontend sends ready signals repeatedly, so we're more likely to catch one
/// 3. Returns true if ready signal received, false on timeout
async fn wait_for_artifact_preview_ready(
    app_handle: &tauri::AppHandle,
    target_window: &str,
) -> bool {
    use tokio::sync::oneshot;

    let (tx, rx) = oneshot::channel::<()>();
    let sender = Arc::new(Mutex::new(Some(tx)));
    let app_handle_clone = app_handle.clone();
    let ready_event = format!("artifact-preview-ready-{target_window}");

    let listener_id: EventId = app_handle.listen(ready_event.as_str(), move |_event| {
        let sender_clone = sender.clone();
        // Use spawn_blocking to handle the async lock in sync context
        tokio::spawn(async move {
            if let Some(tx) = sender_clone.lock().await.take() {
                let _ = tx.send(());
            }
        });
    });

    // Extended timeout to 10 seconds for reliability
    // The frontend sends ready signals every 200ms, so we should receive one quickly
    let ready = tokio::time::timeout(Duration::from_secs(10), rx).await.is_ok();

    app_handle_clone.unlisten(listener_id);

    if ready {
        tracing::debug!("artifact-preview-ready signal received");
    } else {
        tracing::warn!("Timeout waiting for artifact-preview-ready signal (10s)");
    }

    ready
}

/// 等待「artifact」窗口（打开收藏用）注册好事件监听。
///
/// 先 `listen` 再让调用方发 reset、显示窗口，最后 `wait`：复用中的窗口收到 reset 会立刻回 ready，
/// 先注册监听才不会错过这次回应；新建或刚预热的窗口加载完成后自己会持续发 ready。
pub struct ArtifactReadyWaiter {
    app_handle: tauri::AppHandle,
    listener_id: EventId,
    rx: tokio::sync::oneshot::Receiver<()>,
}

impl ArtifactReadyWaiter {
    pub fn listen(app_handle: &tauri::AppHandle) -> Self {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let sender = Arc::new(std::sync::Mutex::new(Some(tx)));
        let listener_id = app_handle.listen("artifact-ready", move |_event| {
            if let Some(tx) = sender.lock().ok().and_then(|mut guard| guard.take()) {
                let _ = tx.send(());
            }
        });
        Self { app_handle: app_handle.clone(), listener_id, rx }
    }

    /// 最多等 10 秒；超时返回 false（数据仍会发送，窗口若已在监听照样能收到）。
    pub async fn wait(self) -> bool {
        let ready = tokio::time::timeout(Duration::from_secs(10), self.rx).await.is_ok();
        self.app_handle.unlisten(self.listener_id);
        if ready {
            tracing::debug!("artifact-ready signal received");
        } else {
            tracing::warn!("Timeout waiting for artifact-ready signal (10s)");
        }
        ready
    }
}

#[tauri::command]
pub async fn run_artifacts(
    app_handle: tauri::AppHandle,
    lang: &str,
    input_str: &str,
    source_window: Option<String>,
    conversation_id: Option<i64>,
    db_id: Option<String>,
    assistant_id: Option<i64>,
    artifact_key: Option<String>,
    entry_file: Option<String>,
    version: Option<i64>,
) -> Result<String, AppError> {
    // 会话 Artifact：按版本快照预览（未指定时取最新），多文件版本交给工程运行时。
    let pinned = match (conversation_id, artifact_key.as_deref()) {
        (Some(cid), Some(key)) => crate::artifacts::versions::get_version(&app_handle, cid, key, version)
            .map_err(|e| AppError::RunCodeError(format!("读取 Artifact 版本失败：{e:#}")))?,
        _ => None,
    };
    if version.is_some() && pinned.is_none() {
        return Err(AppError::RunCodeError("该 Artifact 版本已不存在".into()));
    }
    let pinned_code = match &pinned {
        Some(detail) => Some(detail.entry_code().map_err(|e| AppError::RunCodeError(format!("{e:#}")))?),
        None => None,
    };
    let pinned_lang = pinned.as_ref().map(|detail| detail.summary.language.clone());
    let (db_id, assistant_id) = match &pinned {
        Some(detail) => (detail.db_id.clone(), detail.assistant_id),
        None => (db_id, assistant_id),
    };
    let mut storage_target = None;
    if pinned.is_none() && (matches!(lang, "react" | "vue" | "jsx" | "tsx") || is_react_component(input_str) || is_vue_component(input_str)) {
        let key = match (conversation_id, artifact_key.as_deref()) {
            (Some(cid), Some(key)) => format!("source:{cid}:{key}"),
            _ => format!("preview:{}:{}", conversation_id.unwrap_or_default(),
                Uuid::new_v5(&Uuid::NAMESPACE_OID, input_str.as_bytes())),
        };
        storage_target = Some(super::storage::register_preview(&app_handle, key,
            artifact_key.as_deref().unwrap_or("临时预览")).map_err(AppError::RunCodeError)?);
    }
    let version = pinned.as_ref().map(|detail| detail.summary.version);
    let is_project = pinned.as_ref().is_some_and(|detail| detail.summary.multi_file);
    let input_str: &str = pinned_code.as_deref().unwrap_or(input_str);
    let lang: &str = pinned_lang.as_deref().unwrap_or(lang);

    if let Some(raw) = input_str.strip_prefix("AIPP_CHOICE_PREVIEW_V1\n") {
        let reference: serde_json::Value = serde_json::from_str(raw).map_err(|e|AppError::ParseError(format!("候选预览引用无效：{e}")))?;
        if conversation_id.is_none() || reference["conversationId"].as_i64() != conversation_id {
            return Err(AppError::RunCodeError("候选预览引用不属于当前会话".into()));
        }
    }
    let target_window = preview_cache_key(source_window.as_deref());
    let request_id = Uuid::new_v4().to_string();

    // 新窗口挂载时可能立即请求恢复，先登记本次打开的版本。
    LAST_ARTIFACT_CACHE.lock().await.insert(
        target_window.to_string(),
        ArtifactPreviewInput {
            lang: lang.to_string(),
            input_str: input_str.to_string(),
            db_id: db_id.clone(),
            assistant_id,
            conversation_id,
            artifact_key,
            entry_file,
            version,
            read_only: pinned.as_ref().is_some_and(|detail| detail.read_only),
            source_window: source_window.clone(),
        },
    );

    if !is_embedded_preview(source_window.as_deref()) {
        let _ = crate::window::open_artifact_preview_window_inner(app_handle.clone()).await;
    }

    // Ensure the preview window is visible and focused so it can attach listeners quickly
    #[cfg(desktop)]
    if !is_embedded_preview(source_window.as_deref()) {
        if let Some(window) = app_handle.get_webview_window("artifact_preview") {
            let _ = window.show();
            let _ = window.set_focus();
        }
    }

    // 发送 reset 事件，通知前端清除旧状态（处理切换 artifact 时的状态清理）
    if let Some(window) = app_handle.get_webview_window(target_window) {
        let _ =
            window.emit_to(window.label(), "artifact-preview-reset", serde_json::json!({ "request_id": request_id }));
        tracing::debug!("artifact-preview-reset event emitted");
    }

    // Avoid first-open race by waiting for the front-end ready event
    let _ = wait_for_artifact_preview_ready(&app_handle, target_window).await;

    // 窗口准备期间可能发布新版。执行本机脚本前重新确认，过期脚本仅显示源码。
    let read_only = match (&pinned, conversation_id) {
        (Some(detail), Some(conversation_id)) if matches!(lang, "powershell" | "applescript") => {
            let snapshot = ArtifactVersionRef {
                conversation_id,
                artifact_key: detail.artifact_key.clone(),
                version: detail.summary.version,
            };
            let (read_only, _) = snapshot.access(&app_handle).map_err(AppError::RunCodeError)?;
            read_only
        }
        (Some(detail), _) => detail.read_only,
        _ => false,
    };
    let identity = pinned.as_ref().map(|detail| serde_json::json!({
        "artifact_key": detail.artifact_key,
        "version": detail.summary.version,
        "name": detail.summary.title,
        "entry_file": detail.summary.entry_file,
        "multi_file": detail.summary.multi_file,
        "read_only": read_only,
    })).or_else(|| storage_target.map(|target| serde_json::json!({ "storage_target": target })));
    if let Some(viewer_type) = viewer_only_type(lang, is_project, read_only) {
        if let Some(window) = app_handle.get_webview_window(target_window) {
            let _ = window.emit_to(window.label(), 
                "artifact-preview-data",
                with_identity(
                    serde_json::json!({
                        "type": viewer_type,
                        "original_code": input_str,
                        "language": lang,
                        "conversation_id": conversation_id,
                        "db_id": db_id.clone(),
                        "assistant_id": assistant_id,
                        "request_id": request_id
                    }),
                    &identity,
                ),
            );
        }
        return Ok(String::new());
    }

    let preview_language = resolve_preview_language(lang, input_str);
    match preview_language {
        "powershell" => {
            if let Some(window) = app_handle.get_webview_window(target_window) {
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-log",
                    serde_json::json!({ "message": "执行 PowerShell 脚本...", "request_id": request_id }),
                );
            }
            let script = input_str.to_owned();
            let result = tokio::task::spawn_blocking(move || run_powershell(&script))
                .await
                .map_err(|e| format!("PowerShell 预览任务中断：{e}"))
                .and_then(|result| result);
            let output = result.map_err(|e| {
                let error_msg = "PowerShell 脚本执行失败:".to_owned() + &e.to_string();
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-error",
                        serde_json::json!({ "message": error_msg, "request_id": request_id }),
                    );
                }
                AppError::RunCodeError(error_msg)
            })?;
            if let Some(window) = app_handle.get_webview_window(target_window) {
                if !output.is_empty() {
                    let _ = window.emit_to(window.label(), "artifact-preview-log", serde_json::json!({
                        "message": output, "request_id": request_id
                    }));
                }
                let _ = window.emit_to(window.label(), "artifact-preview-success", serde_json::json!({
                    "message": "PowerShell 执行完成", "request_id": request_id
                }));
            }
            return Ok(output);
        }
        "applescript" => {
            if let Some(window) = app_handle.get_webview_window(target_window) {
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-log",
                    serde_json::json!({ "message": "执行 AppleScript 脚本...", "request_id": request_id }),
                );
            }
            return Ok(run_applescript(input_str).map_err(|e| {
                let error_msg = "AppleScript 脚本执行失败:".to_owned() + &e.to_string();
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-error",
                        serde_json::json!({ "message": error_msg, "request_id": request_id }),
                    );
                }
                AppError::RunCodeError(error_msg)
            })?);
        }
        "mermaid" => {
            if let Some(window) = app_handle.get_webview_window(target_window) {
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-log",
                    serde_json::json!({ "message": "准备预览 Mermaid 图表...", "request_id": request_id }),
                );
            }
            if let Some(window) = app_handle.get_webview_window(target_window) {
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-data",
                    with_identity(serde_json::json!({
                        "type": "mermaid",
                        "original_code": input_str,
                        "conversation_id": conversation_id,
                        "db_id": db_id.clone(),
                        "assistant_id": assistant_id,
                        "request_id": request_id
                    }), &identity),
                );
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-log",
                    serde_json::json!({
                        "message": format!("mermaid content: {}", input_str),
                        "request_id": request_id
                    }),
                );
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-success",
                    serde_json::json!({ "message": "Mermaid 图表预览已准备完成", "request_id": request_id }),
                );
            }
        }
        "xml" | "svg" | "html" | "markdown" | "md" => {
            if let Some(window) = app_handle.get_webview_window(target_window) {
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-log",
                    serde_json::json!({
                        "message": format!("准备预览 {} 内容...", lang),
                        "request_id": request_id
                    }),
                );
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-data",
                    with_identity(serde_json::json!({
                        "type": lang,
                        "original_code": input_str,
                        "conversation_id": conversation_id,
                        "db_id": db_id.clone(),
                        "assistant_id": assistant_id,
                        "request_id": request_id
                    }), &identity),
                );
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-log",
                    serde_json::json!({
                        "message": format!("{} content: {}", lang, input_str),
                        "request_id": request_id
                    }),
                );
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-success",
                    serde_json::json!({
                        "message": format!("{} 预览已准备完成", lang.to_uppercase()),
                        "request_id": request_id
                    }),
                );
            }
        }
        // 支持 "drawio" 和 "drawio:xml" 两种格式
        lang if lang == "drawio" || lang.starts_with("drawio:") => {
            if let Some(window) = app_handle.get_webview_window(target_window) {
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-log",
                    serde_json::json!({ "message": "准备预览 Draw.io 图表...", "request_id": request_id }),
                );
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-data",
                    with_identity(serde_json::json!({
                        "type": "drawio",
                        "original_code": input_str,
                        "conversation_id": conversation_id,
                        "db_id": db_id.clone(),
                        "assistant_id": assistant_id,
                        "request_id": request_id
                    }), &identity),
                );
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-success",
                    serde_json::json!({ "message": "Draw.io 图表预览已准备完成", "request_id": request_id }),
                );
            }
        }
        "react" | "jsx" => {
            let bun_version = BunUtils::get_bun_version(&app_handle);
            if bun_version.is_err()
                || bun_version.as_ref().unwrap_or(&String::new()).contains("Not Installed")
            {
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), "environment-check", serde_json::json!({
                        "tool": "bun",
                        "message": "React 预览需要 bun 环境，但系统中未安装 bun。是否要自动安装？",
                        "lang": lang,
                        "input_str": input_str,
                        "request_id": request_id
                    }));
                }
                return Ok("等待用户确认安装环境".to_string());
            }

            if is_react_component(input_str) {
                let component_name = extract_component_name(input_str)
                    .unwrap_or_else(|| "UserComponent".to_string());
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-data",
                        with_identity(serde_json::json!({
                            "type": "react",
                            "original_code": input_str,
                            "conversation_id": conversation_id,
                            "db_id": db_id.clone(),
                            "assistant_id": assistant_id,
                            "request_id": request_id
                        }), &identity),
                    );
                }
                let preview_id = create_react_preview_for_artifact(
                    app_handle.clone(),
                    input_str.to_string(),
                    component_name,
                    Some(target_window.to_string()),
                    Some(request_id.clone()),
                )
                .await
                .map_err(|e| {
                    let error_msg = format!("React 组件预览失败: {}", e);
                    if let Some(window) = app_handle.get_webview_window(target_window) {
                        let _ = window.emit_to(window.label(), 
                            "artifact-preview-error",
                            serde_json::json!({ "message": error_msg, "request_id": request_id }),
                        );
                    }
                    AppError::RunCodeError(error_msg)
                })?;
                return Ok(format!("React 组件预览已启动，预览 ID: {}", preview_id));
            } else {
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-error",
                        serde_json::json!({
                            "message": "React 代码片段预览暂不支持，请提供完整的 React 组件代码。",
                            "request_id": request_id
                        }),
                    );
                }
            }
        }
        "vue" => {
            let bun_version = BunUtils::get_bun_version(&app_handle);
            if bun_version.is_err()
                || bun_version.as_ref().unwrap_or(&String::new()).contains("Not Installed")
            {
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), "environment-check", serde_json::json!({
                        "tool": "bun",
                        "message": "Vue 预览需要 bun 环境，但系统中未安装 bun。是否要自动安装？",
                        "lang": lang,
                        "input_str": input_str,
                        "request_id": request_id
                    }));
                }
                return Ok("等待用户确认安装环境".to_string());
            }

            if is_vue_component(input_str) {
                let component_name = extract_vue_component_name(input_str)
                    .unwrap_or_else(|| "UserComponent".to_string());
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-data",
                        with_identity(serde_json::json!({
                            "type": "vue",
                            "original_code": input_str,
                            "conversation_id": conversation_id,
                            "db_id": db_id.clone(),
                            "assistant_id": assistant_id,
                            "request_id": request_id
                        }), &identity),
                    );
                }
                let preview_id = create_vue_preview_for_artifact(
                    app_handle.clone(),
                    input_str.to_string(),
                    component_name,
                    Some(target_window.to_string()),
                    Some(request_id.clone()),
                )
                .await
                .map_err(|e| {
                    let error_msg = format!("Vue 组件预览失败: {}", e);
                    if let Some(window) = app_handle.get_webview_window(target_window) {
                        let _ = window.emit_to(window.label(), 
                            "artifact-preview-error",
                            serde_json::json!({ "message": error_msg, "request_id": request_id }),
                        );
                    }
                    AppError::RunCodeError(error_msg)
                })?;
                return Ok(format!("Vue 组件预览已启动，预览 ID: {}", preview_id));
            } else {
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-error",
                        serde_json::json!({
                            "message": "Vue 代码片段预览暂不支持，请提供完整的 Vue 组件代码。",
                            "request_id": request_id
                        }),
                    );
                }
            }
        }
        // 对于 tsx/ts/js/javascript/typescript 等通用代码格式，自动检测是 React 还是 Vue
        "tsx" | "ts" | "js" | "javascript" | "typescript" => {
            // 优先检测 Vue 组件 (因为 Vue SFC 有明确的 <template> 标记)
            if is_vue_component(input_str) {
                let bun_version = BunUtils::get_bun_version(&app_handle);
                if bun_version.is_err()
                    || bun_version.as_ref().unwrap_or(&String::new()).contains("Not Installed")
                {
                    if let Some(window) = app_handle.get_webview_window(target_window) {
                        let _ = window.emit_to(window.label(), "environment-check", serde_json::json!({
                            "tool": "bun",
                            "message": "Vue 预览需要 bun 环境，但系统中未安装 bun。是否要自动安装？",
                            "lang": lang,
                            "input_str": input_str,
                            "request_id": request_id
                        }));
                    }
                    return Ok("等待用户确认安装环境".to_string());
                }

                let component_name = extract_vue_component_name(input_str)
                    .unwrap_or_else(|| "UserComponent".to_string());
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-data",
                        with_identity(serde_json::json!({
                            "type": "vue",
                            "original_code": input_str,
                            "conversation_id": conversation_id,
                            "db_id": db_id.clone(),
                            "assistant_id": assistant_id,
                            "request_id": request_id
                        }), &identity),
                    );
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-log",
                        serde_json::json!({
                            "message": "检测到 Vue 组件，正在启动预览...",
                            "request_id": request_id
                        }),
                    );
                }
                let preview_id = create_vue_preview_for_artifact(
                    app_handle.clone(),
                    input_str.to_string(),
                    component_name,
                    Some(target_window.to_string()),
                    Some(request_id.clone()),
                )
                .await
                .map_err(|e| {
                    let error_msg = format!("Vue 组件预览失败: {}", e);
                    if let Some(window) = app_handle.get_webview_window(target_window) {
                        let _ = window.emit_to(window.label(), 
                            "artifact-preview-error",
                            serde_json::json!({ "message": error_msg, "request_id": request_id }),
                        );
                    }
                    AppError::RunCodeError(error_msg)
                })?;
                return Ok(format!("Vue 组件预览已启动，预览 ID: {}", preview_id));
            }
            // 其次检测 React 组件
            else if is_react_component(input_str) {
                let bun_version = BunUtils::get_bun_version(&app_handle);
                if bun_version.is_err()
                    || bun_version.as_ref().unwrap_or(&String::new()).contains("Not Installed")
                {
                    if let Some(window) = app_handle.get_webview_window(target_window) {
                        let _ = window.emit_to(window.label(), "environment-check", serde_json::json!({
                            "tool": "bun",
                            "message": "React 预览需要 bun 环境，但系统中未安装 bun。是否要自动安装？",
                            "lang": lang,
                            "input_str": input_str,
                            "request_id": request_id
                        }));
                    }
                    return Ok("等待用户确认安装环境".to_string());
                }

                let component_name = extract_component_name(input_str)
                    .unwrap_or_else(|| "UserComponent".to_string());
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-data",
                        with_identity(serde_json::json!({
                            "type": "react",
                            "original_code": input_str,
                            "conversation_id": conversation_id,
                            "db_id": db_id.clone(),
                            "assistant_id": assistant_id,
                            "request_id": request_id
                        }), &identity),
                    );
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-log",
                        serde_json::json!({
                            "message": "检测到 React 组件，正在启动预览...",
                            "request_id": request_id
                        }),
                    );
                }
                let preview_id = create_react_preview_for_artifact(
                    app_handle.clone(),
                    input_str.to_string(),
                    component_name,
                    Some(target_window.to_string()),
                    Some(request_id.clone()),
                )
                .await
                .map_err(|e| {
                    let error_msg = format!("React 组件预览失败: {}", e);
                    if let Some(window) = app_handle.get_webview_window(target_window) {
                        let _ = window.emit_to(window.label(), 
                            "artifact-preview-error",
                            serde_json::json!({ "message": error_msg, "request_id": request_id }),
                        );
                    }
                    AppError::RunCodeError(error_msg)
                })?;
                return Ok(format!("React 组件预览已启动，预览 ID: {}", preview_id));
            } else {
                let error_msg =
                    "无法识别为 React 或 Vue 组件，请确保代码是完整的组件格式".to_owned();
                if let Some(window) = app_handle.get_webview_window(target_window) {
                    let _ = window.emit_to(window.label(), 
                        "artifact-preview-error",
                        serde_json::json!({ "message": error_msg, "request_id": request_id }),
                    );
                }
                return Err(AppError::RunCodeError(error_msg));
            }
        }
        _ => {
            let error_msg = "暂不支持该语言的代码执行".to_owned();
            if let Some(window) = app_handle.get_webview_window(target_window) {
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-error",
                    serde_json::json!({ "message": error_msg, "request_id": request_id }),
                );
            }
            return Err(AppError::RunCodeError(error_msg));
        }
    }
    Ok(String::new())
}

#[tauri::command]
pub async fn preview_react_component(
    app_handle: tauri::AppHandle,
    component_code: String,
    component_name: Option<String>,
) -> Result<String, String> {
    let name = component_name.unwrap_or_else(|| {
        extract_component_name(&component_code).unwrap_or_else(|| "UserComponent".to_string())
    });
    create_react_preview(app_handle, component_code, name).await
}

#[tauri::command]
pub async fn confirm_environment_install(
    app_handle: tauri::AppHandle,
    tool: String,
    confirmed: bool,
    lang: String,
    input_str: String,
    source_window: Option<String>,
) -> Result<String, String> {
    let target_window = preview_cache_key(source_window.as_deref());
    if !confirmed {
        if let Some(window) = app_handle.get_webview_window(target_window) {
            let _ = window.emit_to(window.label(), "artifact-preview-error", "用户取消了环境安装，预览已停止");
        }
        return Ok("用户取消安装".to_string());
    }

    if let Some(window) = app_handle.get_webview_window(target_window) {
        let _ = window.emit_to(window.label(), "artifact-preview-log", format!("开始安装{} 环境...", tool));
        if tool == "bun" {
            let _ = crate::artifacts::env_installer::install_bun(
                app_handle.clone(),
                Some(target_window.to_string()),
            );
        } else if tool == "uv" {
            let _ = crate::artifacts::env_installer::install_uv(
                app_handle.clone(),
                Some(target_window.to_string()),
            );
        }
        if let Some(window) = app_handle.get_webview_window(target_window) {
            let _ = window.emit_to(window.label(), 
                "environment-install-started",
                serde_json::json!({ "tool": tool, "lang": lang, "input_str": input_str }),
            );
        }
    }
    Ok("开始安装环境".to_string())
}

#[tauri::command]
pub async fn retry_preview_after_install(
    app_handle: tauri::AppHandle,
    lang: String,
    input_str: String,
    source_window: Option<String>,
    conversation_id: Option<i64>,
    db_id: Option<String>,
    assistant_id: Option<i64>,
) -> Result<String, String> {
    // 安装前那次预览已写入缓存；同一份内容时沿用它的会话、绑定与 Artifact 定位，
    // 否则重试会丢掉 artifact_key/entry_file 与 db/助手绑定。
    let cached = {
        let cache = LAST_ARTIFACT_CACHE.lock().await;
        cache
            .get(preview_cache_key(source_window.as_deref()))
            .filter(|c| c.lang == lang && c.input_str == input_str)
            .cloned()
    };
    let (conversation_id, db_id, assistant_id, artifact_key, entry_file, version) = match cached {
        Some(c) => (
            conversation_id.or(c.conversation_id),
            db_id.or(c.db_id),
            assistant_id.or(c.assistant_id),
            c.artifact_key,
            c.entry_file,
            c.version,
        ),
        None => (conversation_id, db_id, assistant_id, None, None, None),
    };
    match run_artifacts(
        app_handle.clone(),
        &lang,
        &input_str,
        source_window,
        conversation_id,
        db_id,
        assistant_id,
        artifact_key,
        entry_file,
        version,
    )
    .await
    {
        Ok(result) => Ok(result),
        Err(e) => Err(e.to_string()),
    }
}

/// 在独立窗口打开分栏正在显示的版本。未记录版本的预览沿用来源窗口缓存。
#[tauri::command]
pub async fn pop_out_artifact_preview(
    app_handle: tauri::AppHandle,
    source_window: String,
    preview_version: Option<ArtifactVersionRef>,
) -> Result<Option<String>, String> {
    let input = {
        let cache = LAST_ARTIFACT_CACHE.lock().await;
        ArtifactPreviewInput::for_pop_out(preview_version, cache.get(preview_cache_key(Some(&source_window))))
    };
    let Some(input) = input else { return Ok(None) };
    input.open(app_handle).await.map(Some)
}

/// 窗口刷新时恢复其版本，收到新的发布事件时才重新读取发布清单。
#[tauri::command]
pub async fn restore_artifact_preview(
    app_handle: tauri::AppHandle,
    source_window: Option<String>,
    follow_latest: Option<bool>,
) -> Result<Option<String>, String> {
    let cache_key = preview_cache_key(source_window.as_deref()).to_string();
    let cache = LAST_ARTIFACT_CACHE.lock().await;
    let Some(artifact) = cache.get(&cache_key).cloned() else {
        tracing::debug!("No cached artifact to restore for {}", cache_key);
        return Ok(None);
    };
    drop(cache);

    let resolved = if follow_latest == Some(true) {
        // 切窗前的发布通知可能晚到，此时应保留刚打开的历史版本。
        if artifact.read_only {
            return Ok(None);
        }
        refresh_published_artifact_input(&app_handle, artifact)?
    } else {
        artifact
    };
    tracing::info!(
        "Restoring artifact preview for {}: lang={}, input_len={}, conversation_id={:?}, source_window={:?}",
        cache_key,
        resolved.lang,
        resolved.input_str.len(),
        resolved.conversation_id,
        resolved.source_window
    );

    let message = format!("Restored {} preview", resolved.lang);
    resolved.open(app_handle).await?;
    Ok(Some(message))
}

#[cfg(test)]
#[path = "preview_router_tests.rs"]
mod preview_router_tests;

#[cfg(test)]
mod tests {
    use super::{cached_artifact_matches, is_embedded_preview, preview_cache_key};

    #[test]
    fn preview_cache_key_routes_sidebar_and_preview_window() {
        assert_eq!(preview_cache_key(Some("sidebar")), "sidebar");
        assert_eq!(preview_cache_key(Some("chat_ui")), "chat_ui");
        assert!(is_embedded_preview(Some("chat_ui")) && is_embedded_preview(Some("sidebar")));
        assert!(!is_embedded_preview(None) && !is_embedded_preview(Some("ask")));
        assert_eq!(preview_cache_key(Some("artifact_preview")), "artifact_preview");
        assert_eq!(preview_cache_key(None), "artifact_preview");
    }

    #[test]
    fn cached_artifact_matches_prefixed_or_relative_entry_file() {
        assert!(cached_artifact_matches(
            "counter",
            Some("src/App.tsx"),
            "counter",
            "counter/src/App.tsx",
        ));
        assert!(cached_artifact_matches("counter", Some("src/App.tsx"), "counter", "src/App.tsx",));
        assert!(!cached_artifact_matches(
            "counter",
            Some("src/App.tsx"),
            "different",
            "counter/src/App.tsx",
        ));
    }
}
