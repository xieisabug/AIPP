//! 管家长期记忆：按范围保存的简短事实、偏好与明确决定。
//!
//! 范围：助手私有（`assistant`）、群（`group`，scope_id 为群聊会话 id）、全局（`global`）。
//! 私聊、总管家与派工任务看到“本助手 + 全局”，群成员看到“本群 + 本助手 + 全局”，群聊管理视图看到“本群 + 全局”。
//! 本模块只负责存储、可见范围与检索排序；本轮是否由用户本人要求写入，由 `api::butler_memory` 校验。
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};

/// 单条记忆字数上限：记忆应是一句事实或偏好，长内容放在文件或任务结果里。
pub const MAX_CONTENT_CHARS: usize = 300;
pub const MAX_QUERY_CHARS: usize = 200;
/// recall 每次最多返回的条数。
pub const RECALL_LIMIT: usize = 10;
/// 每轮自动附带的记忆正文总字数上限。
pub const PROMPT_BUDGET_CHARS: usize = 800;
/// 群成员每轮自动附带的个人记忆正文总字数上限（与本群+全局预算独立，互不挤压）。
pub const GROUP_MEMBER_PRIVATE_BUDGET_CHARS: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Assistant(i64),
    Group(i64),
}

impl Scope {
    fn parts(self) -> (&'static str, Option<i64>) {
        match self {
            Scope::Global => ("global", None),
            Scope::Assistant(id) => ("assistant", Some(id)),
            Scope::Group(id) => ("group", Some(id)),
        }
    }
}

/// 一个会话能看到的记忆。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Viewer {
    Assistant(i64),
    Group(i64),
    GroupMember { group: i64, assistant: i64 },
}

impl Viewer {
    /// 不指定范围时新记忆保存到这里。
    pub fn own_scope(self) -> Scope {
        match self {
            Viewer::Assistant(id) => Scope::Assistant(id),
            Viewer::Group(id) | Viewer::GroupMember { group: id, .. } => Scope::Group(id),
        }
    }
    fn can_see(self, memory: &Memory) -> bool {
        match self {
            Viewer::Assistant(id) => {
                memory.scope_type == "global"
                    || (memory.scope_type == "assistant" && memory.scope_id == Some(id))
            }
            Viewer::Group(id) => {
                memory.scope_type == "global"
                    || (memory.scope_type == "group" && memory.scope_id == Some(id))
            }
            Viewer::GroupMember { group, assistant } => {
                memory.scope_type == "global"
                    || (memory.scope_type == "group" && memory.scope_id == Some(group))
                    || (memory.scope_type == "assistant" && memory.scope_id == Some(assistant))
            }
        }
    }
}

/// 记忆来源：私聊/任务里的一条用户消息，或群里的一条用户发言。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Source {
    Message(i64),
    GroupMessage { group: i64, seq: i64 },
}

#[derive(Clone, Debug, Serialize, serde::Deserialize, PartialEq)]
pub struct Memory {
    pub id: i64,
    #[serde(default)]
    pub uuid: String,
    pub content: String,
    pub scope_type: String,
    pub scope_id: Option<i64>,
    /// 保存这条记忆的助手；用户在界面里修改不改变它。
    pub author_assistant_id: Option<i64>,
    pub source_message_id: Option<i64>,
    pub source_group_id: Option<i64>,
    pub source_group_seq: Option<i64>,
    pub revision: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub origin: String,
}

impl Memory {
    pub fn source(&self) -> Option<Source> {
        match (self.source_message_id, self.source_group_id, self.source_group_seq) {
            (Some(id), _, _) => Some(Source::Message(id)),
            (None, Some(group), Some(seq)) => Some(Source::GroupMessage { group, seq }),
            _ => None,
        }
    }

    /// 跨设备稳定标识：优先返回持久化 UUID，兼容未迁移的测试结构体。
    pub fn handle(&self) -> String {
        if self.uuid.trim().is_empty() {
            self.id.to_string()
        } else {
            self.uuid.clone()
        }
    }
}

pub fn needs_uuid_backfill(conn: &Connection) -> rusqlite::Result<bool> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='butler_memory')",
        [],
        |r| r.get(0),
    )?;
    if !has_table {
        return Ok(false);
    }
    let has_column: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('butler_memory') WHERE name='uuid')",
        [],
        |r| r.get(0),
    )?;
    if !has_column {
        return Ok(true);
    }
    let has_trigger: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='butler_memory_uuid_insert')",
        [],
        |r| r.get(0),
    )?;
    if !has_trigger {
        return Ok(true);
    }
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM butler_memory WHERE uuid IS NULL OR trim(uuid)='')",
        [],
        |r| r.get(0),
    )
}

pub fn schema(conn: &Connection) -> rusqlite::Result<()> {
    schema_with_legacy(conn, None)
}

pub fn schema_with_legacy(conn: &Connection, legacy_sync: Option<&Connection>) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS butler_memory (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            uuid TEXT,
            content TEXT NOT NULL CHECK(length(trim(content)) BETWEEN 1 AND 300),
            scope_type TEXT NOT NULL CHECK(scope_type IN ('global','assistant','group')),
            scope_id INTEGER,
            author_assistant_id INTEGER,
            source_message_id INTEGER,
            source_group_id INTEGER,
            source_group_seq INTEGER,
            revision INTEGER NOT NULL DEFAULT 1 CHECK(revision >= 1),
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            CHECK((scope_type='global' AND scope_id IS NULL) OR
                  (scope_type IN ('assistant','group') AND scope_id IS NOT NULL AND scope_id > 0)),
            CHECK(source_message_id IS NULL OR source_group_id IS NULL),
            CHECK((source_group_id IS NULL) = (source_group_seq IS NULL))
        );
        CREATE INDEX IF NOT EXISTS idx_butler_memory_scope
            ON butler_memory(scope_type, scope_id, updated_at DESC, id DESC);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_butler_memory_exact
            ON butler_memory(scope_type, COALESCE(scope_id, 0), content);",
    )?;
    if !conn.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('butler_memory') WHERE name='origin')", [], |r| r.get::<_, bool>(0))? {
        conn.execute("ALTER TABLE butler_memory ADD COLUMN origin TEXT NOT NULL DEFAULT 'user_turn'", [])?;
    }
    if !conn.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('butler_memory') WHERE name='uuid')", [], |r| r.get::<_, bool>(0))? {
        conn.execute("ALTER TABLE butler_memory ADD COLUMN uuid TEXT", [])?;
    }
    let missing_ids: Vec<i64> = conn
        .prepare("SELECT id FROM butler_memory WHERE uuid IS NULL OR trim(uuid)=''")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !missing_ids.is_empty() {
        let has_map = match legacy_sync {
            Some(sync) => sync.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sync_object_map')",
                [],
                |r| r.get(0),
            )?,
            None => false,
        };
        let mut legacy_lookup = legacy_sync
            .filter(|_| has_map)
            .map(|sync| {
                sync.prepare(
                    "SELECT sync_id FROM sync_object_map WHERE object_type='conversation.butler_memory' AND local_id=?1",
                )
            })
            .transpose()?;
        let mut used: HashSet<String> = conn
            .prepare("SELECT uuid FROM butler_memory WHERE uuid IS NOT NULL AND trim(uuid)<>''")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        for id in missing_ids {
            let candidate = match legacy_lookup.as_mut() {
                Some(query) => query
                    .query_row([id], |r| r.get::<_, String>(0))
                    .optional()?
                    .filter(|s| !s.trim().is_empty() && !used.contains(s)),
                None => None,
            };
            let assigned = candidate.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            used.insert(assigned.clone());
            conn.execute("UPDATE butler_memory SET uuid=?2 WHERE id=?1", params![id, assigned])?;
        }
    }
    conn.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_butler_memory_uuid
            ON butler_memory(uuid);
        CREATE TRIGGER IF NOT EXISTS butler_memory_uuid_insert AFTER INSERT ON butler_memory
        WHEN NEW.uuid IS NULL OR trim(NEW.uuid)='' BEGIN
            UPDATE butler_memory SET uuid = lower(hex(randomblob(4)) || '-' ||
                hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)),2) || '-' ||
                substr('89ab',1+(random() & 3),1) || substr(hex(randomblob(2)),2) || '-' || hex(randomblob(6)))
            WHERE id = NEW.id;
        END;
        CREATE TABLE IF NOT EXISTS butler_memory_source (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            uuid TEXT NOT NULL UNIQUE,
            memory_id INTEGER NOT NULL REFERENCES butler_memory(id) ON DELETE CASCADE ON UPDATE CASCADE,
            source_message_id INTEGER,
            source_group_id INTEGER,
            source_group_seq INTEGER,
            created_at INTEGER NOT NULL,
            CHECK(source_message_id IS NULL OR source_group_id IS NULL),
            CHECK((source_group_id IS NULL) = (source_group_seq IS NULL))
        );
        CREATE INDEX IF NOT EXISTS idx_butler_memory_source_memory
            ON butler_memory_source(memory_id, id);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_butler_memory_source_msg
            ON butler_memory_source(memory_id, source_message_id)
            WHERE source_message_id IS NOT NULL;
        CREATE UNIQUE INDEX IF NOT EXISTS idx_butler_memory_source_group
            ON butler_memory_source(memory_id, source_group_id, source_group_seq)
            WHERE source_group_id IS NOT NULL;",
    )?;
    Ok(())
}

const COLUMNS: &str = "id,COALESCE(uuid,''),content,scope_type,scope_id,author_assistant_id,source_message_id,source_group_id,source_group_seq,revision,created_at,updated_at,origin";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Memory> {
    Ok(Memory {
        id: r.get(0)?, uuid: r.get(1)?, content: r.get(2)?, scope_type: r.get(3)?, scope_id: r.get(4)?,
        author_assistant_id: r.get(5)?, source_message_id: r.get(6)?, source_group_id: r.get(7)?,
        source_group_seq: r.get(8)?, revision: r.get(9)?, created_at: r.get(10)?, updated_at: r.get(11)?, origin: r.get(12)?,
    })
}

/// `?1`、`?2` 分别绑定 viewer 主范围的类型与 id；`?3` 为群成员额外可见的助手 id（非群成员为 NULL）。
const VISIBLE: &str = "(scope_type='global' OR (scope_type=?1 AND scope_id=?2) OR (?3 IS NOT NULL AND scope_type='assistant' AND scope_id=?3))";

fn viewer_params(viewer: Viewer) -> (&'static str, i64, Option<i64>) {
    match viewer {
        Viewer::Assistant(id) => ("assistant", id, None),
        Viewer::Group(id) => ("group", id, None),
        Viewer::GroupMember { group, assistant } => ("group", group, Some(assistant)),
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn normalize(content: &str) -> Result<String> {
    let content = content.replace("\r\n", "\n").trim().to_string();
    ensure!(!content.is_empty(), "记忆内容不能为空");
    ensure!(content.chars().count() <= MAX_CONTENT_CHARS, "一条记忆最多 {MAX_CONTENT_CHARS} 字，请只保留要点");
    ensure!(!content.contains('\0'), "记忆内容不能包含空字符");
    Ok(content)
}

fn source_columns(source: Option<Source>) -> (Option<i64>, Option<i64>, Option<i64>) {
    match source {
        Some(Source::Message(id)) => (Some(id), None, None),
        Some(Source::GroupMessage { group, seq }) => (None, Some(group), Some(seq)),
        None => (None, None, None),
    }
}

fn has_source_table(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='butler_memory_source')",
        [],
        |r| r.get(0),
    )
}

/// 为指定记忆追加一条来源消息（按消息或群消息序号自动去重）。
pub fn add_source(conn: &Connection, memory_id: i64, source: Source) -> Result<bool> {
    if !has_source_table(conn)? {
        return Ok(false);
    }
    let (message, group, seq) = source_columns(Some(source));
    let uid = uuid::Uuid::new_v4().to_string();
    let changed = conn.execute(
        "INSERT INTO butler_memory_source(uuid,memory_id,source_message_id,source_group_id,source_group_seq,created_at)
         VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT DO NOTHING",
        params![uid, memory_id, message, group, seq, now()],
    )?;
    Ok(changed == 1)
}

/// 读取一条记忆关联的全部来源（兼容旧数据：主列与子表并集去重，按关联先后排序）。
pub fn list_sources(conn: &Connection, memory_id: i64) -> Result<Vec<Source>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if let Some(entry) = get_any(conn, memory_id)? {
        if let Some(primary) = entry.source() {
            if seen.insert(primary) {
                out.push(primary);
            }
        }
    }
    if has_source_table(conn)? {
        let mut stmt = conn.prepare(
            "SELECT source_message_id, source_group_id, source_group_seq
             FROM butler_memory_source WHERE memory_id=?1 ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map([memory_id], |r| {
                Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, Option<i64>>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (msg, group, seq) in rows {
            let parsed = match (msg, group, seq) {
                (Some(id), _, _) => Some(Source::Message(id)),
                (None, Some(g), Some(s)) => Some(Source::GroupMessage { group: g, seq: s }),
                _ => None,
            };
            if let Some(src) = parsed {
                if seen.insert(src) {
                    out.push(src);
                }
            }
        }
    }
    Ok(out)
}

/// 将 `from_memory_id` 的全部来源并入 `to_memory_id`（用于多条记忆合并时保留全部出处）。
pub fn copy_sources(conn: &Connection, from_memory_id: i64, to_memory_id: i64) -> Result<usize> {
    let mut added = 0;
    for src in list_sources(conn, from_memory_id)? {
        if add_source(conn, to_memory_id, src)? {
            added += 1;
        }
    }
    Ok(added)
}

/// 读取某个精确作用域下的全部记忆（不含全局混入，除非 scope 本身是 Global）。
pub fn list_scope(conn: &Connection, scope: Scope) -> Result<Vec<Memory>> {
    let (kind, scope_id) = scope.parts();
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM butler_memory WHERE scope_type=?1 AND scope_id IS ?2
         ORDER BY updated_at DESC, id DESC"
    ))?;
    let rows = stmt.query_map(params![kind, scope_id], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// 保存记忆。同一范围已有完全相同的内容时返回已有记录（`false` 表示未新建）。
/// 先插入、撞上唯一索引再读已有记录：并发保存同一句话时也返回 already_exists，而不是把唯一约束错误交给模型。
pub fn remember(conn: &Connection, scope: Scope, content: &str, source: Option<Source>, author: Option<i64>) -> Result<(Memory, bool)> {
    let content = normalize(content)?;
    let (kind, scope_id) = scope.parts();
    ensure!(scope_id.map_or(true, |id| id > 0), "记忆范围缺少有效编号");
    let (message, group, seq) = source_columns(source);
    let stamp = now();
    let uid = uuid::Uuid::new_v4().to_string();
    // DO NOTHING 只针对唯一约束（idx_butler_memory_exact），CHECK 等其他约束仍照常报错。
    let inserted = conn.execute(
        "INSERT INTO butler_memory(uuid,content,scope_type,scope_id,author_assistant_id,source_message_id,source_group_id,source_group_seq,revision,created_at,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1,?9,?9) ON CONFLICT DO NOTHING",
        params![uid, content, kind, scope_id, author, message, group, seq, stamp],
    )?;
    if inserted == 1 {
        let id = conn.last_insert_rowid();
        if let Some(src) = source {
            let _ = add_source(conn, id, src)?;
        }
        return Ok((get_any(conn, id)?.context("新记忆写入后读取失败")?, true));
    }
    let existing = conn.query_row(
        &format!("SELECT {COLUMNS} FROM butler_memory WHERE scope_type=?1 AND scope_id IS ?2 AND content=?3"),
        params![kind, scope_id, content], row,
    ).optional()?
        .with_context(|| format!("记忆写入被唯一约束拦下，但找不到同一范围（{kind} {scope_id:?}）里内容相同的记录"))?;
    if let Some(src) = source {
        let _ = add_source(conn, existing.id, src)?;
    }
    Ok((existing, false))
}

/// 按 id 读取，不检查范围（供界面与内部使用）。
pub fn get_any(conn: &Connection, id: i64) -> Result<Option<Memory>> {
    Ok(conn.query_row(&format!("SELECT {COLUMNS} FROM butler_memory WHERE id=?1"), [id], row).optional()?)
}

/// 按持久化 UUID 读取本地行号（供工具入口与同步使用）。
pub fn id_by_uuid(conn: &Connection, uuid: &str) -> Result<Option<i64>> {
    Ok(conn.query_row("SELECT id FROM butler_memory WHERE uuid=?1", [uuid], |r| r.get(0)).optional()?)
}

/// 读取持久化 UUID（供同步层直接复用，不依赖 sync_object_map 首次随机分配）。
pub fn get_uuid(conn: &Connection, id: i64) -> rusqlite::Result<Option<String>> {
    let has_column: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('butler_memory') WHERE name='uuid')",
        [],
        |r| r.get(0),
    )?;
    if !has_column {
        return Ok(None);
    }
    Ok(conn
        .query_row("SELECT uuid FROM butler_memory WHERE id=?1", [id], |r| r.get::<_, Option<String>>(0))
        .optional()?
        .flatten()
        .filter(|s| !s.trim().is_empty()))
}

/// 按 id 读取；对 viewer 不可见时返回 None，不透露其他范围是否存在这条记录。
pub fn get(conn: &Connection, viewer: Viewer, id: i64) -> Result<Option<Memory>> {
    Ok(get_any(conn, id)?.filter(|memory| viewer.can_see(memory)))
}

/// viewer 可见的全部记忆：先本群/本助手再全局，各自按最近更新排序。
pub fn list(conn: &Connection, viewer: Viewer) -> Result<Vec<Memory>> {
    let (kind, id, extra_assistant) = viewer_params(viewer);
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM butler_memory WHERE {VISIBLE}
         ORDER BY CASE scope_type WHEN 'group' THEN 0 WHEN 'assistant' THEN 1 ELSE 2 END, updated_at DESC, id DESC"
    ))?;
    let rows = stmt.query_map(params![kind, id, extra_assistant], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn count(conn: &Connection, viewer: Viewer) -> Result<usize> {
    let (kind, id, extra_assistant) = viewer_params(viewer);
    let total: i64 = conn.query_row(
        &format!("SELECT count(*) FROM butler_memory WHERE {VISIBLE}"),
        params![kind, id, extra_assistant],
        |r| r.get(0),
    )?;
    Ok(total as usize)
}

/// viewer 可见的记忆，按最近更新排列；`limit` 为 None 时不限条数。
fn recent(conn: &Connection, viewer: Viewer, limit: Option<usize>) -> Result<Vec<Memory>> {
    let (kind, id, extra_assistant) = viewer_params(viewer);
    // SQLite 的 LIMIT -1 表示不限条数。
    let limit = limit.map_or(-1, |n| n as i64);
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM butler_memory WHERE {VISIBLE} ORDER BY updated_at DESC, id DESC LIMIT ?4"
    ))?;
    let rows = stmt.query_map(params![kind, id, extra_assistant, limit], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// 极常见、几乎不区分话题的二元组，不参与相关度打分。
const STOP_BIGRAMS: [&str; 24] = [
    "我们", "你们", "他们", "这个", "那个", "一下", "可以", "什么", "怎么", "没有", "就是", "还是",
    "一个", "不是", "现在", "已经", "因为", "所以", "如果", "但是", "然后", "这样", "一些", "知道",
];

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

/// 检索词：中文按相邻两字切分（单独一个汉字时保留单字），字母数字按词（至少两个字符），统一小写。
/// 中文没有空格分词，二元组能让“回复偏好”命中“回答要简短”这类不完全相同的说法里共有的部分。
pub fn terms(text: &str) -> Vec<String> {
    fn flush_cjk(run: &mut Vec<char>, out: &mut BTreeSet<String>) {
        if run.len() == 1 {
            out.insert(run[0].to_string());
        } else {
            for pair in run.windows(2) {
                let bigram: String = pair.iter().collect();
                if !STOP_BIGRAMS.contains(&bigram.as_str()) {
                    out.insert(bigram);
                }
            }
        }
        run.clear();
    }
    fn flush_word(word: &mut String, out: &mut BTreeSet<String>) {
        if word.chars().count() >= 2 {
            out.insert(std::mem::take(word));
        }
        word.clear();
    }
    let mut out = BTreeSet::new();
    let mut run = Vec::new();
    let mut word = String::new();
    for ch in text.to_lowercase().chars() {
        if is_cjk(ch) {
            flush_word(&mut word, &mut out);
            run.push(ch);
        } else if ch.is_alphanumeric() {
            flush_cjk(&mut run, &mut out);
            word.push(ch);
        } else {
            flush_cjk(&mut run, &mut out);
            flush_word(&mut word, &mut out);
        }
    }
    flush_cjk(&mut run, &mut out);
    flush_word(&mut word, &mut out);
    out.into_iter().collect()
}

/// 相关度打分：记忆正文包含了多少个不同的检索词。
/// 所有检索词编进一个自动机，每条记忆只扫一遍正文，耗时只和记忆总字数有关、与检索词个数无关——
/// 每轮附带用整条用户消息切词，贴一大段文字时可能有上千个词，逐词查找会随记忆条数成倍变慢。
struct Matcher {
    automaton: aho_corasick::AhoCorasick,
}

impl Matcher {
    fn new(text: &str) -> Result<Matcher> {
        let terms = terms(text);
        let automaton = aho_corasick::AhoCorasick::new(&terms)
            .with_context(|| format!("记忆检索词（{} 个）无法建立匹配器", terms.len()))?;
        Ok(Matcher { automaton })
    }

    fn score(&self, content: &str) -> usize {
        if self.automaton.patterns_len() == 0 {
            return 0;
        }
        // 重叠匹配：相邻二元组（“回复”“复偏”）共用一个字，都要计入。
        let mut hits: Vec<_> = self.automaton.find_overlapping_iter(&content.to_lowercase()).map(|m| m.pattern()).collect();
        hits.sort_unstable();
        hits.dedup();
        hits.len()
    }
}

/// 按相关度（相同时按最近更新）排序；`require_match` 时去掉完全不相关的记录。
fn rank(memories: Vec<Memory>, matcher: &Matcher, require_match: bool) -> Vec<Memory> {
    // memories 已按最近更新排列，稳定排序保留这个次序。
    let mut scored: Vec<(usize, Memory)> = memories.into_iter().map(|m| (matcher.score(&m.content), m)).collect();
    if require_match {
        scored.retain(|(s, _)| *s > 0);
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().map(|(_, m)| m).collect()
}

/// 模型按关键词查找：在全部可见记忆里按相关度排序（再旧、再久没改过的也能查到）；无关键词时列出最近的记忆。
/// 最多 RECALL_LIMIT 条。
pub fn recall(conn: &Connection, viewer: Viewer, query: &str) -> Result<Vec<Memory>> {
    let query = query.trim();
    ensure!(query.chars().count() <= MAX_QUERY_CHARS, "记忆查询最多 {MAX_QUERY_CHARS} 字");
    if query.is_empty() {
        return recent(conn, viewer, Some(RECALL_LIMIT));
    }
    let mut ranked = rank(recent(conn, viewer, None)?, &Matcher::new(query)?, true);
    ranked.truncate(RECALL_LIMIT);
    Ok(ranked)
}

/// 按顺序放入预算：放不下的较长记录跳过，后面较短的仍可放入。`used` 为已占用的字数。
fn fill(ranked: Vec<Memory>, budget: usize, mut used: usize) -> Vec<Memory> {
    let mut picked = Vec::new();
    for memory in ranked {
        let size = memory.content.chars().count();
        if used + size > budget {
            continue;
        }
        used += size;
        picked.push(memory);
    }
    picked
}

/// 参与每轮附带规划的记忆：viewer 可见的全部记忆，按最近更新排列。
/// 不按条数截断：早期、很久没改过的记忆与本轮相关时同样要能被附带。
pub fn all_by_recency(conn: &Connection, viewer: Viewer) -> Result<Vec<Memory>> {
    recent(conn, viewer, None)
}

/// 模型在这次要发出的历史里已经看到的记忆：附带过的记忆块（含压缩检查点里的），以及记忆工具返回给它的结果。
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Injected {
    /// 历史里有首次附带（按相关度在预算内挑的一批，不保证是全部）；没有时本轮做一次首次附带。
    pub initial: bool,
    /// 最近一次附带的时间（毫秒）；之后新建或更新的记忆算新增。
    pub as_of: i64,
    /// 每条记忆模型看到的最新版本；键为记忆稳定 UUID（兼容旧历史里的数字编号）；None 表示已经知道它被删除。
    pub revisions: HashMap<String, Option<i64>>,
    /// 历史里对应键最后一次展示的单行正文，用于识别旧历史里本地行号撞车或跨设备旧行号。
    pub last_contents: HashMap<String, String>,
}

impl Injected {
    /// 记下模型看到的一条记忆。标识不复用、版本只增，所以删除优先、否则取较大的版本，与在历史里出现的先后无关。
    pub fn saw(&mut self, key: impl Into<String>, revision: Option<i64>) {
        let key = key.into();
        let merged = match (self.revisions.get(&key), revision) {
            (Some(None), _) | (_, None) => None,
            (Some(Some(old)), Some(new)) => Some((*old).max(new)),
            (None, Some(new)) => Some(new),
        };
        self.revisions.insert(key, merged);
    }
}

/// 本轮要附带的记忆变化。
#[derive(Debug, Default, PartialEq)]
pub struct Delta {
    /// 历史里没有首次附带（会话首轮，或早期内容被压缩、换了分支且检查点里也没有），本轮是首次附带。
    /// 首次附带只是预算内最相关的一批，放不下的计入 `omitted`。
    pub initial: bool,
    /// 首次附带或补带的记忆。
    pub listed: Vec<Memory>,
    /// 版本变了的记忆，替换历史里的旧版本。
    pub updated: Vec<Memory>,
    /// 历史里看到过、现在已删除或不再可见的记忆标识。
    pub removed: Vec<String>,
    /// 可见但到这一轮仍没有附带过的条数。
    pub omitted: usize,
}

impl Delta {
    pub fn is_empty(&self) -> bool {
        self.listed.is_empty() && self.updated.is_empty() && self.removed.is_empty()
    }
}

fn single_line(content: &str) -> String {
    content.replace('\n', " ")
}

fn is_legacy_numeric_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit())
}

/// 规划本轮附带哪些记忆。模型已经看到且没有变化的不再重复，历史里的内容保持不动（缓存前缀稳定）。
///
/// 总是附带：更新过的（不占预算，必须替换旧版本）、已删除或不再可见的。此外：
/// - 历史里没有首次附带：还没看到过的记忆按相关度、再按最近更新放入预算（首次附带，放不下的不附带）。
/// - 否则只放入上次附带之后新建或更新的，以及与本轮相关但还没看到过的。
///
/// `memories` 为可见的全部记忆、按最近更新排列（[`all_by_recency`]），据此判断历史里看到过的记忆是否已删除或不再可见。
pub fn plan(memories: Vec<Memory>, text: &str, injected: &Injected, budget: usize) -> Result<Delta> {
    plan_with_budgets(memories, text, injected, budget, None)
}

/// 群成员规划：本群与全局记忆共享 `budget`，助手个人记忆使用独立的 `private_budget`，互不挤压。
pub fn plan_with_private_budget(
    memories: Vec<Memory>,
    text: &str,
    injected: &Injected,
    budget: usize,
    private_budget: usize,
) -> Result<Delta> {
    plan_with_budgets(memories, text, injected, budget, Some(private_budget))
}

fn plan_with_budgets(
    memories: Vec<Memory>,
    text: &str,
    injected: &Injected,
    budget: usize,
    private_budget: Option<usize>,
) -> Result<Delta> {
    let total = memories.len();
    let mut matched_keys: HashSet<String> = HashSet::new();
    let (mut updated, mut fresh, mut unseen, mut unchanged) = (Vec::new(), Vec::new(), Vec::new(), 0usize);
    let mut pending: Vec<Memory> = Vec::new();
    for memory in memories {
        let handle = memory.handle();
        let line = single_line(&memory.content);
        if let Some(seen_rev) = injected.revisions.get(&handle) {
            matched_keys.insert(handle.clone());
            match seen_rev {
                None => updated.push(memory),
                Some(_) if injected.last_contents.get(&handle).is_some_and(|t| *t != line) => {
                    updated.push(memory)
                }
                Some(revision) if memory.revision > *revision => updated.push(memory),
                Some(_) => unchanged += 1,
            }
            continue;
        }
        // 兼容升级前的数字编号历史：同设备未变更的记录继续按旧编号视为已见，避免升级后重发。
        let legacy = memory.id.to_string();
        if legacy != handle {
            if let Some(Some(revision)) = injected.revisions.get(&legacy) {
                if memory.revision <= *revision
                    && injected.last_contents.get(&legacy).map_or(true, |t| *t == line)
                {
                    matched_keys.insert(legacy);
                    unchanged += 1;
                    continue;
                }
            }
        }
        pending.push(memory);
    }
    // 跨设备同步过来的旧数字编号历史：旧行号将在 removed 退役，这里按正文认出对应记忆并立即以稳定 UUID 补发。
    let unmatched_legacy_contents: HashSet<&str> = injected
        .revisions
        .iter()
        .filter(|(key, rev)| rev.is_some() && is_legacy_numeric_key(key) && !matched_keys.contains(key.as_str()))
        .filter_map(|(key, _)| injected.last_contents.get(key).map(String::as_str))
        .collect();
    for memory in pending {
        let legacy = memory.id.to_string();
        let line = single_line(&memory.content);
        if injected.revisions.contains_key(&legacy) || unmatched_legacy_contents.contains(line.as_str()) {
            updated.push(memory);
        } else if !injected.initial || memory.updated_at > injected.as_of {
            fresh.push(memory);
        } else {
            unseen.push(memory);
        }
    }
    let mut removed: Vec<String> = injected
        .revisions
        .iter()
        .filter(|(key, revision)| revision.is_some() && !matched_keys.contains(key.as_str()))
        .map(|(key, _)| key.clone())
        .collect();
    removed.sort_unstable();
    let matcher = Matcher::new(text)?;
    let listed = match private_budget {
        None => {
            let used = updated.iter().map(|m| m.content.chars().count()).sum();
            let mut candidates = rank(fresh, &matcher, false);
            // 还没看到过的旧记忆只补带与本轮相关的。
            candidates.extend(rank(unseen, &matcher, true));
            fill(candidates, budget, used)
        }
        Some(private_budget) => {
            let (fresh_private, fresh_shared): (Vec<_>, Vec<_>) =
                fresh.into_iter().partition(|m| m.scope_type == "assistant");
            let (unseen_private, unseen_shared): (Vec<_>, Vec<_>) =
                unseen.into_iter().partition(|m| m.scope_type == "assistant");
            let used_shared: usize = updated.iter()
                .filter(|m| m.scope_type != "assistant")
                .map(|m| m.content.chars().count())
                .sum();
            let used_private: usize = updated.iter()
                .filter(|m| m.scope_type == "assistant")
                .map(|m| m.content.chars().count())
                .sum();
            let mut shared_candidates = rank(fresh_shared, &matcher, false);
            shared_candidates.extend(rank(unseen_shared, &matcher, true));
            let mut listed = fill(shared_candidates, budget, used_shared);
            let mut private_candidates = rank(fresh_private, &matcher, false);
            private_candidates.extend(rank(unseen_private, &matcher, true));
            listed.extend(fill(private_candidates, private_budget, used_private));
            listed
        }
    };
    Ok(Delta {
        initial: !injected.initial,
        omitted: total.saturating_sub(unchanged + updated.len() + listed.len()),
        listed,
        updated,
        removed,
    })
}

fn ensure_revision(memory: &Memory, revision: Option<i64>) -> Result<()> {
    if let Some(revision) = revision {
        ensure!(memory.revision == revision, "记忆 #{} 已被修改（当前版本 {}），请重新读取后再操作", memory.id, memory.revision);
    }
    Ok(())
}

/// 更正记忆内容，范围不变。`viewer` 为 None 表示用户在界面里修改（不限范围）。
/// `revision` 有值时做版本检查；`source` 为 None 时保留原来源。
pub fn update(conn: &Connection, viewer: Option<Viewer>, id: i64, revision: Option<i64>, content: &str, source: Option<Source>) -> Result<Memory> {
    let content = normalize(content)?;
    let old = match viewer {
        Some(viewer) => get(conn, viewer, id)?,
        None => get_any(conn, id)?,
    }.with_context(|| format!("记忆 #{id} 不存在或当前会话无权访问"))?;
    ensure_revision(&old, revision)?;
    let duplicate: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM butler_memory WHERE scope_type=?1 AND scope_id IS ?2 AND content=?3 AND id<>?4)",
        params![old.scope_type, old.scope_id, content, id], |r| r.get(0),
    )?;
    ensure!(!duplicate, "同一范围已有内容相同的记忆，请保留已有记录并删除这条");
    let (message, group, seq) = match source {
        Some(source) => source_columns(Some(source)),
        None => (old.source_message_id, old.source_group_id, old.source_group_seq),
    };
    let changed = conn.execute(
        "UPDATE butler_memory SET content=?3, source_message_id=?4, source_group_id=?5, source_group_seq=?6,
            origin='user_turn', revision=revision+1, updated_at=?7 WHERE id=?1 AND revision=?2",
        params![id, old.revision, content, message, group, seq, now()],
    )?;
    ensure!(changed == 1, "记忆 #{id} 已被修改或删除，请重新读取");
    // 保留旧来源并追加新来源，避免更正后丢掉历史出处。
    if let Some(old_src) = old.source() {
        let _ = add_source(conn, id, old_src)?;
    }
    if let Some(new_src) = source {
        let _ = add_source(conn, id, new_src)?;
    }
    get_any(conn, id)?.context("修改后的记忆读取失败")
}

/// 删除记忆。`false` 表示不存在或当前会话无权访问（不区分两者）。
pub fn forget(conn: &Connection, viewer: Option<Viewer>, id: i64, revision: Option<i64>) -> Result<bool> {
    let old = match viewer {
        Some(viewer) => get(conn, viewer, id)?,
        None => get_any(conn, id)?,
    };
    let Some(old) = old else { return Ok(false) };
    ensure_revision(&old, revision)?;
    Ok(conn.execute("DELETE FROM butler_memory WHERE id=?1 AND revision=?2", params![id, old.revision])? == 1)
}

#[cfg(test)]
#[path = "butler_memory_tests.rs"]
mod tests;
