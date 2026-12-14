use super::delta::{self, Source};
use super::Config;
use crate::db::butler_memory::{self as memory, Memory, Scope, Viewer};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};

/// 单次整理回合内，单个作用域最多允许执行的删/合/改写次数（防异常清空记忆库）。
pub const MAX_TIDY_MUTATIONS_PER_SCOPE: usize = 15;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemorySnapshot {
    pub memory: Memory,
    #[serde(default)]
    pub sources: Vec<memory::Source>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct DirtyScope {
    pub scope_type: String,
    pub scope_id: Option<i64>,
    pub label: String,
    pub memory_count: usize,
    pub total_chars: usize,
    pub last_tidied_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TidyLogView {
    pub id: i64,
    pub scope_type: String,
    pub scope_id: Option<i64>,
    pub action: String,
    pub reason: String,
    pub before_contents: Vec<String>,
    pub after_content: Option<String>,
    pub created_at: i64,
    pub undone_at: Option<i64>,
    pub can_undo: bool,
}

pub fn scope_key(scope: Scope) -> (&'static str, i64) {
    match scope {
        Scope::Global => ("global", 0),
        Scope::Assistant(id) => ("assistant", id),
        Scope::Group(id) => ("group", id),
    }
}

pub fn scope_from_parts(scope_type: &str, scope_id: Option<i64>) -> Result<Scope> {
    match scope_type {
        "global" => Ok(Scope::Global),
        "assistant" => Ok(Scope::Assistant(scope_id.filter(|&id| id > 0).context("assistant 作用域缺少有效的 scope_id")?)),
        "group" => Ok(Scope::Group(scope_id.filter(|&id| id > 0).context("group 作用域缺少有效的 scope_id")?)),
        other => bail!("不支持的记忆作用域类型：{other}"),
    }
}

pub fn ensure_scope_authorized(cfg: &Config, chief: i64, scope: Scope) -> Result<()> {
    match scope {
        Scope::Global => Ok(()),
        Scope::Assistant(id) if id == chief => Ok(()),
        Scope::Assistant(_) => {
            ensure!(cfg.private_chats, "联系人私聊不在当前主动整理扫描范围内");
            Ok(())
        }
        Scope::Group(_) => {
            ensure!(cfg.groups, "群聊不在当前主动整理扫描范围内");
            Ok(())
        }
    }
}

/// 计算指定作用域当前记忆集合的稳定指纹（按稳定 UUID + revision 排序哈希），用于检测增删改与跨设备同步变化。
pub fn scope_digest(conn: &Connection, scope: Scope) -> Result<String> {
    Ok(snapshot_digest(&memory::list_scope(conn, scope)?))
}

pub(super) fn snapshot_digest(snapshot: &[Memory]) -> String {
    let mut rows: Vec<_> = snapshot.iter().collect();
    if rows.is_empty() {
        return String::new();
    }
    rows.sort_by(|a, b| a.handle().cmp(&b.handle()).then(a.id.cmp(&b.id)));
    let mut hasher = Sha256::new();
    for item in &rows {
        hasher.update(item.handle().as_bytes());
        hasher.update(b":");
        hasher.update(item.revision.to_string().as_bytes());
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

fn scope_label(
    conn: &Connection,
    scope: Scope,
    chief: i64,
    assistant_names: &HashMap<i64, String>,
) -> String {
    match scope {
        Scope::Global => "全局记忆".into(),
        Scope::Assistant(id) => {
            let name = assistant_names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| format!("助手 #{id}"));
            if id == chief {
                format!("总管家「{name}」私有记忆")
            } else {
                format!("助手「{name}」私有记忆")
            }
        }
        Scope::Group(id) => {
            let name: Option<String> = conn
                .query_row("SELECT name FROM butler_chat_group WHERE id=?1", [id], |r| r.get(0))
                .optional()
                .ok()
                .flatten();
            match name.filter(|s| !s.trim().is_empty()) {
                Some(name) => format!("群聊「{name}」记忆"),
                None => format!("群聊 #{id} 记忆"),
            }
        }
    }
}

/// 列出自上次记忆整理后发生过改动（且在当前授权扫描范围内、至少有 1 条记忆）的全部作用域。
pub fn dirty_scopes(
    conn: &Connection,
    cfg: &Config,
    chief: i64,
    assistant_names: &HashMap<i64, String>,
) -> Result<Vec<DirtyScope>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT scope_type, COALESCE(scope_id, 0) FROM butler_memory",
    )?;
    let raw_scopes: Vec<(String, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut dirty = Vec::new();
    for (scope_type, raw_id) in raw_scopes {
        let scope = match scope_from_parts(&scope_type, (raw_id > 0).then_some(raw_id)) {
            Ok(s) => s,
            Err(_) => continue,
        };
        if ensure_scope_authorized(cfg, chief, scope).is_err() {
            continue;
        }
        let rows = memory::list_scope(conn, scope)?;
        if rows.is_empty() {
            continue;
        }
        let current_digest = snapshot_digest(&rows);
        let (st, sid) = scope_key(scope);
        let cursor: Option<(String, i64)> = conn
            .query_row(
                "SELECT last_digest, last_tidied_at FROM butler_memory_hygiene_cursor WHERE scope_type=?1 AND scope_id=?2",
                params![st, sid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let changed = match &cursor {
            Some((last_digest, _)) => last_digest != &current_digest,
            None => true,
        };
        if !changed {
            continue;
        }
        let total_chars: usize = rows.iter().map(|m| m.content.chars().count()).sum();
        dirty.push(DirtyScope {
            scope_type: st.into(),
            scope_id: (sid > 0).then_some(sid),
            label: scope_label(conn, scope, chief, assistant_names),
            memory_count: rows.len(),
            total_chars,
            last_tidied_at: cursor.map(|(_, ts)| ts).filter(|&ts| ts > 0),
        });
    }

    dirty.sort_by(|a, b| {
        let rank = |s: &DirtyScope| match s.scope_type.as_str() {
            "global" => 0,
            "assistant" if s.scope_id == Some(chief) => 1,
            "assistant" => 2,
            _ => 3,
        };
        rank(a)
            .cmp(&rank(b))
            .then(b.memory_count.cmp(&a.memory_count))
            .then(a.scope_id.cmp(&b.scope_id))
    });
    Ok(dirty)
}

/// 只有本轮完整翻过、且提交时没有新增或更改的作用域才能跳过下次复盘。
pub(super) fn finish_review(conn: &Connection, run_id: &str, scopes: &[Scope]) -> Result<usize> {
    let raw: String = conn.query_row(
        "SELECT trace_json FROM butler_proactive_run WHERE id=?1", [run_id], |r| r.get(0),
    )?;
    let trace: serde_json::Value = serde_json::from_str(&raw)?;
    let mut reviewed = Vec::new();
    for &scope in scopes {
        let (kind, id) = scope_key(scope);
        let page = &trace["memory_reads"][format!("{kind}:{id}")];
        if page["complete"] == true && page["digest"] == scope_digest(conn, scope)? {
            reviewed.push(scope);
        }
    }
    mark_scopes_tidied(conn, &reviewed)?;
    conn.execute(
        "UPDATE butler_proactive_run SET trace_json=json_remove(trace_json,'$.memory_reads') WHERE id=?1",
        [run_id],
    )?;
    Ok(scopes.len() - reviewed.len())
}

/// 整理完成后刷新指定作用域的指纹与时间戳，防止整理自身再次触发循环。
pub fn mark_scopes_tidied(conn: &Connection, scopes: &[Scope]) -> Result<()> {
    let now_secs = chrono::Utc::now().timestamp();
    let mut visited = HashSet::new();
    for &scope in scopes {
        let (st, sid) = scope_key(scope);
        if !visited.insert((st, sid)) {
            continue;
        }
        let digest = scope_digest(conn, scope)?;
        conn.execute(
            "INSERT INTO butler_memory_hygiene_cursor(scope_type, scope_id, last_digest, last_tidied_at)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(scope_type, scope_id) DO UPDATE
             SET last_digest=excluded.last_digest, last_tidied_at=excluded.last_tidied_at",
            params![st, sid, digest, now_secs],
        )?;
    }
    Ok(())
}

pub fn count_run_scope_mutations(conn: &Connection, run_id: &str, scope: Scope) -> Result<usize> {
    if run_id.is_empty() {
        return Ok(0);
    }
    let (st, sid) = scope_key(scope);
    let count: i64 = conn.query_row(
        "SELECT count(*) FROM butler_proactive_memory_tidy_log
         WHERE run_id=?1 AND scope_type=?2 AND scope_id=?3 AND undone_at IS NULL",
        params![run_id, st, sid],
        |r| r.get(0),
    )?;
    Ok(count as usize)
}

fn capture_snapshot(conn: &Connection, mem: Memory) -> Result<MemorySnapshot> {
    let sources = memory::list_sources(conn, mem.id)?;
    Ok(MemorySnapshot { memory: mem, sources })
}

pub fn save(
    conn: &Connection,
    src: &Source,
    chief: i64,
    content: &str,
    replace: Option<(i64, i64)>,
    global: bool,
) -> Result<()> {
    delta::verify(conn, src)?;
    ensure!(!delta::sensitive(content), "记忆含敏感信息");
    ensure!(!global || src.kind != "butler_group", "群聊发言只能整理成本群记忆");
    let (scope, source) = match src.kind.as_str() {
        _ if global => (Scope::Global, memory::Source::Message(src.position)),
        "butler_group" => (
            Scope::Group(src.conversation),
            memory::Source::GroupMessage { group: src.conversation, seq: src.position },
        ),
        "butler_contact" => (
            Scope::Assistant(src.assistant.context("联系人缺少助手")?),
            memory::Source::Message(src.position),
        ),
        _ => (Scope::Assistant(chief), memory::Source::Message(src.position)),
    };
    let (written, previous) = if let Some((id, revision)) = replace {
        let old = memory::get_any(conn, id)?.context("记忆不存在")?;
        let allowed = match scope {
            Scope::Group(g) => old.scope_type == "group" && old.scope_id == Some(g),
            Scope::Assistant(a) => old.scope_type == "assistant" && old.scope_id == Some(a),
            Scope::Global => old.scope_type == "global" && old.scope_id.is_none(),
        };
        ensure!(allowed, "记忆来源与更正范围不符");
        let updated = memory::update(conn, None, id, Some(revision), content, Some(source))?;
        (updated, Some(serde_json::to_string(&old)?))
    } else {
        let (entry, created) = memory::remember(conn, scope, content, Some(source), Some(chief))?;
        if !created {
            return Ok(());
        }
        (entry, None)
    };
    conn.execute("UPDATE butler_memory SET origin='proactive' WHERE id=?1", [written.id])?;
    conn.execute(
        "INSERT INTO butler_proactive_memory_change(memory_id,written_revision,previous) VALUES(?1,?2,?3)
         ON CONFLICT(memory_id) DO UPDATE SET written_revision=excluded.written_revision,previous=excluded.previous",
        params![written.id, written.revision, previous],
    )?;
    Ok(())
}

/// 存量记忆整理更新（支持精炼单条，也支持通过 `merge_from` 原子合并多条同作用域记忆并继承全部关联来源）。
pub fn tidy_update(
    conn: &Connection,
    cfg: &Config,
    chief: i64,
    run_id: &str,
    id: i64,
    revision: i64,
    content: &str,
    merge_from: &[(i64, i64)],
    reason: &str,
) -> Result<(Memory, i64, usize)> {
    let normalized = memory::normalize(content)?;
    ensure!(!delta::sensitive(&normalized), "记忆含敏感信息");
    let reason = reason.trim();
    ensure!(!reason.is_empty(), "整理存量记忆必须填写 reason 说明原因");

    let primary = memory::get_any(conn, id)?.context("待更新的记忆不存在")?;
    ensure!(
        primary.revision == revision,
        "记忆 #{} 已被修改（当前版本 {}），请重新读取后再操作",
        primary.id,
        primary.revision
    );
    let scope = scope_from_parts(&primary.scope_type, primary.scope_id)?;
    ensure_scope_authorized(cfg, chief, scope)?;
    ensure!(
        count_run_scope_mutations(conn, run_id, scope)? < MAX_TIDY_MUTATIONS_PER_SCOPE,
        "本轮对该作用域的记忆整理已达单次上限（{MAX_TIDY_MUTATIONS_PER_SCOPE} 次）"
    );

    let mut seen_absorbed = BTreeSet::new();
    let mut absorbed = Vec::with_capacity(merge_from.len());
    for &(other_id, other_rev) in merge_from {
        ensure!(other_id != id, "merge_from 不能包含保留的主记忆 #{id}");
        ensure!(seen_absorbed.insert(other_id), "merge_from 中存在重复的记忆 #{other_id}");
        let item = memory::get_any(conn, other_id)?
            .with_context(|| format!("merge_from 中的记忆 #{other_id} 不存在"))?;
        ensure!(
            item.revision == other_rev,
            "记忆 #{} 已被修改（当前版本 {}），请重新读取后再合并",
            item.id,
            item.revision
        );
        ensure!(
            item.scope_type == primary.scope_type && item.scope_id == primary.scope_id,
            "只能合并同一作用域内的记忆（#{} 与 #{} 范围不同）",
            primary.id,
            item.id
        );
        absorbed.push(item);
    }

    // 冲突检测：排除主条和即将被合并删除的条目后，同作用域不能已有完全相同内容。
    let mut dup_stmt = conn.prepare(
        "SELECT id FROM butler_memory WHERE scope_type=?1 AND scope_id IS ?2 AND content=?3",
    )?;
    let dup_ids: Vec<i64> = dup_stmt
        .query_map(params![primary.scope_type, primary.scope_id, normalized], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for dup_id in dup_ids {
        ensure!(
            dup_id == id || seen_absorbed.contains(&dup_id),
            "同一范围已有内容相同的记忆 #{dup_id}，请将它一并纳入 merge_from 或保留已有记录"
        );
    }

    // 1. 记录完整变更前快照（含主条和所有被合并条目的多来源）。
    let mut before_snapshots = Vec::with_capacity(1 + absorbed.len());
    before_snapshots.push(capture_snapshot(conn, primary.clone())?);
    for item in &absorbed {
        before_snapshots.push(capture_snapshot(conn, item.clone())?);
    }

    // 2. 先把主条自身和所有被合并条目的来源汇总到主条的 butler_memory_source。
    if let Some(primary_src) = primary.source() {
        let _ = memory::add_source(conn, primary.id, primary_src)?;
    }
    let mut copied_sources = 0usize;
    for item in &absorbed {
        copied_sources += memory::copy_sources(conn, item.id, primary.id)?;
    }

    // 3. 删除被吸收的旧记忆（先删再更新主条，避免撞上 idx_butler_memory_exact）。
    for item in &absorbed {
        let removed = conn.execute(
            "DELETE FROM butler_memory WHERE id=?1 AND revision=?2",
            params![item.id, item.revision],
        )?;
        ensure!(removed == 1, "记忆 #{} 已被并发修改，请重试", item.id);
    }

    // 4. 更新主条内容与版本号（保留主条 uuid 和主来源列）。
    let now_ms = chrono::Utc::now().timestamp_millis();
    let changed = conn.execute(
        "UPDATE butler_memory SET content=?3, origin='proactive', revision=revision+1, updated_at=?4
         WHERE id=?1 AND revision=?2",
        params![primary.id, primary.revision, normalized, now_ms],
    )?;
    ensure!(changed == 1, "记忆 #{} 已被并发修改，请重试", primary.id);
    let updated = memory::get_any(conn, primary.id)?.context("更新后的记忆读取失败")?;

    // 5. 写入可逆审计日志与内联撤销指针。
    let (st, sid) = scope_key(scope);
    let after_snapshot = capture_snapshot(conn, updated.clone())?;
    conn.execute(
        "INSERT INTO butler_proactive_memory_tidy_log
         (run_id, scope_type, scope_id, action, primary_memory_id, primary_written_revision, reason, before_json, after_json, created_at)
         VALUES(?1, ?2, ?3, 'update', ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            run_id,
            st,
            sid,
            updated.id,
            updated.revision,
            reason,
            serde_json::to_string(&before_snapshots)?,
            serde_json::to_string(&after_snapshot)?,
            now_ms,
        ],
    )?;
    let log_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO butler_proactive_memory_change(memory_id,written_revision,previous) VALUES(?1,?2,?3)
         ON CONFLICT(memory_id) DO UPDATE SET written_revision=excluded.written_revision,previous=excluded.previous",
        params![updated.id, updated.revision, serde_json::to_string(&primary)?],
    )?;

    Ok((updated, log_id, copied_sources))
}

/// 存量记忆整理移除：删除过期、无用或重复记忆。
/// 强保护：`origin == 'manual_ui'` 严禁单独删除（只允许随 `update(..., merge_from=...)` 合并或发建议卡）。
pub fn tidy_forget(
    conn: &Connection,
    cfg: &Config,
    chief: i64,
    run_id: &str,
    id: i64,
    revision: i64,
    reason: &str,
    merged_into_id: Option<i64>,
) -> Result<i64> {
    let reason = reason.trim();
    ensure!(!reason.is_empty(), "移除记忆必须填写 reason 说明原因");

    let target = memory::get_any(conn, id)?.context("待移除的记忆不存在")?;
    ensure!(
        target.revision == revision,
        "记忆 #{} 已被修改（当前版本 {}），请重新读取后再操作",
        target.id,
        target.revision
    );
    let scope = scope_from_parts(&target.scope_type, target.scope_id)?;
    ensure_scope_authorized(cfg, chief, scope)?;
    ensure!(
        count_run_scope_mutations(conn, run_id, scope)? < MAX_TIDY_MUTATIONS_PER_SCOPE,
        "本轮对该作用域的记忆整理已达单次上限（{MAX_TIDY_MUTATIONS_PER_SCOPE} 次）"
    );

    if target.origin == "manual_ui" {
        bail!(
            "记忆 #{} 由用户手动编辑，禁止直接删除；若需与其他记忆合并请使用 update 并传入 merge_from，或用 proactive_propose 提交修改建议交由用户确认",
            target.id
        );
    }

    if let Some(dest_id) = merged_into_id {
        ensure!(dest_id != id, "merged_into_id 不能等于待删除记忆本身");
        let dest = memory::get_any(conn, dest_id)?.context("merged_into_id 指定的目标记忆不存在")?;
        ensure!(
            dest.scope_type == target.scope_type && dest.scope_id == target.scope_id,
            "merged_into_id 必须与待删除记忆处于同一作用域"
        );
        let _ = memory::copy_sources(conn, target.id, dest.id)?;
    }

    let before_snapshots = vec![capture_snapshot(conn, target.clone())?];
    let removed = conn.execute(
        "DELETE FROM butler_memory WHERE id=?1 AND revision=?2",
        params![target.id, target.revision],
    )?;
    ensure!(removed == 1, "记忆 #{} 已被并发修改，请重试", target.id);

    let (st, sid) = scope_key(scope);
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO butler_proactive_memory_tidy_log
         (run_id, scope_type, scope_id, action, primary_memory_id, primary_written_revision, reason, before_json, after_json, created_at)
         VALUES(?1, ?2, ?3, 'forget', NULL, NULL, ?4, ?5, NULL, ?6)",
        params![run_id, st, sid, reason, serde_json::to_string(&before_snapshots)?, now_ms],
    )?;
    Ok(conn.last_insert_rowid())
}

fn restore_snapshot_as_new_row(conn: &Connection, snap: &MemorySnapshot) -> Result<i64> {
    let m = &snap.memory;
    let uid = if !m.uuid.trim().is_empty() && memory::id_by_uuid(conn, &m.uuid)?.is_none() {
        m.uuid.clone()
    } else {
        uuid::Uuid::new_v4().to_string()
    };
    let dup: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM butler_memory WHERE scope_type=?1 AND scope_id IS ?2 AND content=?3)",
        params![m.scope_type, m.scope_id, m.content],
        |r| r.get(0),
    )?;
    ensure!(!dup, "同一作用域已存在相同内容的记忆，无法重复恢复「{}」", m.content);
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO butler_memory(uuid,content,scope_type,scope_id,author_assistant_id,source_message_id,source_group_id,source_group_seq,revision,created_at,updated_at,origin)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1,?9,?10,?11)",
        params![
            uid,
            m.content,
            m.scope_type,
            m.scope_id,
            m.author_assistant_id,
            m.source_message_id,
            m.source_group_id,
            m.source_group_seq,
            m.created_at,
            now_ms,
            m.origin,
        ],
    )?;
    let restored_id = conn.last_insert_rowid();
    for &src in &snap.sources {
        let _ = memory::add_source(conn, restored_id, src)?;
    }
    Ok(restored_id)
}

/// 撤销一次记忆整理日志（可恢复已删除的记忆，也可将合并后的记忆还原并拆回所有被吸收的旧条目）。
pub fn undo_tidy_log(conn: &Connection, log_id: i64) -> Result<()> {
    let row: Option<(String, Option<i64>, Option<i64>, String, Option<i64>)> = conn
        .query_row(
            "SELECT action, primary_memory_id, primary_written_revision, before_json, undone_at
             FROM butler_proactive_memory_tidy_log WHERE id=?1",
            [log_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let (action, primary_id, written_rev, before_json, undone_at) =
        row.context("找不到对应的记忆整理记录")?;
    ensure!(undone_at.is_none(), "这条整理记录已经撤销过了");

    let before: Vec<MemorySnapshot> = serde_json::from_str(&before_json)?;
    ensure!(!before.is_empty(), "整理快照为空，无法撤销");

    let now_ms = chrono::Utc::now().timestamp_millis();
    match action.as_str() {
        "update" => {
            let pid = primary_id.context("缺少主记忆编号")?;
            let wrev = written_rev.context("缺少写入版本号")?;
            let current = memory::get_any(conn, pid)?.context("记忆已删除，无法撤销")?;
            ensure!(
                current.origin == "proactive" && current.revision == wrev,
                "记忆已被后续更改，已保留最新版本"
            );
            let old = &before[0];
            conn.execute(
                "UPDATE butler_memory SET content=?2,source_message_id=?3,source_group_id=?4,source_group_seq=?5,
                    origin=?6,revision=revision+1,updated_at=?7 WHERE id=?1",
                params![
                    pid,
                    old.memory.content,
                    old.memory.source_message_id,
                    old.memory.source_group_id,
                    old.memory.source_group_seq,
                    old.memory.origin,
                    now_ms,
                ],
            )?;
            // 还原主记忆原来的来源集合
            conn.execute("DELETE FROM butler_memory_source WHERE memory_id=?1", [pid])?;
            for &src in &old.sources {
                let _ = memory::add_source(conn, pid, src)?;
            }
            // 重新插回被合并吸收的旧条目
            for absorbed in &before[1..] {
                restore_snapshot_as_new_row(conn, absorbed)?;
            }
            conn.execute("DELETE FROM butler_proactive_memory_change WHERE memory_id=?1", [pid])?;
        }
        "forget" => {
            for snap in &before {
                restore_snapshot_as_new_row(conn, snap)?;
            }
        }
        other => bail!("不支持的整理动作：{other}"),
    }

    conn.execute(
        "UPDATE butler_proactive_memory_tidy_log SET undone_at=?2 WHERE id=?1",
        params![log_id, now_ms],
    )?;
    Ok(())
}

/// 列出指定视图可见的近期记忆整理记录（供记忆面板查看与一键撤销）。
pub fn list_tidy_logs(conn: &Connection, viewer: Viewer, limit: usize) -> Result<Vec<TidyLogView>> {
    let (kind, id, extra_assistant) = match viewer {
        Viewer::Assistant(id) => ("assistant", id, None),
        Viewer::Group(id) => ("group", id, None),
        Viewer::GroupMember { group, assistant } => ("group", group, Some(assistant)),
    };
    let mut stmt = conn.prepare(
        "SELECT id, scope_type, scope_id, action, primary_memory_id, primary_written_revision, reason, before_json, after_json, created_at, undone_at
         FROM butler_proactive_memory_tidy_log
         WHERE (scope_type='global' OR (scope_type=?1 AND scope_id=?2) OR (?3 IS NOT NULL AND scope_type='assistant' AND scope_id=?3))
         ORDER BY created_at DESC, id DESC LIMIT ?4",
    )?;
    let rows = stmt
        .query_map(params![kind, id, extra_assistant, limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, Option<i64>>(10)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut out = Vec::with_capacity(rows.len());
    for (log_id, scope_type, raw_scope_id, action, primary_id, written_rev, reason, before_json, after_json, created_at, undone_at) in rows {
        let before: Vec<MemorySnapshot> = serde_json::from_str(&before_json).unwrap_or_default();
        let after: Option<MemorySnapshot> = after_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok());
        let can_undo = if undone_at.is_some() {
            false
        } else if action == "update" {
            match (primary_id, written_rev) {
                (Some(pid), Some(wrev)) => memory::get_any(conn, pid)?
                    .is_some_and(|m| m.origin == "proactive" && m.revision == wrev),
                _ => false,
            }
        } else {
            true
        };
        out.push(TidyLogView {
            id: log_id,
            scope_type,
            scope_id: (raw_scope_id > 0).then_some(raw_scope_id),
            action,
            reason,
            before_contents: before.into_iter().map(|s| s.memory.content).collect(),
            after_content: after.map(|s| s.memory.content),
            created_at,
            undone_at,
            can_undo,
        });
    }
    Ok(out)
}

pub fn undo(conn: &Connection, id: i64, revision: i64) -> Result<()> {
    // 若这条记忆来自存量整理（可能是合并或精炼），优先走完整的 tidy_log 撤销（可一并拆回被合并条目）。
    let tidy_log_id: Option<i64> = conn
        .query_row(
            "SELECT id FROM butler_proactive_memory_tidy_log
             WHERE primary_memory_id=?1 AND primary_written_revision=?2 AND undone_at IS NULL
             ORDER BY id DESC LIMIT 1",
            params![id, revision],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(log_id) = tidy_log_id {
        return undo_tidy_log(conn, log_id);
    }

    let (written, previous): (i64, Option<String>) = conn
        .query_row(
            "SELECT written_revision, previous FROM butler_proactive_memory_change
             WHERE memory_id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .context("本机没有这次整理的撤销记录")?;
    let current = memory::get_any(conn, id)?.context("记忆已删除")?;
    ensure!(
        current.origin == "proactive" && current.revision == written && written == revision,
        "记忆已更改，已保留最新版本"
    );
    if let Some(previous) = previous {
        let old: Memory = serde_json::from_str(&previous)?;
        conn.execute(
            "UPDATE butler_memory SET content=?2,source_message_id=?3,source_group_id=?4,source_group_seq=?5,
                origin=?6,revision=revision+1,updated_at=?7 WHERE id=?1",
            params![
                id,
                old.content,
                old.source_message_id,
                old.source_group_id,
                old.source_group_seq,
                old.origin,
                chrono::Utc::now().timestamp_millis()
            ],
        )?;
    } else {
        memory::forget(conn, None, id, Some(revision))?;
    }
    conn.execute("DELETE FROM butler_proactive_memory_change WHERE memory_id=?1", [id])?;
    Ok(())
}
