use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use super::preview_runtime::{start_server, Framework, Servers, Session};
use super::shared_components::{SharedPreviewUtils, TemplateCache};

static SERVERS: LazyLock<Servers> = LazyLock::new(Servers::default);

#[derive(Debug, Clone)]
enum VuePreviewMode {
    Artifact,
    Window,
}

pub struct VuePreviewManager {
    app_handle: AppHandle,
    shared_utils: SharedPreviewUtils,
}

impl VuePreviewManager {
    pub fn new(app_handle: AppHandle) -> Self {
        let shared_utils = SharedPreviewUtils::new(app_handle.clone());
        Self { app_handle, shared_utils }
    }

    async fn create_preview_internal(
        self,
        component_code: String,
        component_name: String,
        mode: VuePreviewMode,
        target_window: Option<String>,
        request_id: Option<String>,
    ) -> Result<String, String> {
        let target_window_name = target_window.unwrap_or_else(|| "artifact_preview".to_string());
        let preview_id = crate::artifacts::shared_components::preview_instance_id("vue", &target_window_name);
        println!("🚀 [Vue Preview] 开始创建预览, ID: {}", preview_id);
        if let Some(window) = self.app_handle.get_webview_window(&target_window_name) {
            let _ = window.emit_to(window.label(), 
                "artifact-preview-log",
                serde_json::json!({ "message": "开始创建 Vue 预览...", "request_id": request_id }),
            );
        }

        let app_handle = self.app_handle.clone();
        let target = target_window_name.clone();
        let id = preview_id.clone();
        let request = request_id.clone();
        let session = tokio::task::spawn_blocking(move || {
            SERVERS.launch(&id, 3010..4000, |port| {
                let (project, install) = self.setup_template_project(
                    &id, &component_code, &component_name, &target, request.as_deref(),
                )?;
                start_server(&self.shared_utils, Framework::Vue, &project, port, install)
            })
        }).await.map_err(|e| e.to_string())??;

        let port = session.port;
        let preview_id_clone = preview_id.clone();
        tauri::async_runtime::spawn(async move {
            if let Some(window) = app_handle.get_webview_window(&target_window_name) {
                let _ = window.emit_to(window.label(), "artifact-preview-log",
                    serde_json::json!({ "message": "等待Vue服务器启动完毕...", "request_id": request_id }));
            }
            if let Err(message) = session.wait(Duration::from_secs(20)).await {
                if let Some(window) = app_handle.get_webview_window(&target_window_name) {
                    let _ = window.emit_to(window.label(), "artifact-preview-error",
                        serde_json::json!({ "message": message, "request_id": request_id }));
                }
                return;
            }
            match mode {
                VuePreviewMode::Artifact => {
                    let preview_url = format!("http://localhost:{}", port);
                    println!("🚀 [Vue Preview] 预览已准备完成: {}", preview_url);
                    if let Some(window) = app_handle.get_webview_window(&target_window_name) {
                        let _ = window.emit_to(window.label(), 
                            "artifact-preview-success",
                            serde_json::json!({ "message": "Vue 预览服务器已启动完成", "request_id": request_id }),
                        );
                    }

                    // 发送跳转事件，让前端窗口自动跳转到预览页面
                    if let Some(window) = app_handle.get_webview_window(&target_window_name) {
                        let _ = window.emit_to(window.label(), 
                            "artifact-preview-redirect",
                            serde_json::json!({ "url": preview_url, "request_id": request_id }),
                        );
                    }
                }
                VuePreviewMode::Window => {
                    println!("🚀 [Vue Preview] 尝试打开预览窗口");
                    if let Some(window) = app_handle.get_webview_window(&target_window_name) {
                        let _ = window.emit_to(window.label(), 
                            "artifact-preview-log",
                            serde_json::json!({ "message": "打开Vue预览窗口...", "request_id": request_id }),
                        );
                    }
                    let _ = Self::open_preview_window_static(&app_handle, &preview_id_clone, port);
                }
            }
        });
        Ok(preview_id)
    }

    fn setup_template_project(
        &self,
        preview_id: &str,
        component_code: &str,
        _component_name: &str,
        target_window_name: &str,
        request_id: Option<&str>,
    ) -> Result<(PathBuf, bool), Box<dyn std::error::Error>> {
        let preview_dir = self.shared_utils.get_preview_directory("vue", preview_id)?;
        println!("🛠️ [VueSetup] 设置预览目录: {:?}", preview_dir);

        // 获取模板源路径
        let template_source = self.shared_utils.get_template_source_path("vue")?;
        println!("🛠️ [VueSetup] 模板源路径: {:?}", template_source);

        // 计算当前模板的哈希值
        let current_files_hash = self
            .shared_utils
            .calculate_template_files_hash(&template_source, "UserComponent.vue")?;
        let current_deps_hash = self.shared_utils.calculate_deps_hash(&template_source)?;

        println!("🔍 [VueSetup] 当前模板文件哈希: {}", current_files_hash);
        println!("🔍 [VueSetup] 当前依赖哈希: {}", current_deps_hash);

        // 检查缓存
        let cached_info = self.shared_utils.get_template_cache("vue");
        let mut need_copy_files = true;
        let mut need_install_deps = true;

        if let Ok(Some(cache)) = cached_info {
            println!("🔍 [VueSetup] 缓存文件哈希: {}", cache.files_hash);
            println!("🔍 [VueSetup] 缓存依赖哈希: {}", cache.deps_hash);

            // 检查文件是否需要更新
            if cache.files_hash == current_files_hash && preview_dir.exists() {
                need_copy_files = false;
                println!("✅ [VueSetup] 模板文件无变化，跳过复制");
            }

            // 检查依赖是否需要更新
            if cache.deps_hash == current_deps_hash && preview_dir.join("node_modules").exists() {
                need_install_deps = false;
                println!("✅ [VueSetup] 依赖文件无变化，跳过安装");
            }
        } else {
            println!("🔍 [VueSetup] 没有找到缓存信息，需要初始化");
        }

        // 如果需要复制文件
        if need_copy_files {
            println!("📂 [VueSetup] 开始复制模板文件...");
            self.shared_utils.copy_template(&template_source, &preview_dir)?;
            println!("✅ [VueSetup] 模板文件复制完成");
        }

        // 如果需要安装依赖
        if need_install_deps {
            println!("📦 [VueSetup] 需要安装/更新依赖");
            if let Some(window) = self.app_handle.get_webview_window(target_window_name) {
                let _ = window.emit_to(window.label(), 
                    "artifact-preview-log",
                    serde_json::json!({
                        "message": "安装/更新Vue依赖",
                        "request_id": request_id
                    }),
                );
            }
            // 删除现有的 node_modules（如果存在）
            let node_modules_dir = preview_dir.join("node_modules");
            if node_modules_dir.exists() {
                println!("🗑️ [VueSetup] 删除现有的 node_modules");
                let _ = fs::remove_dir_all(&node_modules_dir);
            }
        }

        // 保存新的缓存信息
        let new_cache =
            TemplateCache { files_hash: current_files_hash, deps_hash: current_deps_hash };

        if let Err(e) = self.shared_utils.save_template_cache("vue", &new_cache) {
            println!("⚠️ [VueSetup] 保存缓存信息失败: {}", e);
        } else {
            println!("✅ [VueSetup] 缓存信息已更新");
        }

        // 写入组件代码到 UserComponent.vue
        let component_file = preview_dir.join("src").join("UserComponent.vue");
        println!("🛠️ [VueSetup] 写入组件文件到: {:?}", component_file);

        fs::write(&component_file, component_code)?;
        crate::artifacts::shared_components::write_console_script(&preview_dir)?;
        println!("🛠️ [VueSetup] 组件文件写入完成");

        // 返回预览目录和是否需要安装依赖的标志
        Ok((preview_dir, need_install_deps))
    }

    pub fn setup_capture_preview_project(
        &self,
        preview_id: &str,
        component_code: &str,
        component_name: &str,
    ) -> Result<(PathBuf, bool), Box<dyn std::error::Error>> {
        self.setup_template_project(
            preview_id,
            component_code,
            component_name,
            "artifact_preview",
            None,
        )
    }

    /// 启动截图用的开发服务器并登记到服务器表。
    pub(super) fn start_capture_dev_server(
        &self, preview_id: &str, project: &std::path::Path, install: bool,
    ) -> Result<Session, String> {
        SERVERS.launch(preview_id, 42000..52000, |port| {
            start_server(&self.shared_utils, Framework::Vue, project, port, install)
        })
    }

    fn open_preview_window_static(
        app_handle: &AppHandle,
        preview_id: &str,
        port: u16,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let url = format!("http://localhost:{}", port);
        println!("🪟 [VueWindow] 准备打开预览窗口: {}", url);

        #[cfg(desktop)]
        let window = WebviewWindowBuilder::new(
            app_handle,
            format!("vue-preview-{}", preview_id),
            WebviewUrl::External(url.parse().unwrap()),
        )
        .title("Vue Component Preview - AIPP")
        .inner_size(1024.0, 768.0)
        .center()
        .resizable(true)
        .build();

        #[cfg(mobile)]
        let window = WebviewWindowBuilder::new(
            app_handle,
            format!("vue-preview-{}", preview_id),
            WebviewUrl::External(url.parse().unwrap()),
        )
        .build();

        match window {
            Ok(_) => {
                println!("✅ [VueWindow] Vue预览窗口创建成功");
                Ok(())
            }
            Err(e) => {
                let error_msg = format!("Vue预览窗口创建失败: {}", e);
                println!("❌ [VueWindow] {}", error_msg);
                Err(error_msg.into())
            }
        }
    }

}

#[tauri::command]
pub async fn create_vue_preview_for_artifact(
    app_handle: AppHandle,
    component_code: String,
    component_name: String,
    target_window: Option<String>,
    request_id: Option<String>,
) -> Result<String, String> {
    VuePreviewManager::new(app_handle).create_preview_internal(
        component_code, component_name, VuePreviewMode::Artifact, target_window, request_id,
    ).await
}

#[tauri::command]
pub async fn create_vue_preview(
    app_handle: AppHandle,
    component_code: String,
    component_name: String,
) -> Result<String, String> {
    VuePreviewManager::new(app_handle).create_preview_internal(
        component_code, component_name, VuePreviewMode::Window, None, None,
    ).await
}

#[tauri::command]
pub async fn close_vue_preview(_app_handle: AppHandle, preview_id: String) -> Result<(), String> {
    println!("🔧 [VuePreview] 关闭预览窗口: {}", preview_id);
    tokio::task::spawn_blocking(move || SERVERS.close(&preview_id)).await.map_err(|e| e.to_string())?
}
