use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

use super::preview_runtime::{start_server, Framework, Servers};
use super::shared_components::{SharedPreviewUtils, TemplateCache};

static SERVERS: LazyLock<Servers> = LazyLock::new(Servers::default);

pub struct VueArtifactRunner {
    app_handle: AppHandle,
    shared_utils: SharedPreviewUtils,
}

impl VueArtifactRunner {
    pub fn new(app_handle: AppHandle) -> Self {
        let shared_utils = SharedPreviewUtils::new(app_handle.clone());
        Self { app_handle, shared_utils }
    }

    /// 运行保存的Vue artifact
    pub async fn run_artifact(
        self,
        artifact_id: i64,
        component_code: String,
        component_name: String,
    ) -> Result<String, String> {
        let server_id = format!("vue-artifact-{}", artifact_id);
        println!("🚀 [VueRunner] 开始运行 Vue artifact, ID: {}", server_id);

        // 发送日志到artifact窗口
        if let Some(window) = self.app_handle.get_webview_window("artifact") {
            let _ = window.emit("artifact-log", "开始运行 Vue 组件...");
        }

        let app = self.app_handle.clone();
        let session = tokio::task::spawn_blocking(move || {
            SERVERS.launch(&server_id, 3010..4000, |port| {
                let (project, install) = self.setup_artifact_project(&server_id, &component_code, &component_name)?;
                start_server(&self.shared_utils, Framework::Vue, &project, port, install)
            })
        }).await.map_err(|e| e.to_string())??;
        session.wait(Duration::from_secs(6)).await?;
        let port = session.port;
        let preview_url = format!("http://localhost:{}", port);
        println!("🚀 [VueRunner] Vue 组件已准备完成: {}", preview_url);

        if let Some(window) = app.get_webview_window("artifact") {
            let _ = window.emit("artifact-success", "Vue 组件已准备完成");
            let _ = window.emit("artifact-redirect", preview_url.clone());
        }

        Ok(preview_url)
    }

    /// 关闭artifact服务器
    fn setup_artifact_project(
        &self,
        server_id: &str,
        component_code: &str,
        _component_name: &str,
    ) -> Result<(PathBuf, bool), Box<dyn std::error::Error>> {
        let artifact_dir = self.shared_utils.get_preview_directory("vue-artifacts", server_id)?;
        println!("🛠️ [VueRunner] 设置artifact目录: {:?}", artifact_dir);

        // 获取模板源路径
        let template_source = self.shared_utils.get_template_source_path("vue")?;
        println!("🛠️ [VueRunner] 模板源路径: {:?}", template_source);

        // 计算当前模板的哈希值
        let current_files_hash = self
            .shared_utils
            .calculate_template_files_hash(&template_source, "UserComponent.vue")?;
        let current_deps_hash = self.shared_utils.calculate_deps_hash(&template_source)?;

        // 检查缓存（使用独立的缓存key）
        let cached_info = self.shared_utils.get_template_cache("vue-artifacts");
        let mut need_copy_files = true;
        let mut need_install_deps = true;

        if let Ok(Some(cache)) = cached_info {
            // 检查文件是否需要更新
            if cache.files_hash == current_files_hash && artifact_dir.exists() {
                need_copy_files = false;
                println!("✅ [VueRunner] 模板文件无变化，跳过复制");
            }

            // 检查依赖是否需要更新
            if cache.deps_hash == current_deps_hash && artifact_dir.join("node_modules").exists() {
                need_install_deps = false;
                println!("✅ [VueRunner] 依赖文件无变化，跳过安装");
            }
        }

        // 如果需要复制文件
        if need_copy_files {
            println!("📂 [VueRunner] 开始复制模板文件...");
            self.shared_utils.copy_template(&template_source, &artifact_dir)?;
            println!("✅ [VueRunner] 模板文件复制完成");
        }

        // 如果需要安装依赖
        if need_install_deps {
            println!("📦 [VueRunner] 需要安装/更新依赖");
            if let Some(window) = self.app_handle.get_webview_window("artifact") {
                let _ = window.emit("artifact-log", "安装/更新Vue依赖");
            }
            // 删除现有的 node_modules（如果存在）
            let node_modules_dir = artifact_dir.join("node_modules");
            if node_modules_dir.exists() {
                println!("🗑️ [VueRunner] 删除现有的 node_modules");
                let _ = fs::remove_dir_all(&node_modules_dir);
            }
        }

        // 保存新的缓存信息
        let new_cache =
            TemplateCache { files_hash: current_files_hash, deps_hash: current_deps_hash };

        if let Err(e) = self.shared_utils.save_template_cache("vue-artifacts", &new_cache) {
            println!("⚠️ [VueRunner] 保存缓存信息失败: {}", e);
        } else {
            println!("✅ [VueRunner] 缓存信息已更新");
        }

        // 写入组件代码到 UserComponent.vue
        let component_file = artifact_dir.join("src").join("UserComponent.vue");
        println!("🛠️ [VueRunner] 写入组件文件到: {:?}", component_file);

        fs::write(&component_file, component_code)?;
        crate::artifacts::shared_components::write_console_script(&artifact_dir)?;
        println!("🛠️ [VueRunner] 组件文件写入完成");

        Ok((artifact_dir, need_install_deps))
    }

}

#[tauri::command]
pub async fn run_vue_artifact(
    app_handle: AppHandle,
    artifact_id: i64,
    component_code: String,
    component_name: String,
) -> Result<String, String> {
    let runner = VueArtifactRunner::new(app_handle);
    runner
        .run_artifact(artifact_id, component_code, component_name).await
}

#[tauri::command]
pub async fn close_vue_artifact(_app_handle: AppHandle, artifact_id: i64) -> Result<(), String> {
    let server_id = format!("vue-artifact-{}", artifact_id);
    println!("🔧 [VueRunner] 关闭artifact服务器: {}", server_id);
    tokio::task::spawn_blocking(move || SERVERS.close(&server_id)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn clear_vue_artifact_cache(app_handle: AppHandle) -> Result<(), String> {
    println!("🗑️ [VueRunner] 清除 Vue artifact 模板缓存");
    let shared_utils = SharedPreviewUtils::new(app_handle);
    shared_utils.clear_template_cache("vue-artifacts").map_err(|e| e.to_string())
}
