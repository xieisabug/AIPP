//! 从桌面编辑器保存图表。文件名与类型只从已发布版本取，调用方不能指定路径。
use super::*;
use crate::artifacts::{
    artifacts_db::ArtifactsDatabase,
    collection_api::notify_collection_changed,
    files::ArtifactFiles,
    preview_router::{advance_drawio_preview, resolve_preview_language},
    versions::{self, ArtifactVersionRef, NewVersion},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection, TransactionBehavior};
use std::io::Write;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DrawioTarget {
    Version { base: ArtifactVersionRef },
    Collection { id: i64, original: String },
}

#[tauri::command]
pub async fn save_drawio(
    app_handle: AppHandle,
    window: tauri::WebviewWindow,
    target: DrawioTarget,
    xml: String,
) -> Result<Option<i64>, String> {
    validate_xml(&xml)?;
    let saved = tauri::async_runtime::spawn_blocking(move || match target {
        DrawioTarget::Collection { id, original } => {
            let db = ArtifactsDatabase::new(&app_handle).map_err(|e| e.to_string())?;
            save_collection(&db.conn, id, &original, &xml)?;
            notify_collection_changed(&app_handle, id);
            Ok(None)
        }
        DrawioTarget::Version { base } => {
            let _guard = MANIFEST_WRITE.lock().map_err(|_| "Artifact 清单写锁不可用")?;
            let context = ensure_workspace_context(&app_handle, base.conversation_id)?;
            let scope = ArtifactFiles::for_conversation(&app_handle, base.conversation_id)?;
            let mut conn = versions::db(&app_handle).map_err(|e| e.to_string())?;
            let event = save_version(&mut conn, &context, &scope, &base, &xml)
                .map_err(|e| format!("{e:#}"))?;
            let version = event.artifact.version.unwrap_or(base.version);
            if version != base.version {
                if let Err(e) = app_handle.emit(ARTIFACT_EVENT_NAME, &event) {
                    tracing::warn!(error = %e, "Draw.io 已保存，但刷新列表通知失败");
                }
            }
            Ok::<_, String>(Some((base, version)))
        }
    })
    .await
    .map_err(|e| format!("保存图表任务失败：{e}"))??;
    if let Some((base, version)) = saved {
        advance_drawio_preview(window.label(), &base, version).await;
        Ok(Some(version))
    } else {
        Ok(None)
    }
}

fn validate_xml(xml: &str) -> Result<(), String> {
    if xml.len() as u64 > MAX_PREVIEW_FILE_BYTES {
        return Err("图表超过 2 MiB，请先导出文件，再缩小图表".into());
    }
    let text = xml.trim();
    if resolve_preview_language("xml", text) == "drawio"
        && (text.ends_with("</mxfile>") || text.ends_with("</mxGraphModel>"))
    {
        return Ok(());
    }
    Err("编辑器返回的图表格式不完整".into())
}

fn save_collection(conn: &Connection, id: i64, original: &str, xml: &str) -> Result<(), String> {
    if resolve_preview_language("xml", original) != "drawio" {
        return Err("只能保存 Draw.io 图表收藏".into());
    }
    let changed = conn
        .execute(
            "UPDATE artifacts_collection SET code=?1 WHERE id=?2 AND code=?3 AND artifact_type='xml'",
            params![xml, id, original],
        )
        .map_err(|e| format!("写入收藏失败：{e}"))?;
    if changed == 0 {
        return Err("收藏已更改或删除，请先导出修改，再重新打开收藏".into());
    }
    Ok(())
}

fn replace_file(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(
        path.parent().ok_or_else(|| anyhow::anyhow!("缺少父目录"))?,
    )?;
    temp.write_all(bytes)?;
    temp.persist(path)?;
    Ok(())
}

fn save_version(
    conn: &mut Connection,
    context: &WorkspaceContext,
    scope: &ArtifactFiles,
    base: &ArtifactVersionRef,
    xml: &str,
) -> anyhow::Result<ArtifactManifestEvent> {
    use anyhow::{ensure, Context};
    let cid = base.conversation_id;
    let key = &base.artifact_key;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current =
        versions::get_version_in(&tx, cid, key, None, false)?.context("图表版本已删除")?;
    let summary = &current.summary;
    ensure!(
        summary.version == base.version,
        "已有新版 v{}，请先导出修改，再打开最新版",
        summary.version
    );
    let original = current.entry_code()?;
    ensure!(
        resolve_preview_language(&summary.language, &original) == "drawio" && !summary.multi_file,
        "只允许保存单文件 Draw.io 图表"
    );
    let mut manifest = read_manifest(context, cid).map_err(anyhow::Error::msg)?;
    let entry = manifest
        .artifacts
        .iter_mut()
        .find(|item| item.artifact_key == *key && item.status == "published")
        .context("图表已撤下")?;
    let dir = context.workspace_path.join(ARTIFACTS_DIR_NAME).join(key);
    let path = dir.join(&summary.entry_file);
    ensure!(
        entry.entry_file == summary.entry_file
            && entry.language == summary.language
            && entry.preview_type == summary.preview_type
            && context.workspace_path.join(&entry.artifact_dir) == dir,
        "图表入口已更改，请重新打开"
    );
    scope.check(&path).map_err(anyhow::Error::msg)?;
    ensure!(fs::read(&path)? == original.as_bytes(), "工作区文件已修改，请先导出修改，避免覆盖");
    let mut files = current.files;
    files.insert(summary.entry_file.clone(), STANDARD.encode(xml));
    let now = Utc::now().to_rfc3339();
    let next = versions::record_version_in(
        &tx,
        files,
        NewVersion {
            conversation_id: cid,
            artifact_key: key,
            title: &entry.title,
            language: &entry.language,
            preview_type: &entry.preview_type,
            entry_file: &entry.entry_file,
            db_id: entry.db_id.as_deref(),
            assistant_id: entry.assistant_id,
        },
        &now,
    )?;
    if next.version != base.version {
        entry.updated_at = now;
    }
    let event = ArtifactManifestEvent {
        conversation_id: cid,
        action: "upsert".into(),
        artifact: ArtifactManifestEventArtifact {
            artifact_key: key.clone(),
            title: entry.title.clone(),
            language: entry.language.clone(),
            preview_type: entry.preview_type.clone(),
            entry_file: entry.entry_file.clone(),
            updated_at: entry.updated_at.clone(),
            version: Some(next.version),
        },
    };
    if next.version == base.version {
        return Ok(event);
    }
    let metadata = dir.join("artifact.json");
    scope.check(&metadata).map_err(anyhow::Error::msg)?;
    let old_metadata = fs::read(&metadata)?;
    let old_manifest = fs::read(&context.manifest_path)?;
    ensure!(fs::read(&path)? == original.as_bytes(), "写入前工作区文件已更改");
    replace_file(&path, xml.as_bytes()).context("写入 Draw.io 入口失败")?;
    // 在提交版本前完成文件写入。失败时撤销已写入的文件，不回滚其他编辑器的后续修改。
    let entry = entry.clone();
    let commit = (|| -> anyhow::Result<()> {
        write_artifact_json(&dir, cid, &entry).map_err(anyhow::Error::msg)?;
        write_manifest(context, &manifest).map_err(anyhow::Error::msg)?;
        tx.commit()?;
        Ok(())
    })();
    if let Err(error) = commit {
        let mut failures = vec![];
        if fs::read(&path).ok().as_deref() == Some(xml.as_bytes()) {
            if let Err(e) = replace_file(&path, original.as_bytes()) {
                failures.push(e.to_string());
            }
        }
        for (file, bytes) in [(&metadata, old_metadata), (&context.manifest_path, old_manifest)] {
            if let Err(e) = replace_file(file, &bytes) {
                failures.push(e.to_string());
            }
        }
        if !failures.is_empty() {
            anyhow::bail!("保存失败：{error}，恢复文件失败：{}", failures.join("，"));
        }
        return Err(error);
    }
    Ok(event)
}

#[cfg(test)]
#[path = "drawio_tests.rs"]
mod tests;
