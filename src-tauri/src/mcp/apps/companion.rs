use super::{db, AppDefinition};
use crate::api::ai::config::get_network_proxy_from_config;
use crate::api::skill_api::{self, OfficialSkill};
use crate::skills::installer::{install_missing_archive, validate_skill_install_dirs};
use std::collections::HashSet;
use tauri::Manager;

// Only the stored connection selects libraries. Paths and download sources come from Helper.
fn packages<'a>(ids: &[String], catalog: &'a [OfficialSkill]) -> Result<Vec<&'a OfficialSkill>, String> {
    let mut selected = Vec::new();
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id) {
            continue;
        }
        let skill = catalog.iter().find(|s| s.id == *id)
            .ok_or_else(|| format!("技能目录缺少配套技能「{id}」"))?;
        // No directory mapping means whole-repository discovery in the interactive installer.
        validate_skill_install_dirs(&skill.dirs, true)
            .map_err(|e| format!("「{}」安装目录无效：{e}", skill.name))?;
        selected.push(skill);
    }
    Ok(selected)
}

/// Run separately from credential setup so a retry never creates a second connection.
#[tauri::command]
pub async fn install_app_skills(app_handle: tauri::AppHandle, server_id: i64) -> Result<(), String> {
    let raw: String = db(&app_handle)?.conn.query_row(
        "SELECT definition FROM app_connection WHERE server_id=?1", [server_id], |row| row.get(0),
    ).map_err(|e| format!("读取连接 {server_id} 的配套技能失败：{e}"))?;
    let app: AppDefinition = serde_json::from_str(&raw)
        .map_err(|e| format!("已保存的应用描述损坏：{e}"))?;
    if app.skill_ids.is_empty() {
        return Ok(());
    }
    let features = app_handle.state::<crate::FeatureConfigState>();
    let proxy = get_network_proxy_from_config(&*features.config_feature_map.lock().await);
    let catalog = skill_api::fetch_official_skills(app_handle.clone(), proxy.is_some()).await?;
    let dir = skill_api::skills_directory(&app_handle)?;
    let mut errors = Vec::new();
    let mut targets = Vec::new();
    for skill in packages(&app.skill_ids, &catalog)? {
        let source = skill.resolve_source()?;
        match install_missing_archive(&source, Some(&skill.dirs), &dir, proxy.as_deref()).await {
            Ok((_, paths)) => targets.extend(paths),
            Err(e) => errors.push(format!("「{}」：{e}", skill.name)),
        }
    }
    // A failed package may still have installed some of its directories.
    let scanned = skill_api::scan_skills(app_handle).await?;
    for target in targets {
        let identifier = format!("agents:{target}");
        if !scanned.iter().any(|s| s.exists && s.identifier == identifier) {
            errors.push(format!("安装后未扫描到技能「{target}」"));
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

#[cfg(test)]
#[path = "companion_tests.rs"]
mod tests;
