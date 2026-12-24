use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tauri::http::{header, Request, Response, StatusCode};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{oneshot, Mutex};
use tracing::{debug, info, warn};

use crate::api::ai::agent_driver::approval::{
    AgentInteractionReply, AgentQuestionReply, AgentReplyTarget, AgentRequestScope,
};

use super::preview_resources::{
    prepare_preview_code_event, prepare_preview_file_event, PreviewExternalResourcesPayload,
    PreviewResourceState,
};

type AskUserQuestionDecision = Result<HashMap<String, String>, String>;
type PreviewCodeDecision = Result<PreviewCodeResponse, String>;
pub const PREVIEW_FILE_RELAY_SCHEME: &str = "aipp-preview";
const PREVIEW_FILE_RELAY_TTL_SECS: u64 = 10 * 60;
const PREVIEW_FILE_RELAY_MAX_BYTES: u64 = 20 * 1024 * 1024;
const PREVIEW_CODE_RENDER_ERROR_GRACE_MS: u64 = 1_500;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskUserQuestionOption {
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskUserQuestionItem {
    pub question: String,
    pub header: String,
    pub options: Vec<AskUserQuestionOption>,
    #[serde(default, rename = "multiSelect", alias = "multi_select")]
    pub multi_select: bool,
    #[serde(default, rename = "isSecret", alias = "is_secret")]
    pub is_secret: bool,
    #[serde(default, rename = "isOther", skip_serializing_if = "Option::is_none", skip_deserializing)]
    pub allow_other: Option<bool>,
    #[serde(default, rename = "answerKey", skip_serializing_if = "Option::is_none", skip_deserializing)]
    pub answer_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskUserQuestionMetadata {
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskUserQuestionRequest {
    pub questions: Vec<AskUserQuestionItem>,
    #[serde(default)]
    pub answers: Option<HashMap<String, String>>,
    #[serde(default)]
    pub metadata: Option<AskUserQuestionMetadata>,
}

impl AskUserQuestionRequest {
    pub fn validate(&self) -> Result<(), String> {
        if self.questions.is_empty() || self.questions.len() > 4 {
            return Err("AskUserQuestion requires 1-4 questions".to_string());
        }

        for (index, question) in self.questions.iter().enumerate() {
            if question.question.trim().is_empty() {
                return Err(format!("Question #{} cannot be empty", index + 1));
            }
            if question.header.trim().is_empty() {
                return Err(format!("Question #{} header cannot be empty", index + 1));
            }
            if !question.options.is_empty()
                && (question.options.len() < 2 || question.options.len() > 4)
            {
                return Err(format!(
                    "Question #{} must provide no options or 2-4 options",
                    index + 1
                ));
            }

            let mut seen_labels = HashSet::new();
            for option in &question.options {
                if option.label.trim().is_empty() {
                    return Err(format!("Question #{} option label cannot be empty", index + 1));
                }
                if option.description.trim().is_empty() {
                    return Err(format!(
                        "Question #{} option description cannot be empty",
                        index + 1
                    ));
                }
                let normalized = option.label.trim().to_lowercase();
                if !seen_labels.insert(normalized) {
                    return Err(format!("Question #{} option labels must be unique", index + 1));
                }
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskUserQuestionRequestEvent {
    #[serde(default)]
    pub message_id: Option<i64>,
    #[serde(default)]
    pub call_id: Option<i64>,
    pub request_id: String,
    pub conversation_id: Option<i64>,
    pub questions: Vec<AskUserQuestionItem>,
    #[serde(default)]
    pub metadata: Option<AskUserQuestionMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewFileItem {
    pub title: String,
    /// Original local file for the desktop reveal action, independent of the rendered URL.
    #[serde(rename = "localPath", skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub local_path: Option<PathBuf>,
    #[serde(rename = "type")]
    pub file_type: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewFileMetadata {
    pub origin: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewCodeMetadata {
    pub origin: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewCodeRequest {
    pub title: String,
    pub renderer: String,
    pub code: String,
    #[serde(default, rename = "loadingMessages", alias = "loading_messages")]
    pub loading_messages: Vec<String>,
    #[serde(default, rename = "interactionMode", alias = "interaction_mode")]
    pub interaction_mode: Option<String>,
    #[serde(default)]
    pub metadata: Option<PreviewCodeMetadata>,
}

impl PreviewCodeRequest {
    pub fn validate(&self) -> Result<(), String> {
        if self.renderer.trim() != "html" {
            return Err(format!(
                "Unsupported preview_code renderer '{}'; only 'html' is currently supported",
                self.renderer
            ));
        }
        if self.code.trim().is_empty() {
            return Err("PreviewCode code cannot be empty".to_string());
        }
        if self.loading_messages.len() > 8 {
            return Err("PreviewCode loading_messages cannot exceed 8 items".to_string());
        }
        if self.loading_messages.iter().any(|message| message.trim().is_empty()) {
            return Err("PreviewCode loading_messages cannot contain empty items".to_string());
        }
        match self.interaction_mode() {
            "none" | "submit_once" => Ok(()),
            other => Err(format!("Unsupported preview_code interaction_mode '{}'", other)),
        }
    }

    pub fn interaction_mode(&self) -> &str {
        self.interaction_mode
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("none")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewFileRequest {
    pub files: Vec<PreviewFileItem>,
    #[serde(default, rename = "viewMode", alias = "view_mode")]
    pub view_mode: Option<String>,
    #[serde(default)]
    pub metadata: Option<PreviewFileMetadata>,
}

impl PreviewFileRequest {
    pub fn validate(&self) -> Result<(), String> {
        if self.files.is_empty() || self.files.len() > 10 {
            return Err("PreviewFile requires 1-10 files".to_string());
        }

        for (index, file) in self.files.iter().enumerate() {
            if file.title.trim().is_empty() {
                return Err(format!("File #{} title cannot be empty", index + 1));
            }

            let file_type = file.file_type.as_str();
            let supported = matches!(
                file_type,
                "markdown" | "text" | "image" | "pdf" | "html" | "docx" | "xlsx" | "pptx"
            );
            if !supported {
                return Err(format!(
                    "Unsupported file type '{}' for file '{}'",
                    file.file_type, file.title
                ));
            }
            // Office 预览只读取本机文件，不接受内联内容
            if matches!(file_type, "docx" | "xlsx" | "pptx")
                && file.url.as_deref().map(str::trim).unwrap_or_default().is_empty()
            {
                return Err(format!(
                    "File '{}' of type '{}' requires `url` set to a local file path",
                    file.title, file.file_type
                ));
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewFileRequestEvent {
    #[serde(default)]
    pub message_id: Option<i64>,
    #[serde(default)]
    pub call_id: Option<i64>,
    pub request_id: String,
    pub conversation_id: Option<i64>,
    pub files: Vec<PreviewFileItem>,
    #[serde(rename = "viewMode")]
    pub view_mode: String,
    #[serde(default)]
    pub metadata: Option<PreviewFileMetadata>,
    #[serde(default, rename = "externalResources", skip_serializing_if = "Option::is_none")]
    pub external_resources: Option<PreviewExternalResourcesPayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewCodeRequestEvent {
    pub request_id: String,
    pub conversation_id: Option<i64>,
    pub title: String,
    pub renderer: String,
    pub code: String,
    #[serde(default, rename = "loadingMessages", alias = "loading_messages")]
    pub loading_messages: Vec<String>,
    #[serde(rename = "interactionMode")]
    pub interaction_mode: String,
    #[serde(default)]
    pub metadata: Option<PreviewCodeMetadata>,
    #[serde(default, rename = "externalResources", skip_serializing_if = "Option::is_none")]
    pub external_resources: Option<PreviewExternalResourcesPayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewCodeResponse {
    pub status: String,
    pub request_id: String,
    #[serde(default)]
    pub payload: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
struct PreviewFileRelayEntry {
    file_path: PathBuf,
    file_type: String,
    content_type: Option<String>,
    expires_at: Instant,
    conversation_id: Option<i64>,
}

#[derive(Clone)]
pub struct PreviewFileRelayState {
    entries: Arc<StdMutex<HashMap<String, PreviewFileRelayEntry>>>,
}

impl PreviewFileRelayState {
    pub fn new() -> Self {
        Self { entries: Arc::new(StdMutex::new(HashMap::new())) }
    }

    fn prune_expired_locked(entries: &mut HashMap<String, PreviewFileRelayEntry>) {
        let now = Instant::now();
        entries.retain(|_, entry| entry.expires_at > now);
    }

    pub(crate) fn register_local_file(
        &self,
        file_path: PathBuf,
        file_type: String,
        conversation_id: Option<i64>,
    ) -> Result<String, String> {
        let token = uuid::Uuid::new_v4().to_string();
        let mut entries =
            self.entries.lock().map_err(|_| "Preview relay state poisoned".to_string())?;
        Self::prune_expired_locked(&mut entries);
        entries.insert(
            token.clone(),
            PreviewFileRelayEntry {
                file_path,
                file_type,
                content_type: None,
                expires_at: Instant::now() + Duration::from_secs(PREVIEW_FILE_RELAY_TTL_SECS),
                conversation_id,
            },
        );
        Ok(token)
    }

    pub fn register_preview_resource(
        &self,
        token: String,
        file_path: PathBuf,
        content_type: String,
        conversation_id: Option<i64>,
    ) -> Result<(), String> {
        let mut entries =
            self.entries.lock().map_err(|_| "Preview relay state poisoned".to_string())?;
        Self::prune_expired_locked(&mut entries);
        entries.insert(
            token,
            PreviewFileRelayEntry {
                file_path,
                file_type: "resource".to_string(),
                content_type: Some(content_type),
                expires_at: Instant::now() + Duration::from_secs(PREVIEW_FILE_RELAY_TTL_SECS),
                conversation_id,
            },
        );
        Ok(())
    }

    fn get_entry(&self, token: &str) -> Result<Option<PreviewFileRelayEntry>, String> {
        let mut entries =
            self.entries.lock().map_err(|_| "Preview relay state poisoned".to_string())?;
        Self::prune_expired_locked(&mut entries);
        Ok(entries.get(token).cloned())
    }

    pub(crate) fn get_authorized_file_path(
        &self,
        token: &str,
    ) -> Result<Option<(PathBuf, String)>, String> {
        Ok(self
            .get_entry(token)?
            .map(|entry| (entry.file_path, entry.file_type)))
    }
}

impl Default for PreviewFileRelayState {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn is_allowed_preview_relay_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    let host = url.host_str().map(|host| host.to_ascii_lowercase());
    matches!(
        (url.scheme(), host.as_deref()),
        ("http" | "https", Some("localhost" | "127.0.0.1" | "::1" | "tauri.localhost"))
            | ("tauri" | "app", Some("localhost"))
    )
}

fn apply_preview_relay_cors_headers(
    request: &Request<Vec<u8>>,
    builder: tauri::http::response::Builder,
) -> tauri::http::response::Builder {
    let Some(origin) = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| is_allowed_preview_relay_origin(value))
    else {
        return builder;
    };

    builder
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin)
        .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, OPTIONS")
        .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "*")
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "Content-Type, Cache-Control")
        .header(header::VARY, "Origin")
}

fn build_relay_error_response(
    request: &Request<Vec<u8>>,
    status: StatusCode,
    message: &str,
) -> Response<Vec<u8>> {
    apply_preview_relay_cors_headers(
        request,
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store"),
    )
    .body(message.as_bytes().to_vec())
    .unwrap_or_else(|_| Response::new(message.as_bytes().to_vec()))
}

fn detect_relay_content_type(file_type: &str, file_path: &Path) -> String {
    match file_type {
        "html" => "text/html; charset=utf-8".to_string(),
        "pdf" => "application/pdf".to_string(),
        "markdown" => "text/markdown; charset=utf-8".to_string(),
        "text" => {
            let guessed = mime_guess::from_path(file_path).first_or_octet_stream();
            format!("{}; charset=utf-8", guessed.essence_str())
        }
        "image" => {
            let guessed = mime_guess::from_path(file_path).first_or_octet_stream();
            if guessed.type_().as_str() == "image" {
                guessed.essence_str().to_string()
            } else {
                "application/octet-stream".to_string()
            }
        }
        _ => mime_guess::from_path(file_path).first_or_octet_stream().essence_str().to_string(),
    }
}

fn strip_url_query_and_fragment(raw: &str) -> &str {
    raw.split(['?', '#']).next().unwrap_or(raw)
}

fn normalize_local_path_string(mut raw_path: String) -> String {
    #[cfg(windows)]
    {
        raw_path = raw_path.replace('/', "\\");
        if raw_path.starts_with('\\') && raw_path.as_bytes().get(2) == Some(&b':') {
            raw_path = raw_path[1..].to_string();
        }
    }
    raw_path
}

pub(super) fn resolve_local_file_path(raw_url: &str) -> Option<PathBuf> {
    let trimmed = raw_url.trim().trim_matches(|c| matches!(c, '"' | '\''));
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.starts_with("data:")
        || trimmed.starts_with("asset:")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with(&format!("{}://", PREVIEW_FILE_RELAY_SCHEME))
    {
        return None;
    }

    let decoded_direct_path =
        normalize_local_path_string(urlencoding::decode(trimmed).ok()?.into_owned());
    let candidate = PathBuf::from(&decoded_direct_path);
    if candidate.is_absolute() {
        return Some(candidate);
    }

    let sanitized = strip_url_query_and_fragment(trimmed);
    if sanitized.is_empty() {
        return None;
    }

    if let Ok(parsed_url) = reqwest::Url::parse(sanitized) {
        if parsed_url.scheme() == "file" {
            if parsed_url.host_str().is_some_and(|host| !host.is_empty() && host != "localhost") {
                return None;
            }
        } else if parsed_url.host_str() != Some("file") {
            return None;
        }

        let decoded_url_path =
            normalize_local_path_string(urlencoding::decode(parsed_url.path()).ok()?.into_owned());
        let candidate = PathBuf::from(decoded_url_path);
        if candidate.is_absolute() {
            return Some(candidate);
        }
    }

    None
}

fn inline_text_file_content(file: &mut PreviewFileItem, local_path: &Path) -> Result<(), String> {
    let metadata = std::fs::metadata(local_path)
        .map_err(|e| format!("Failed to read metadata for '{}': {}", local_path.display(), e))?;
    if !metadata.is_file() {
        return Err(format!("链接目标不是普通文件：{}", local_path.display()));
    }
    if metadata.len() > PREVIEW_FILE_RELAY_MAX_BYTES {
        return Err(format!(
            "Local preview file is too large ({} bytes): {}",
            metadata.len(),
            local_path.display()
        ));
    }
    let content = std::fs::read_to_string(local_path).map_err(|e| {
        format!("Failed to read text preview file '{}': {}", local_path.display(), e)
    })?;
    file.content = Some(content);
    file.local_path = Some(local_path.to_owned());
    file.url = None;
    Ok(())
}

/// 桌面用户点击 Markdown 或源码链接后，复用 preview_file 的文本预览和外部资源授权流程。
#[cfg(desktop)]
#[derive(Serialize)]
pub struct ChatTextFilePreview {
    #[serde(flatten)]
    preview: PreviewFileRequestEvent,
    source: Option<String>,
}

#[cfg(desktop)]
#[tauri::command]
pub async fn prepare_chat_text_file_preview(
    app_handle: AppHandle,
    path: String,
    language: String,
    conversation_id: Option<i64>,
) -> Result<ChatTextFilePreview, String> {
    let app = app_handle.clone();
    let (file, source) = tokio::task::spawn_blocking(move || {
        let target = crate::api::agent_workspace_api::resolve_chat_file_link(&app, &path, conversation_id)?;
        let title = Path::new(&path).file_name().and_then(|name| name.to_str())
            .ok_or_else(|| format!("无法识别文件名：{path}"))?;
        let mut file = PreviewFileItem {
            title: title.to_owned(),
            local_path: None,
            file_type: match language.as_str() { "markdown" => "markdown", "html" | "svg" => "html", _ => "text" }.into(),
            language: Some(language),
            content: None, url: None, description: None,
        };
        inline_text_file_content(&mut file, &target)?;
        let content = file.content.as_deref().unwrap_or("");
        let source = if file.file_type == "html" { Some(content.to_owned()) } else { None };
        if (source.is_some() || file.file_type == "markdown") && !content.trim().is_empty() {
            file.url = Some(reqwest::Url::from_file_path(&target).map_err(|_| format!("无法解析文件位置：{path}"))?.to_string());
        }
        if file.language.as_deref() == Some("xml") {
            file.language = Some(crate::artifacts::preview_router::resolve_preview_language("xml",content).to_owned());
        }
        Ok::<_, String>((file,source))
    }).await.map_err(|e| format!("读取聊天文件链接时线程异常退出：{e}"))??;
    let request = PreviewFileRequest { files: vec![file], view_mode: None, metadata: None };
    let preview = prepare_preview_file_request_for_ui(app_handle, conversation_id, request).await?;
    Ok(ChatTextFilePreview { preview, source })
}

pub(crate) fn inline_local_text_preview_files(files: &mut [PreviewFileItem]) -> Result<(), String> {
    for file in files.iter_mut() {
        if !matches!(file.file_type.as_str(), "markdown" | "text") {
            continue;
        }
        if file.content.as_ref().is_some_and(|content| !content.trim().is_empty()) {
            continue;
        }

        let Some(raw_url) = file.url.clone() else {
            continue;
        };
        let Some(local_path) = resolve_local_file_path(&raw_url) else {
            continue;
        };

        if !local_path.exists() {
            return Err(format!("Local preview file not found: {}", local_path.display()));
        }
        if local_path.is_dir() {
            return Err(format!("Preview path is a directory: {}", local_path.display()));
        }

        inline_text_file_content(file, &local_path)?;
        debug!(
            path = %local_path.display(),
            file_type = %file.file_type,
            "Inlined local preview text file"
        );
    }

    Ok(())
}

fn rewrite_local_preview_urls(
    app_handle: &AppHandle,
    conversation_id: Option<i64>,
    files: &mut [PreviewFileItem],
) -> Result<(), String> {
    inline_local_text_preview_files(files)?;

    let mut relay_state: Option<tauri::State<'_, PreviewFileRelayState>> = None;

    for file in files.iter_mut() {
        let Some(raw_url) = file.url.clone() else {
            continue;
        };
        let Some(local_path) = resolve_local_file_path(&raw_url) else {
            continue;
        };
        if file.content.as_ref().is_some_and(|content| !content.trim().is_empty()) {
            if local_path.is_file() {
                file.local_path = Some(local_path);
            }
            continue;
        }

        if !local_path.exists() {
            return Err(format!("Local preview file not found: {}", local_path.display()));
        }
        if local_path.is_dir() {
            return Err(format!("Preview path is a directory: {}", local_path.display()));
        }

        match file.file_type.as_str() {
            "image" | "pdf" | "html" | "docx" | "xlsx" | "pptx" => {
                let max_bytes = if matches!(file.file_type.as_str(), "docx" | "xlsx" | "pptx") {
                    crate::api::office_api::DESKTOP_MAX_OFFICE_BYTES
                } else {
                    PREVIEW_FILE_RELAY_MAX_BYTES
                };
                let metadata = std::fs::metadata(&local_path).map_err(|e| {
                    format!("Failed to read metadata for '{}': {}", local_path.display(), e)
                })?;
                if metadata.len() > max_bytes {
                    return Err(format!(
                        "Local preview file is too large ({} bytes): {}",
                        metadata.len(),
                        local_path.display()
                    ));
                }
                let relay_state = relay_state.get_or_insert(
                    app_handle
                        .try_state::<PreviewFileRelayState>()
                        .ok_or_else(|| "PreviewFileRelayState not found".to_string())?,
                );
                let token = relay_state.register_local_file(
                    local_path.clone(),
                    file.file_type.clone(),
                    conversation_id,
                )?;
                file.url = Some(format!("{}://localhost/{}", PREVIEW_FILE_RELAY_SCHEME, token));
                file.local_path = Some(local_path.clone());
                debug!(
                    path = %local_path.display(),
                    file_type = %file.file_type,
                    relay_token = %token,
                    "Rewrote local preview URL to relay"
                );
            }
            _ => {}
        }
    }

    Ok(())
}

pub fn handle_preview_file_relay_request<R: tauri::Runtime>(
    ctx: tauri::UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    if request.method() == tauri::http::Method::OPTIONS {
        return apply_preview_relay_cors_headers(
            &request,
            Response::builder()
                .status(StatusCode::NO_CONTENT)
                .header(header::CACHE_CONTROL, "no-store"),
        )
        .body(Vec::new())
        .unwrap_or_else(|_| Response::new(Vec::new()));
    }

    let token =
        request.uri().path().trim_start_matches('/').split('/').next().unwrap_or_default().trim();
    if token.is_empty() {
        return build_relay_error_response(&request, StatusCode::BAD_REQUEST, "Missing preview relay token");
    }

    let Some(relay_state) = ctx.app_handle().try_state::<PreviewFileRelayState>() else {
        return build_relay_error_response(
            &request,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Preview relay state unavailable",
        );
    };

    let entry = match relay_state.get_entry(token) {
        Ok(Some(entry)) => entry,
        Ok(None) => {
            return build_relay_error_response(
                &request,
                StatusCode::NOT_FOUND,
                "Preview relay token not found or expired",
            )
        }
        Err(e) => return build_relay_error_response(&request, StatusCode::INTERNAL_SERVER_ERROR, &e),
    };

    let bytes = match std::fs::read(&entry.file_path) {
        Ok(bytes) => bytes,
        Err(e) => {
            return build_relay_error_response(
                &request,
                StatusCode::NOT_FOUND,
                &format!("Failed to read preview file '{}': {}", entry.file_path.display(), e),
            )
        }
    };

    let content_type = entry
        .content_type
        .clone()
        .unwrap_or_else(|| detect_relay_content_type(&entry.file_type, &entry.file_path));
    debug!(
        token = %token,
        path = %entry.file_path.display(),
        file_type = %entry.file_type,
        conversation_id = ?entry.conversation_id,
        webview_label = %ctx.webview_label(),
        "Serving preview relay file"
    );

    apply_preview_relay_cors_headers(
        &request,
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::CACHE_CONTROL, "no-store"),
    )
        .body(bytes)
        .unwrap_or_else(|_| {
            build_relay_error_response(
                &request,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to build relay response",
            )
        })
}

struct PendingAskUserRequest {
    registered_at: std::time::Instant,
    sender: oneshot::Sender<AskUserQuestionDecision>,
    event: AskUserQuestionRequestEvent,
    scope: AgentRequestScope,
}

#[derive(Clone)]
pub struct InteractionState {
    pending_ask_user: Arc<Mutex<HashMap<String, PendingAskUserRequest>>>,
    pending_preview_code: Arc<Mutex<HashMap<String, oneshot::Sender<PreviewCodeDecision>>>>,
    pending_preview_code_events: Arc<Mutex<HashMap<String, PreviewCodeRequestEvent>>>,
}

#[derive(Clone)]
enum InteractionCleanupKind {
    AskUser(AppHandle, Option<i64>),
    PreviewCode,
}

struct PendingInteractionCleanup {
    interaction_state: InteractionState,
    request_id: Option<String>,
    kind: InteractionCleanupKind,
}

impl PendingInteractionCleanup {
    fn new(
        interaction_state: &InteractionState,
        request_id: String,
        kind: InteractionCleanupKind,
    ) -> Self {
        Self { interaction_state: interaction_state.clone(), request_id: Some(request_id), kind }
    }

    fn disarm(&mut self) {
        if let (InteractionCleanupKind::AskUser(app, conversation_id), Some(id)) = (&self.kind, &self.request_id) {
            let _ = app.emit("ask-user-question-resolved", (conversation_id, id));
        }
        self.request_id = None;
    }
}

impl Drop for PendingInteractionCleanup {
    fn drop(&mut self) {
        let Some(request_id) = self.request_id.take() else {
            return;
        };
        let interaction_state = self.interaction_state.clone();
        let kind = self.kind.clone();
        tauri::async_runtime::spawn(async move {
            match kind {
                InteractionCleanupKind::AskUser(app, conversation_id) => {
                    interaction_state.remove_ask_user_request(&request_id).await;
                    let _ = app.emit("ask-user-question-resolved", (conversation_id, &request_id));
                }
                InteractionCleanupKind::PreviewCode => {
                    interaction_state.remove_preview_code_request(&request_id).await;
                }
            }
        });
    }
}

impl InteractionState {
    pub fn new() -> Self {
        Self {
            pending_ask_user: Arc::new(Mutex::new(HashMap::new())),
            pending_preview_code: Arc::new(Mutex::new(HashMap::new())),
            pending_preview_code_events: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn store_ask_user_request(
        &self,
        event: AskUserQuestionRequestEvent,
        sender: oneshot::Sender<AskUserQuestionDecision>,
    ) {
        let scope = AgentRequestScope::application(event.conversation_id);
        if let Err(error) = self.store_ask_user_request_scoped(event, sender, scope).await {
            warn!(error = %error, "Rejected duplicate AskUserQuestion registration");
        }
    }

    pub async fn store_ask_user_request_scoped(
        &self,
        event: AskUserQuestionRequestEvent,
        sender: oneshot::Sender<AskUserQuestionDecision>,
        scope: AgentRequestScope,
    ) -> Result<(), String> {
        scope.validate_conversation(event.conversation_id)?;
        let mut pending = self.pending_ask_user.lock().await;
        if pending.contains_key(&event.request_id) {
            return Err(format!("AskUserQuestion request '{}' is already pending", event.request_id));
        }
        pending.insert(event.request_id.clone(), PendingAskUserRequest { sender, event, scope, registered_at: std::time::Instant::now() });
        Ok(())
    }

    pub async fn ask_user_request_scope(&self, request_id: &str) -> Option<AgentRequestScope> {
        self.pending_ask_user.lock().await.get(request_id).map(|request| request.scope.clone())
    }

    pub async fn get_ask_user_request(
        &self,
        request_id: &str,
    ) -> Option<AskUserQuestionRequestEvent> {
        self.pending_ask_user.lock().await.get(request_id).map(|request| request.event.clone())
    }

    pub async fn remove_ask_user_request(&self, request_id: &str) {
        self.pending_ask_user.lock().await.remove(request_id);
    }

    pub async fn list_requests_for_conversation(
        &self,
        conversation_id: i64,
    ) -> Vec<AskUserQuestionRequestEvent> {
        let pending = self.pending_ask_user.lock().await;
        let mut requests: Vec<_> = pending.values()
            .filter(|request| request.event.conversation_id == Some(conversation_id))
            .collect();
        requests.sort_by_key(|request| (request.registered_at, &request.event.request_id));
        requests.into_iter().map(|request| request.event.clone()).collect()
    }

    pub async fn resolve_ask_user_request(
        &self,
        request_id: &str,
        decision: AskUserQuestionDecision,
    ) -> bool {
        let Some(scope) = self.ask_user_request_scope(request_id).await else { return false; };
        self.resolve_ask_user_request_scoped(request_id, &scope, decision).await
            .ok().flatten().is_some_and(|resolution| resolution.delivered)
    }

    pub async fn resolve_ask_user_request_scoped(
        &self,
        request_id: &str,
        scope: &AgentRequestScope,
        decision: AskUserQuestionDecision,
    ) -> Result<Option<crate::api::ai::acp::AcpPermissionResolution>, String> {
        let mut pending = self.pending_ask_user.lock().await;
        let Some(request) = pending.get(request_id) else { return Ok(None); };
        scope.validate(&request.scope, request_id)?;
        if decision.as_ref().is_ok_and(|answers| answers.is_empty()) {
            return Err("Answers cannot be empty".into());
        }
        Ok(pending.remove(request_id).map(|request| crate::api::ai::acp::AcpPermissionResolution {
            conversation_id: request.event.conversation_id,
            delivered: request.sender.send(decision).is_ok(),
        }))
    }

    pub async fn cancel_requests_for_scope(
        &self,
        scope: &AgentRequestScope,
    ) -> Vec<(String, crate::api::ai::acp::AcpPermissionResolution)> {
        let mut pending = self.pending_ask_user.lock().await;
        let ids: Vec<_> = pending.iter().filter_map(|(id, request)| {
            (request.scope == *scope).then_some(id.clone())
        }).collect();
        ids.into_iter().filter_map(|id| pending.remove(&id).map(|request| {
            (id, crate::api::ai::acp::AcpPermissionResolution {
                conversation_id: request.event.conversation_id,
                delivered: request.sender.send(Err("User cancelled AskUserQuestion".into())).is_ok(),
            })
        })).collect()
    }

    pub async fn store_preview_code_request(
        &self,
        event: PreviewCodeRequestEvent,
        sender: oneshot::Sender<PreviewCodeDecision>,
    ) {
        let request_id = event.request_id.clone();
        let mut pending = self.pending_preview_code.lock().await;
        pending.insert(request_id, sender);
        drop(pending);

        let mut pending_events = self.pending_preview_code_events.lock().await;
        pending_events.insert(event.request_id.clone(), event);
    }

    pub async fn remove_preview_code_request(&self, request_id: &str) {
        let mut pending = self.pending_preview_code.lock().await;
        pending.remove(request_id);
        drop(pending);

        let mut pending_events = self.pending_preview_code_events.lock().await;
        pending_events.remove(request_id);
    }

    pub async fn list_preview_code_requests_for_conversation(
        &self,
        conversation_id: i64,
    ) -> Vec<PreviewCodeRequestEvent> {
        let pending_events = self.pending_preview_code_events.lock().await;
        pending_events
            .values()
            .filter(|event| event.conversation_id == Some(conversation_id))
            .cloned()
            .collect()
    }

    pub async fn resolve_preview_code_request(
        &self,
        request_id: &str,
        decision: PreviewCodeDecision,
    ) -> bool {
        let mut pending = self.pending_preview_code.lock().await;
        let sender = pending.remove(request_id);
        drop(pending);

        let mut pending_events = self.pending_preview_code_events.lock().await;
        pending_events.remove(request_id);
        drop(pending_events);

        if let Some(sender) = sender {
            sender.send(decision).is_ok()
        } else {
            false
        }
    }
}

impl Default for InteractionState {
    fn default() -> Self {
        Self::new()
    }
}

pub async fn request_ask_user_question(
    app_handle: &AppHandle,
    interaction_state: &InteractionState,
    conversation_id: Option<i64>,
    request: AskUserQuestionRequest,
) -> Result<HashMap<String, String>, String> {
    request_ask_user_question_scoped(app_handle, interaction_state, conversation_id, request, None).await
}

pub(crate) async fn request_ask_user_question_scoped(
    app_handle: &AppHandle,
    interaction_state: &InteractionState,
    conversation_id: Option<i64>,
    request: AskUserQuestionRequest,
    scope: Option<AgentRequestScope>,
) -> Result<HashMap<String, String>, String> {
    request.validate()?;

    // 后台运行（定时任务、主动整理）用户不在场：智能体自带的提问工具直接拒绝，不挂起等人。
    if let Some(id) = conversation_id {
        if crate::api::ai::agent_driver::unattended::conversation_unattended_kind(app_handle, id).is_some() {
            return Err("用户此刻不在场，无法回答提问。请按任务指令自行判断；需要用户决定的事写进最终回复。".to_string());
        }
    }

    if let Some(id) = conversation_id {
        if let Ok(conn) = crate::db::conversation_db::ConversationDatabase::new(app_handle)
            .and_then(|db| db.get_connection())
        {
            if let Ok(Some(reason)) =
                crate::db::butler_peer::feishu_contact_question_block_reason(&conn, id)
            {
                return Err(reason.to_string());
            }
        }
    }

    let request_id = uuid::Uuid::new_v4().to_string();
    let event = AskUserQuestionRequestEvent {
        message_id: crate::api::butler_peer::TOOL_MESSAGE.try_with(|id| *id).ok().flatten(),
        call_id: crate::mcp::execution_api::INTERACTION_CALL_ID.try_with(|id| *id).ok(),
        request_id: request_id.clone(),
        conversation_id,
        questions: request.questions,
        metadata: request.metadata,
    };

    if let Some(id)=conversation_id {
        let conn=crate::db::conversation_db::ConversationDatabase::new(app_handle).and_then(|db|db.get_connection()).map_err(|e|e.to_string())?;
        let payload = serde_json::to_string(&event).map_err(|e| e.to_string())?;
        crate::db::butler_goal::save_question(&conn,id,&request_id,&payload,event.message_id,chrono::Utc::now().timestamp()).map_err(|e|e.to_string())?;
        if let Some(anchor) = event.message_id.filter(|_| event.call_id.is_none()) {
            if crate::db::butler_interactions::is_group_member(&conn, id).map_err(|e| e.to_string())? {
                crate::db::butler_interactions::save_event(&conn, id, anchor, "question", &request_id, &payload).map_err(|e| e.to_string())?;
            }
        }
    }
    let (tx, rx) = oneshot::channel::<AskUserQuestionDecision>();
    let scope = scope.unwrap_or_else(|| AgentRequestScope::application(conversation_id));
    interaction_state.store_ask_user_request_scoped(event.clone(), tx, scope).await?;
    let mut cleanup_guard = PendingInteractionCleanup::new(
        interaction_state,
        request_id.clone(),
        InteractionCleanupKind::AskUser(app_handle.clone(), conversation_id),
    );

    info!(
        request_id = %request_id,
        conversation_id = ?conversation_id,
        "Requesting AskUserQuestion input from frontend"
    );

    let delivered_to_feishu = if let Some(conversation_id) = conversation_id {
        match crate::feishu::try_deliver_ask_user_question_to_feishu(
            app_handle,
            conversation_id,
            &event,
        )
        .await
        {
            Ok(delivered) => delivered,
            Err(error) => {
                interaction_state.remove_ask_user_request(&request_id).await;
                cleanup_guard.disarm();
                warn!(
                    request_id = %request_id,
                    conversation_id,
                    error = %error,
                    "Failed to deliver AskUserQuestion to Feishu"
                );
                return Err(error);
            }
        }
    } else {
        false
    };

    if let Err(e) = app_handle.emit("ask-user-question-request", &event) {
        if delivered_to_feishu {
            warn!(
                request_id = %request_id,
                error = %e,
                "AskUserQuestion frontend emit failed, but Feishu delivery is active"
            );
        } else {
            interaction_state.remove_ask_user_request(&request_id).await;
            cleanup_guard.disarm();
            warn!(request_id = %request_id, error = %e, "Failed to emit ask-user-question-request");
            return Err("Failed to emit AskUserQuestion event".to_string());
        }
    }

    // Notify Butler main conversation if this is a Butler sub-task
    if let Some(conversation_id) = conversation_id {
        if let Err(error) =
            crate::api::butler_api::emit_butler_task_ask_user_attention(app_handle, conversation_id)
                .await
        {
            warn!(
                conversation_id,
                error = %error,
                "Failed to send Butler attention for ask_user_question"
            );
        }
    }

    let result = match rx.await {
        Ok(result) => result,
        Err(_) => Err("AskUserQuestion request was cancelled".to_string()),
    };
    interaction_state.remove_ask_user_request(&request_id).await;
    cleanup_guard.disarm();
    result
}

pub async fn emit_preview_file_request(
    app_handle: &AppHandle,
    conversation_id: Option<i64>,
    request: PreviewFileRequest,
) -> Result<String, String> {
    // Keep invocation order even if preparing the first file takes longer than the second.
    let occurred_ms = chrono::Utc::now().timestamp_micros() as f64 / 1000.0;
    let mut request = request;
    request.validate()?;
    rewrite_local_preview_urls(app_handle, conversation_id, &mut request.files)?;

    let request_id = uuid::Uuid::new_v4().to_string();
    let resolved_view_mode = match request.view_mode.as_deref() {
        Some("tabs") | Some("list") | Some("grid") => {
            request.view_mode.unwrap_or_else(|| "tabs".to_string())
        }
        _ => "tabs".to_string(),
    };
    let event = PreviewFileRequestEvent {
        message_id: crate::api::butler_peer::TOOL_MESSAGE.try_with(|id| *id).ok().flatten(),
        call_id: crate::mcp::execution_api::INTERACTION_CALL_ID.try_with(|id| *id).ok(),
        request_id: request_id.clone(),
        conversation_id,
        files: request.files,
        view_mode: resolved_view_mode,
        metadata: request.metadata,
        external_resources: None,
    };
    let event = if let Some(resource_state) = app_handle.try_state::<PreviewResourceState>() {
        match prepare_preview_file_event(
            app_handle,
            resource_state.inner(),
            event,
        )
        .await
        {
            Ok(event) => event,
            Err(error) => {
                warn!(
                    request_id = %request_id,
                    error = %error,
                    "Failed to prepare preview_file external resources"
                );
                return Err(error);
            }
        }
    } else {
        event
    };

    if let (Some(cid), Some(anchor), Ok(raw)) = (conversation_id, event.message_id, crate::db::butler_interactions::PREVIEW_ARGUMENTS.try_with(Clone::clone)) {
        let conn = crate::db::conversation_db::ConversationDatabase::new(app_handle).and_then(|db| db.get_connection()).map_err(|e| e.to_string())?;
        if crate::db::butler_goal::is_butler(&conn,cid).map_err(|e| e.to_string())?
            || crate::db::butler_interactions::is_group_member(&conn, cid).map_err(|e| e.to_string())? {
            crate::db::butler_interactions::save_preview(&conn,cid,anchor,&request_id,occurred_ms,&raw).map_err(|e| e.to_string())?;
        }
    }
    if let Err(e) = app_handle.emit("preview-file-request", &event) {
        warn!(request_id = %request_id, error = %e, "Failed to emit preview-file-request");
        return Err("Failed to emit PreviewFile event".to_string());
    }

    Ok(request_id)
}

pub async fn request_preview_code(
    app_handle: &AppHandle,
    interaction_state: &InteractionState,
    conversation_id: Option<i64>,
    request: PreviewCodeRequest,
) -> Result<PreviewCodeResponse, String> {
    request.validate()?;

    let request_id = uuid::Uuid::new_v4().to_string();
    let interaction_mode = request.interaction_mode().to_string();
    let event = PreviewCodeRequestEvent {
        request_id: request_id.clone(),
        conversation_id,
        title: request.title,
        renderer: request.renderer,
        code: request.code,
        loading_messages: request.loading_messages,
        interaction_mode,
        metadata: request.metadata,
        external_resources: None,
    };
    let event = if let Some(resource_state) = app_handle.try_state::<PreviewResourceState>() {
        prepare_preview_code_event(app_handle, resource_state.inner(), event).await?
    } else {
        event
    };

    // Native agent tools have no MCP call row or marker from which to restore the card.
    let anchor = crate::api::butler_peer::TOOL_MESSAGE.try_with(|id| *id).ok().flatten();
    let mut recorded = None;
    if let (Some(cid), Some(anchor), Ok(raw)) = (conversation_id, anchor, crate::db::butler_interactions::PREVIEW_ARGUMENTS.try_with(Clone::clone)) {
        let conn = crate::db::conversation_db::ConversationDatabase::new(app_handle).and_then(|db| db.get_connection()).map_err(|e| e.to_string())?;
        if crate::mcp::execution_api::INTERACTION_CALL_ID.try_with(|_| ()).is_err()
            && (crate::db::butler_goal::is_butler(&conn, cid).map_err(|e| e.to_string())?
                || crate::db::butler_interactions::is_group_member(&conn, cid).map_err(|e| e.to_string())?) {
            let payload = serde_json::json!({ "parameters": raw });
            crate::db::butler_interactions::save_event(&conn, cid, anchor, "code", &request_id, &payload.to_string()).map_err(|e| e.to_string())?;
            recorded = Some(cid);
        }
    }

    let result = present_preview_code(app_handle, interaction_state, event).await;
    if let Some(cid) = recorded {
        let conn = crate::db::conversation_db::ConversationDatabase::new(app_handle).and_then(|db| db.get_connection()).map_err(|e| e.to_string())?;
        let status = result.as_ref().map(|r| r.status.as_str()).unwrap_or("failed");
        crate::db::butler_interactions::finish_code(&conn, cid, &request_id, status).map_err(|e| e.to_string())?;
        let _ = app_handle.emit("butler_interactions_changed", cid);
    }
    result
}

async fn present_preview_code(app_handle: &AppHandle, interaction_state: &InteractionState, event: PreviewCodeRequestEvent) -> Result<PreviewCodeResponse, String> {
    let request_id = event.request_id.clone();
    if event.interaction_mode == "none" {
        let (tx, rx) = oneshot::channel::<PreviewCodeDecision>();
        interaction_state.store_preview_code_request(event.clone(), tx).await;
        let mut cleanup_guard = PendingInteractionCleanup::new(
            interaction_state,
            request_id.clone(),
            InteractionCleanupKind::PreviewCode,
        );

        if let Err(e) = app_handle.emit("preview-code-request", &event) {
            interaction_state.remove_preview_code_request(&request_id).await;
            cleanup_guard.disarm();
            warn!(request_id = %request_id, error = %e, "Failed to emit preview-code-request");
            return Err("Failed to emit PreviewCode event".to_string());
        }

        match tokio::time::timeout(
            Duration::from_millis(PREVIEW_CODE_RENDER_ERROR_GRACE_MS),
            rx,
        )
        .await
        {
            Ok(Ok(result)) => {
                interaction_state.remove_preview_code_request(&request_id).await;
                cleanup_guard.disarm();
                return result;
            }
            Ok(Err(_)) => {
                interaction_state.remove_preview_code_request(&request_id).await;
                cleanup_guard.disarm();
                return Err("PreviewCode request was cancelled".to_string());
            }
            Err(_) => {
                interaction_state.remove_preview_code_request(&request_id).await;
                cleanup_guard.disarm();
                return Ok(PreviewCodeResponse {
                    status: "displayed".to_string(),
                    request_id,
                    payload: None,
                });
            }
        }
    }

    let (tx, rx) = oneshot::channel::<PreviewCodeDecision>();
    interaction_state.store_preview_code_request(event.clone(), tx).await;
    let mut cleanup_guard = PendingInteractionCleanup::new(
        interaction_state,
        request_id.clone(),
        InteractionCleanupKind::PreviewCode,
    );

    if let Err(e) = app_handle.emit("preview-code-request", &event) {
        interaction_state.remove_preview_code_request(&request_id).await;
        cleanup_guard.disarm();
        warn!(request_id = %request_id, error = %e, "Failed to emit preview-code-request");
        return Err("Failed to emit PreviewCode event".to_string());
    }

    let result = match rx.await {
        Ok(result) => result,
        Err(_) => Err("PreviewCode request was cancelled".to_string()),
    };
    interaction_state.remove_preview_code_request(&request_id).await;
    cleanup_guard.disarm();
    result
}

#[tauri::command]
pub async fn prepare_preview_file_request_for_ui(
    app_handle: AppHandle,
    conversation_id: Option<i64>,
    request: PreviewFileRequest,
) -> Result<PreviewFileRequestEvent, String> {
    let mut request = request;
    request.validate()?;
    rewrite_local_preview_urls(&app_handle, conversation_id, &mut request.files)?;
    let request_id = uuid::Uuid::new_v4().to_string();
    let resolved_view_mode = match request.view_mode.as_deref() {
        Some("tabs") | Some("list") | Some("grid") => {
            request.view_mode.unwrap_or_else(|| "tabs".to_string())
        }
        _ => "tabs".to_string(),
    };
    let event = PreviewFileRequestEvent {
        message_id: None, call_id: None,
        request_id,
        conversation_id,
        files: request.files,
        view_mode: resolved_view_mode,
        metadata: request.metadata,
        external_resources: None,
    };
    let Some(resource_state) = app_handle.try_state::<PreviewResourceState>() else {
        return Ok(event);
    };
    prepare_preview_file_event(&app_handle, resource_state.inner(), event).await
}

#[tauri::command]
pub async fn list_preview_code_requests_for_conversation(
    app_handle: AppHandle,
    conversation_id: i64,
) -> Result<Vec<PreviewCodeRequestEvent>, String> {
    let state = app_handle
        .try_state::<InteractionState>()
        .ok_or_else(|| "InteractionState not found".to_string())?;
    Ok(state.list_preview_code_requests_for_conversation(conversation_id).await)
}

pub(crate) async fn resolve_ask_user_question_response(
    app_handle: &AppHandle,
    request_id: &str,
    answers: Option<HashMap<String, String>>,
    cancelled: bool,
) -> Result<bool, String> {
    let state = app_handle
        .try_state::<InteractionState>()
        .ok_or_else(|| "InteractionState not found".to_string())?;

    let conn=crate::db::conversation_db::ConversationDatabase::new(app_handle).and_then(|db|db.get_connection()).map_err(|e|e.to_string())?;
    crate::db::butler_goal::validate_question(&conn,request_id,chrono::Utc::now().timestamp()).map_err(|e|e.to_string())?;
    drop(conn);
    let decision = if cancelled {
        AgentQuestionReply::Cancel
    } else {
        AgentQuestionReply::Answer { answers: answers.ok_or("Missing answers")? }
    };
    let scope = state.ask_user_request_scope(request_id).await
        .ok_or("AskUserQuestion request not found or already resolved")?;
    crate::api::operation_api::resolve_agent_interaction_response(
        app_handle,
        AgentReplyTarget { request_id: request_id.to_string(), scope },
        AgentInteractionReply::AskUserQuestion(decision),
    ).await
}

pub(crate) async fn resolve_preview_code_response(
    app_handle: &AppHandle,
    request_id: &str,
    payload: Option<serde_json::Value>,
    dismissed: bool,
) -> Result<bool, String> {
    let state = app_handle
        .try_state::<InteractionState>()
        .ok_or_else(|| "InteractionState not found".to_string())?;

    let decision = if dismissed {
        Ok(PreviewCodeResponse {
            status: "dismissed".to_string(),
            request_id: request_id.to_string(),
            payload: None,
        })
    } else {
        let Some(payload) = payload else {
            return Err("Missing preview_code payload".to_string());
        };
        Ok(PreviewCodeResponse {
            status: "submitted".to_string(),
            request_id: request_id.to_string(),
            payload: Some(payload),
        })
    };

    let resolved = state.resolve_preview_code_request(request_id, decision).await;

    if resolved {
        Ok(true)
    } else {
        Err("PreviewCode request not found or already resolved".to_string())
    }
}

/// 仍停在 pending/executing 的提问调用。调用方须先确认本进程没有等待回答的请求，它们才算已中断；
/// 其他工具的调用结果不明，不能顺手结束。
fn unfinished_ask_user_call_ids(calls: &[crate::db::mcp_db::MCPToolCall]) -> Vec<i64> {
    calls.iter()
        .filter(|call| call.tool_name == "ask_user_question" && matches!(call.status.as_str(), "pending" | "executing"))
        .map(|call| call.id)
        .collect()
}

#[tauri::command]
pub async fn submit_ask_user_question_response(
    app_handle: AppHandle,
    request_id: String,
    answers: Option<HashMap<String, String>>,
    cancelled: Option<bool>,
) -> Result<bool, String> {
    if app_handle.state::<InteractionState>().get_ask_user_request(&request_id).await.is_none() {
        let mut conn=crate::db::conversation_db::ConversationDatabase::new(&app_handle).and_then(|db|db.get_connection()).map_err(|e|e.to_string())?;
        let id=crate::db::butler_goal::validate_question(&conn,&request_id,chrono::Utc::now().timestamp()).map_err(|e|e.to_string())?.ok_or("问题已失效")?;
        if app_handle.state::<crate::state::activity_state::ConversationActivityManager>().get_runtime_state(id).await.is_running {
            return Err("当前会话仍在运行，请稍后再回答恢复的问题".into());
        }
        // A crashed external operation has an unknown outcome. Never resume it automatically.
        let calls=crate::db::mcp_db::MCPDatabase::new(&app_handle).and_then(|db|db.get_mcp_tool_calls_by_conversation(id)).map_err(|e|e.to_string())?;
        if !cancelled.unwrap_or(false) && calls.iter().any(|call|call.tool_name != "ask_user_question" && matches!(call.status.as_str(),"pending"|"executing")) {
            return Err("原执行还有结果不明的工具操作，请先核对操作结果，再重新提出要求；未自动续接".into());
        }
        // 等待回答的进程已经不在（如应用重启），原提问调用永远不会自己结束：它会挡住下面的续接派发
        // （has_active_mcp_calls 看数据库状态），界面也会把它当成仍在等待的问卷再弹一次。先以具体原因结束它。
        if app_handle.state::<InteractionState>().list_requests_for_conversation(id).await.is_empty() {
            let reason=format!("原提问的执行已中断（应用重启或进程退出），这次调用没有收到回答；用户在恢复的问题里作答后，答案会作为新消息送回（问题编号 {request_id}）");
            for call_id in unfinished_ask_user_call_ids(&calls) {
                crate::mcp::execution_api::fail_unfinished_tool_call(&app_handle,call_id,&reason).await
                    .map_err(|e|format!("结束已中断的提问调用失败（会话 {id}，调用 {call_id}）：{e}"))?;
            }
        }
        crate::db::butler_goal::recover_answer(&mut conn,&request_id,&answers.clone().unwrap_or_default(),cancelled.unwrap_or(false),chrono::Utc::now().timestamp()).map_err(|e|e.to_string())?;
        drop(conn);
        let _ = app_handle.emit("butler_interactions_changed", id);
        if !cancelled.unwrap_or(false) {
            let window=crate::api::butler_api::resolve_or_create_butler_execution_window(&app_handle)?;
            crate::api::ai_api::try_dispatch_queued_message_after_completion(&app_handle,&window,id).await;
        }
        return Ok(true);
    }
    resolve_ask_user_question_response(
        &app_handle,
        &request_id,
        answers,
        cancelled.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn submit_preview_code_response(
    app_handle: AppHandle,
    request_id: String,
    payload: Option<serde_json::Value>,
    dismissed: Option<bool>,
) -> Result<bool, String> {
    resolve_preview_code_response(&app_handle, &request_id, payload, dismissed.unwrap_or(false))
        .await
}

#[cfg(test)]
mod tests {
    use super::{
        inline_local_text_preview_files, inline_text_file_content, is_allowed_preview_relay_origin,
        resolve_local_file_path, unfinished_ask_user_call_ids, PreviewCodeRequest, PreviewFileItem,
        PreviewFileRequest,
    };
    use std::fs;
    use std::path::PathBuf;

    fn tool_call(id: i64, tool_name: &str, status: &str) -> crate::db::mcp_db::MCPToolCall {
        crate::db::mcp_db::MCPToolCall {
            id, conversation_id: 1, message_id: Some(10), subtask_id: None, server_id: 1,
            server_name: "UI交互工具".into(), tool_name: tool_name.into(), parameters: "{}".into(),
            status: status.into(), result: None, error: None, created_time: String::new(),
            started_time: None, finished_time: None, llm_call_id: None, assistant_message_id: None,
        }
    }

    #[test]
    fn test_unfinished_ask_user_call_ids_only_selects_waiting_questions() {
        let calls = vec![
            tool_call(1, "ask_user_question", "executing"),
            tool_call(2, "ask_user_question", "pending"),
            tool_call(3, "ask_user_question", "success"),
            tool_call(4, "ask_user_question", "failed"),
            // 其他工具结果不明，不能被当成已中断的提问结束掉
            tool_call(5, "run_command", "executing"),
        ];
        assert_eq!(unfinished_ask_user_call_ids(&calls), vec![1, 2]);
    }

    #[test]
    fn preview_code_request_accepts_html_submit_once() {
        let request = PreviewCodeRequest {
            title: "compound_interest".to_string(),
            renderer: "html".to_string(),
            code: "<div>Hello</div>".to_string(),
            loading_messages: vec!["正在生成交互面板".to_string()],
            interaction_mode: Some("submit_once".to_string()),
            metadata: None,
        };

        assert!(request.validate().is_ok());
    }

    #[test]
    fn preview_code_request_defaults_to_display_only_when_mode_is_omitted() {
        let request = PreviewCodeRequest {
            title: "display_only".to_string(),
            renderer: "html".to_string(),
            code: "<div>Hello</div>".to_string(),
            loading_messages: vec![],
            interaction_mode: None,
            metadata: None,
        };

        assert_eq!(request.interaction_mode(), "none");
        assert!(request.validate().is_ok());
    }

    #[test]
    fn preview_code_request_allows_empty_title() {
        let request = PreviewCodeRequest {
            title: "".to_string(),
            renderer: "html".to_string(),
            code: "<div>Hello</div>".to_string(),
            loading_messages: vec![],
            interaction_mode: Some("none".to_string()),
            metadata: None,
        };

        assert!(request.validate().is_ok());
    }

    #[test]
    fn test_preview_file_validate_office_types_require_local_url() {
        let item = |file_type: &str, url: Option<&str>| PreviewFileItem {
            title: "报告".to_string(),
            local_path: None,
            file_type: file_type.to_string(),
            content: None,
            url: url.map(str::to_string),
            language: None,
            description: None,
        };
        let request = |files: Vec<PreviewFileItem>| PreviewFileRequest {
            files,
            view_mode: None,
            metadata: None,
        };

        for file_type in ["docx", "xlsx", "pptx"] {
            assert!(request(vec![item(file_type, Some("C:/out/report.x"))]).validate().is_ok());
            assert!(request(vec![item(file_type, None)]).validate().is_err());
        }
        assert!(request(vec![item("doc", Some("C:/out/old.doc"))]).validate().is_err());
    }

    #[test]
    fn preview_code_request_rejects_unknown_renderer() {
        let request = PreviewCodeRequest {
            title: "bad".to_string(),
            renderer: "markdown".to_string(),
            code: "<div>Hello</div>".to_string(),
            loading_messages: vec![],
            interaction_mode: Some("submit_once".to_string()),
            metadata: None,
        };

        assert!(request.validate().is_err());
    }

    #[test]
    fn inline_text_file_content_reads_local_markdown_file() {
        let temp_path =
            std::env::temp_dir().join(format!("aipp-preview-inline-{}.md", std::process::id()));
        fs::write(&temp_path, "# 标题\n正文内容").expect("temp markdown should be written");

        let mut file = PreviewFileItem {
            title: "demo".to_string(),
            local_path: None,
            file_type: "markdown".to_string(),
            content: None,
            url: Some(temp_path.to_string_lossy().to_string()),
            language: Some("markdown".to_string()),
            description: None,
        };

        inline_text_file_content(&mut file, &temp_path).expect("local markdown should inline");

        assert_eq!(file.content.as_deref(), Some("# 标题\n正文内容"));
        assert!(file.url.is_none());

        let _ = fs::remove_file(&temp_path);
    }

    #[test]
    fn inline_local_text_preview_files_reads_absolute_text_path() {
        let temp_dir = std::env::temp_dir()
            .join(format!("aipp-preview-inline-text-{}-中文目录", std::process::id()));
        fs::create_dir_all(&temp_dir).expect("temp preview dir should be created");
        let temp_path = temp_dir.join("第二章样稿.md");
        fs::write(&temp_path, "第二章完整正文").expect("temp text file should be written");

        let mut files = vec![PreviewFileItem {
            title: "第二章样稿.md".to_string(),
            local_path: None,
            file_type: "text".to_string(),
            content: None,
            url: Some(temp_path.to_string_lossy().to_string()),
            language: None,
            description: None,
        }];

        inline_local_text_preview_files(&mut files)
            .expect("absolute local text file should inline");

        assert_eq!(files[0].content.as_deref(), Some("第二章完整正文"));
        assert!(files[0].url.is_none());
        assert_eq!(files[0].local_path.as_ref(), Some(&temp_path));
        let event_item = serde_json::to_value(&files[0]).unwrap();
        assert_eq!(event_item["localPath"], serde_json::json!(temp_path));
        // Only the backend can attach the path after resolving the preview source.
        assert!(serde_json::from_value::<PreviewFileItem>(event_item).unwrap().local_path.is_none());

        let _ = fs::remove_file(&temp_path);
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn resolve_local_file_path_accepts_file_url_with_query_and_fragment() {
        #[cfg(windows)]
        let (raw_url, expected) =
            ("file:///C:/Temp/demo.txt?download=1#L3", PathBuf::from(r"C:\Temp\demo.txt"));
        #[cfg(not(windows))]
        let (raw_url, expected) =
            ("file:///tmp/demo.txt?download=1#L3", PathBuf::from("/tmp/demo.txt"));

        assert_eq!(resolve_local_file_path(raw_url), Some(expected));
    }

    #[test]
    fn resolve_local_file_path_accepts_editor_style_file_url() {
        #[cfg(windows)]
        let (raw_url, expected) =
            ("vscode://file/C%3A/Temp/demo.txt", PathBuf::from(r"C:\Temp\demo.txt"));
        #[cfg(not(windows))]
        let (raw_url, expected) = ("vscode://file/tmp/demo.txt", PathBuf::from("/tmp/demo.txt"));

        assert_eq!(resolve_local_file_path(raw_url), Some(expected));
    }

    #[test]
    fn resolve_local_file_path_rejects_preview_relay_urls() {
        assert!(resolve_local_file_path("aipp-preview://localhost/token-123").is_none());
    }

    #[test]
    fn preview_relay_origin_allows_localhost_and_tauri_origins() {
        assert!(is_allowed_preview_relay_origin("http://localhost:3000"));
        assert!(is_allowed_preview_relay_origin("https://127.0.0.1:1420"));
        assert!(is_allowed_preview_relay_origin("http://tauri.localhost"));
        assert!(is_allowed_preview_relay_origin("tauri://localhost"));
        assert!(is_allowed_preview_relay_origin("app://localhost"));
        assert!(!is_allowed_preview_relay_origin("https://example.com"));
        assert!(!is_allowed_preview_relay_origin("http://localhost.evil.com"));
        assert!(!is_allowed_preview_relay_origin("https://127.0.0.1.attacker.tld"));
        assert!(!is_allowed_preview_relay_origin("http://tauri.localhost.evil.com"));
    }
}

#[tauri::command]
pub async fn list_recoverable_butler_questions(app_handle: AppHandle, conversation_id: i64) -> Result<Vec<AskUserQuestionRequestEvent>, String> {
    let mut requests = app_handle.state::<InteractionState>().list_requests_for_conversation(conversation_id).await;
    let conn = crate::db::conversation_db::ConversationDatabase::new(&app_handle).and_then(|db| db.get_connection()).map_err(|e| e.to_string())?;
    for raw in crate::db::butler_goal::waiting_questions(&conn, conversation_id, chrono::Utc::now().timestamp()).map_err(|e| e.to_string())? {
        let saved: AskUserQuestionRequestEvent = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if !requests.iter().any(|live| live.request_id == saved.request_id) { requests.push(saved); }
    }
    Ok(requests)
}
