use super::butler_transaction::{immediate, is_busy, retry_busy};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

#[cfg(test)]
#[path = "butler_peer_tests.rs"]
mod tests;

pub fn schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS butler_peer_exchange(
        id INTEGER PRIMARY KEY, root INTEGER NOT NULL, owner INTEGER NOT NULL, target INTEGER NOT NULL,
        sender TEXT NOT NULL, recipient TEXT NOT NULL, request_key TEXT NOT NULL,
        body TEXT NOT NULL, state TEXT NOT NULL, input_id INTEGER, reply TEXT, error TEXT,
        round_no INTEGER NOT NULL, max_rounds INTEGER NOT NULL, stop_requested INTEGER NOT NULL DEFAULT 0,
        UNIQUE(root, request_key),
        FOREIGN KEY(owner) REFERENCES conversation(id) ON DELETE CASCADE,
        FOREIGN KEY(target) REFERENCES conversation(id) ON DELETE CASCADE);
        CREATE INDEX IF NOT EXISTS idx_butler_peer_active ON butler_peer_exchange(state,id);
        CREATE INDEX IF NOT EXISTS idx_butler_peer_input ON butler_peer_exchange(input_id);")?;
    conn.execute_batch("CREATE TABLE IF NOT EXISTS butler_peer_stop(
        root INTEGER PRIMARY KEY, conversation_id INTEGER NOT NULL, reason TEXT NOT NULL,
        created_time TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP)")?;
    // 用户要求执行助手直接汇报时，答复以该助手名义展示给用户，发起方不再转述。
    let has_report_column: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('butler_peer_exchange') WHERE name='report_to_user')",
        [], |r| r.get(0))?;
    if !has_report_column {
        conn.execute_batch("ALTER TABLE butler_peer_exchange ADD COLUMN report_to_user INTEGER NOT NULL DEFAULT 0")?;
    }
    // 失败/停止回执：NULL 不需要；pending 待送；sending 投递中；delivered 已送达；failed 多次投递失败
    let has_receipt_column: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('butler_peer_exchange') WHERE name='receipt_state')",
        [], |r| r.get(0))?;
    if !has_receipt_column {
        conn.execute_batch("ALTER TABLE butler_peer_exchange ADD COLUMN receipt_state TEXT")?;
    }
    let has_receipt_attempts: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('butler_peer_exchange') WHERE name='receipt_attempts')",
        [], |r| r.get(0))?;
    if !has_receipt_attempts {
        conn.execute_batch("ALTER TABLE butler_peer_exchange ADD COLUMN receipt_attempts INTEGER NOT NULL DEFAULT 0")?;
    }
    // 有界多层协作：parent 指向受托方正在处理的上级委托，depth 为层数。
    for (column, ddl) in [
        // NULL keeps the return contract of exchanges created before one-way messages.
        ("watch_completion", "ALTER TABLE butler_peer_exchange ADD COLUMN watch_completion INTEGER"),
        ("delivery_mode", "ALTER TABLE butler_peer_exchange ADD COLUMN delivery_mode TEXT NOT NULL DEFAULT 'queue'"),
        ("reply_mode", "ALTER TABLE butler_peer_exchange ADD COLUMN reply_mode TEXT NOT NULL DEFAULT 'queue'"),
        ("reply_key", "ALTER TABLE butler_peer_exchange ADD COLUMN reply_key TEXT"),
        ("parent", "ALTER TABLE butler_peer_exchange ADD COLUMN parent INTEGER"),
        ("depth", "ALTER TABLE butler_peer_exchange ADD COLUMN depth INTEGER NOT NULL DEFAULT 1"),
        // 整条协作链（同一项工作）的标识：轮数预算和停止都按链计算；独立任务发起的协作挂到派出该任务的工作上。
        ("chain", "ALTER TABLE butler_peer_exchange ADD COLUMN chain INTEGER"),
        // 停止时实际打断了什么、哪些无法确认已停止，供回执与界面如实说明。
        ("stop_note", "ALTER TABLE butler_peer_exchange ADD COLUMN stop_note TEXT"),
    ] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('butler_peer_exchange') WHERE name=?1)",
            [column], |r| r.get(0))?;
        if !exists {
            conn.execute_batch(ddl)?;
        }
    }
    conn.execute_batch("UPDATE butler_peer_exchange SET chain=root WHERE chain IS NULL;
        CREATE INDEX IF NOT EXISTS idx_butler_peer_parent ON butler_peer_exchange(parent);
        CREATE INDEX IF NOT EXISTS idx_butler_peer_chain ON butler_peer_exchange(chain);
        -- 独立任务属于哪项工作（派出它的那一轮所在的协作链），以及它是否是某个任务的关联后续执行。
        CREATE TABLE IF NOT EXISTS butler_task_link(
            task_conversation_id INTEGER PRIMARY KEY, chain INTEGER NOT NULL, followup_of INTEGER,
            created_time TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
        CREATE INDEX IF NOT EXISTS idx_butler_task_link_chain ON butler_task_link(chain);")?;
    super::butler_work::schema(conn)?;
    super::butler_timeline::schema(conn)?;
    conn.execute_batch("CREATE INDEX IF NOT EXISTS idx_butler_peer_received_anchor
        ON butler_peer_post(conversation_id,anchor) WHERE outgoing=0")
}

#[derive(Clone, Debug, Serialize)]
pub struct Exchange {
    pub delivery_mode: DeliveryMode,
    pub reply_mode: DeliveryMode,
    pub id: i64,
    pub root: i64,
    pub owner: i64,
    pub target: i64,
    pub sender: String,
    pub recipient: String,
    pub body: String,
    pub state: String,
    pub input_id: Option<i64>,
    pub reply: Option<String>,
    pub error: Option<String>,
    pub round_no: i64,
    pub max_rounds: i64,
    pub stop_requested: bool,
    /// 答复面向用户：受托助手在自己的会话里以自身身份交付或提问，发起方不再转述。
    /// false 表示内部协作，答复只作为发起方继续工作的资料。
    pub report_to_user: bool,
    pub receipt_state: Option<String>,
    /// 受托方发起本协作时正在处理的上级委托（多层协作）。
    pub parent: Option<i64>,
    pub depth: i64,
    /// 所属工作（协作链）标识。
    pub chain: i64,
    pub stop_note: Option<String>,
    pub watch_completion: Option<bool>,
    pub reply_key: Option<String>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    #[default]
    Queue,
    Steer,
    Interrupt,
}

impl DeliveryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Steer => "steer",
            Self::Interrupt => "interrupt",
        }
    }
    fn read_column(row: &Row<'_>, index: usize) -> rusqlite::Result<Self> {
        match row.get_ref(index)?.as_str()? {
            "queue" => Ok(Self::Queue),
            "steer" => Ok(Self::Steer),
            "interrupt" => Ok(Self::Interrupt),
            other => Err(rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text,
                format!("未知协作投递方式 {other}").into())),
        }
    }
}
impl Exchange {
    pub fn delivery(&self) -> (i64, DeliveryMode) {
        if self.state == "returning" {
            (self.owner, self.reply_mode)
        } else {
            (self.target, self.delivery_mode)
        }
    }
}
const SELECT: &str = "SELECT id,root,owner,target,sender,recipient,body,state,input_id,reply,error,round_no,max_rounds,stop_requested,report_to_user,receipt_state,parent,depth,coalesce(chain,root),stop_note,watch_completion,reply_key,delivery_mode,reply_mode FROM butler_peer_exchange";
/// 仍在进行、尚未交付的协作状态。
const ACTIVE: &str = "('queued','sending','waiting','returning','reply_sending')";
/// 协作链最多层数：总管家→甲→乙→丙。
pub const MAX_DEPTH: i64 = 3;
/// 接收方答复所在的消息（`settle` 记录在时间线上），供回送时附上引用句柄。
pub fn reply_message_id(conn: &Connection, exchange: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT anchor FROM butler_peer_post WHERE exchange_id=?1 AND leg='reply' AND outgoing=1",
        [exchange],
        |r| r.get(0),
    )
    .optional()
}
fn row(r: &Row<'_>) -> rusqlite::Result<Exchange> {
    Ok(Exchange {
        id: r.get(0)?,
        root: r.get(1)?,
        owner: r.get(2)?,
        target: r.get(3)?,
        sender: r.get(4)?,
        recipient: r.get(5)?,
        body: r.get(6)?,
        state: r.get(7)?,
        input_id: r.get(8)?,
        reply: r.get(9)?,
        error: r.get(10)?,
        round_no: r.get(11)?,
        max_rounds: r.get(12)?,
        stop_requested: r.get(13)?,
        report_to_user: r.get(14)?,
        receipt_state: r.get(15)?,
        parent: r.get(16)?,
        depth: r.get(17)?,
        chain: r.get(18)?,
        stop_note: r.get(19)?,
        watch_completion: r.get(20)?,
        reply_key: r.get(21)?,
        delivery_mode: DeliveryMode::read_column(r,22)?,
        reply_mode: DeliveryMode::read_column(r,23)?,
    })
}

/// 会话当前（或某条消息之前）这一轮属于哪项工作：协作投递触发的回合沿用其 root，否则就是该用户消息本身。
pub fn current_root(conn: &Connection, conversation: i64, before: Option<i64>) -> rusqlite::Result<Option<i64>> {
    let latest: Option<(i64, Option<String>)> = conn
        .query_row(
            "SELECT id,metadata_json FROM message WHERE conversation_id=?1 AND message_type='user'
               AND (?2 IS NULL OR id<=?2) ORDER BY id DESC LIMIT 1",
            params![conversation, before],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(latest.map(|(id, meta)| {
        let meta = meta
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .unwrap_or_default();
        if meta["origin"] == "butler_peer" { meta["root"].as_i64().unwrap_or(id) } else { id }
    }))
}

/// 会话当前这一轮在做哪项工作：root 为所属一轮；exchange 为受托处理的那项协作
/// （请求方向即该协作；答复/回执方向是接收方继续处理的上级协作；None 表示会话自己发起的工作）。
#[derive(Debug, Clone, PartialEq)]
pub struct TurnWork {
    pub root: i64,
    pub exchange: Option<i64>,
}

pub fn turn_work(conn: &Connection, conversation: i64) -> rusqlite::Result<Option<TurnWork>> {
    let latest: Option<(i64, Option<String>)> = conn
        .query_row(
            "SELECT id,metadata_json FROM message WHERE conversation_id=?1 AND message_type='user' ORDER BY id DESC LIMIT 1",
            [conversation],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((id, meta)) = latest else { return Ok(None) };
    let meta = meta.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).unwrap_or_default();
    if meta["origin"] != "butler_peer" {
        return Ok(Some(TurnWork { root: id, exchange: None }));
    }
    let root = meta["root"].as_i64().unwrap_or(id);
    let Some(via) = meta["exchange_id"].as_i64() else { return Ok(Some(TurnWork { root, exchange: None })) };
    let exchange = if meta["leg"] == "request" {
        Some(via)
    } else {
        conn.query_row("SELECT parent FROM butler_peer_exchange WHERE id=?1", [via], |r| r.get::<_, Option<i64>>(0))
            .optional()?
            .flatten()
    };
    Ok(Some(TurnWork { root, exchange }))
}

/// 某项协作及其全部下级协作。
pub fn subtree(conn: &Connection, id: i64) -> rusqlite::Result<Vec<Exchange>> {
    conn.prepare(&format!(
        "WITH RECURSIVE sub(id) AS (SELECT ?1 UNION SELECT e.id FROM butler_peer_exchange e JOIN sub ON e.parent=sub.id)
         {SELECT} WHERE id IN (SELECT id FROM sub) ORDER BY id"
    ))?
    .query_map([id], row)?
    .collect()
}

/// 停止一项协作及其下级（不影响同一轮里并行的其他协作）。返回涉及的协作 ID。
pub fn stop_subtree(conn: &Connection, id: i64) -> rusqlite::Result<Vec<i64>> {
    let ids: Vec<i64> = subtree(conn, id)?.into_iter().map(|e| e.id).collect();
    super::butler_work::stop_exchange_followups(conn, &ids)?;
    for id in &ids {
        stop_rows(conn, "id=?1", *id)?;
    }
    Ok(ids)
}

/// 某一轮（root）所属的工作链：已有协作沿用其链；独立任务里的新一轮挂到派出该任务的工作上。
pub fn chain_of(conn: &Connection, root: i64, owner: i64) -> rusqlite::Result<i64> {
    if let Some(chain) = conn
        .query_row("SELECT coalesce(chain,root) FROM butler_peer_exchange WHERE root=?1 LIMIT 1", [root], |r| r.get(0))
        .optional()?
    {
        return Ok(chain);
    }
    Ok(conn
        .query_row("SELECT chain FROM butler_task_link WHERE task_conversation_id=?1", [owner], |r| r.get(0))
        .optional()?
        .unwrap_or(root))
}

fn has_external_channel_turn_context(content: &str, channel: &str) -> bool {
    let Some(ctx) = crate::utils::turn_context::context(content) else {
        return false;
    };
    let expected = format!("channel={channel}");
    crate::utils::turn_context::elements(ctx, "external_channel_input")
        .into_iter()
        .any(|element| element.lines().any(|line| line.trim() == expected))
}

fn is_external_channel_message(conn: &Connection, message_id: i64, channel: &str) -> rusqlite::Result<bool> {
    if super::butler_group::table_exists(conn, "external_channel_message_link")? {
        let linked: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM external_channel_message_link
             WHERE channel=?1 AND direction='inbound' AND local_message_id=?2)",
            params![channel, message_id],
            |r| r.get(0),
        )?;
        if linked {
            return Ok(true);
        }
    }
    let content: Option<String> = conn
        .query_row("SELECT content FROM message WHERE id=?1", [message_id], |r| r.get(0))
        .optional()?;
    Ok(content.as_deref().is_some_and(|text| has_external_channel_turn_context(text, channel)))
}

/// 判断某条工作链（起点消息 ID）是否来源于飞书等外部单通道（用户在飞书只能与总管家沟通）。
/// 若起点是总管家主会话里的内部回调消息（`origin="internal"`，例如任务回流后的第二步派工），
/// 则向上追溯该会话最近一条非内部用户消息，按真实人类输入判断来源。
pub fn is_feishu_originated_chain(conn: &Connection, chain: i64) -> rusqlite::Result<bool> {
    if is_external_channel_message(conn, chain, "feishu")? {
        return Ok(true);
    }
    let row: Option<(i64, Option<String>)> = conn
        .query_row(
            "SELECT conversation_id, metadata_json FROM message WHERE id=?1",
            [chain],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((conversation_id, meta)) = row else {
        return Ok(false);
    };
    let origin = meta
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|value| value["origin"].as_str().map(str::to_owned));
    if origin.as_deref() != Some("internal") {
        return Ok(false);
    }
    let previous_human: Option<i64> = conn
        .query_row(
            "SELECT id FROM message
             WHERE conversation_id=?1 AND message_type='user' AND id<?2
               AND coalesce(CASE WHEN json_valid(metadata_json) THEN json_extract(metadata_json,'$.origin') END,'')
                   NOT IN ('internal','butler_peer','scheduled_task','butler_proactive')
             ORDER BY id DESC LIMIT 1",
            params![conversation_id, chain],
            |r| r.get(0),
        )
        .optional()?;
    match previous_human {
        Some(id) => is_external_channel_message(conn, id, "feishu"),
        None => Ok(false),
    }
}

/// 判断独立任务所属工作链是否来源于飞书。
pub fn is_task_feishu_originated(conn: &Connection, task_conversation_id: i64) -> rusqlite::Result<bool> {
    if !super::butler_group::table_exists(conn, "butler_task_link")? {
        return Ok(false);
    }
    let Some((chain, _)) = task_link(conn, task_conversation_id)? else {
        return Ok(false);
    };
    is_feishu_originated_chain(conn, chain)
}

/// 若当前会话是正在执行飞书来源委托的联系人（`butler_contact`），阻止直接调用 `ask_user_question`，
/// 要求把需要确认的问题写回给发起方/总管家，由总管家在飞书向用户确认。
pub fn feishu_contact_question_block_reason(
    conn: &Connection,
    conversation_id: i64,
) -> rusqlite::Result<Option<&'static str>> {
    let kind: Option<String> = conn
        .query_row("SELECT conversation_kind FROM conversation WHERE id=?1", [conversation_id], |r| r.get(0))
        .optional()?;
    if kind.as_deref() != Some("butler_contact") {
        return Ok(None);
    }
    let latest: Option<Option<String>> = conn
        .query_row(
            "SELECT metadata_json FROM message WHERE conversation_id=?1 AND message_type='user' ORDER BY id DESC LIMIT 1",
            [conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(meta) = latest.flatten().and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok()) else {
        return Ok(None);
    };
    if meta["origin"] != "butler_peer" || meta["audience"] != "peer" {
        return Ok(None);
    }
    let chain = if let Some(exchange_id) = meta["exchange_id"].as_i64() {
        if super::butler_group::table_exists(conn, "butler_peer_exchange")? {
            conn.query_row("SELECT coalesce(chain,root) FROM butler_peer_exchange WHERE id=?1", [exchange_id], |r| r.get::<_, i64>(0))
                .optional()?
        } else {
            None
        }
    } else {
        None
    }
    .or_else(|| meta["root"].as_i64());
    if chain.is_some_and(|c| is_feishu_originated_chain(conn, c).unwrap_or(false)) {
        return Ok(Some(
            "当前工作由用户通过飞书发起，用户无法在此联系人会话中回答你的提问。请不要调用 ask_user_question，直接把需要用户确认的问题写在回复中交回给发起方/总管家，由总管家在飞书向用户确认。",
        ));
    }
    Ok(None)
}

/// 查找正在执行飞书来源工作的受托会话（`butler_task` 或 `butler_contact`）对应的总管家主会话与执行助手 ID，
/// 供高危权限审批卡片借用主会话的飞书目标发给用户（同时不污染受托会话自身的外部链接）。
pub fn feishu_delegation_parent(
    conn: &Connection,
    conversation_id: i64,
) -> rusqlite::Result<Option<(i64, Option<i64>)>> {
    let row: Option<(String, Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT conversation_kind, parent_butler_conversation_id, assistant_id FROM conversation WHERE id=?1",
            [conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((kind, parent_butler, assistant_id)) = row else {
        return Ok(None);
    };
    match kind.as_str() {
        "butler_task" => {
            if !is_task_feishu_originated(conn, conversation_id)? {
                return Ok(None);
            }
            Ok(parent_butler.map(|main_id| (main_id, assistant_id)))
        }
        "butler_contact" => {
            let latest: Option<Option<String>> = conn
                .query_row(
                    "SELECT metadata_json FROM message WHERE conversation_id=?1 AND message_type='user' ORDER BY id DESC LIMIT 1",
                    [conversation_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(meta) = latest.flatten().and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok()) else {
                return Ok(None);
            };
            if meta["origin"] != "butler_peer" {
                return Ok(None);
            }
            let chain = if let Some(exchange_id) = meta["exchange_id"].as_i64() {
                if super::butler_group::table_exists(conn, "butler_peer_exchange")? {
                    conn.query_row("SELECT coalesce(chain,root) FROM butler_peer_exchange WHERE id=?1", [exchange_id], |r| r.get::<_, i64>(0))
                        .optional()?
                } else {
                    None
                }
            } else {
                None
            }
            .or_else(|| meta["root"].as_i64());
            let Some(chain) = chain else {
                return Ok(None);
            };
            if !is_feishu_originated_chain(conn, chain)? {
                return Ok(None);
            }
            let main_id: Option<i64> = conn
                .query_row(
                    "SELECT m.conversation_id FROM message m JOIN conversation c ON c.id=m.conversation_id
                     WHERE m.id=?1 AND c.conversation_kind='butler_main'",
                    [chain],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(main_id.map(|id| (id, assistant_id)))
        }
        _ => Ok(None),
    }
}

/// 记录独立任务所属的工作（派出它时所在的协作链）及其关联的原任务（续接执行时）。
pub fn link_task(conn: &Connection, task: i64, chain: i64, followup_of: Option<i64>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO butler_task_link(task_conversation_id,chain,followup_of) VALUES (?1,?2,?3)
         ON CONFLICT(task_conversation_id) DO NOTHING",
        params![task, chain, followup_of],
    )?;
    Ok(())
}

pub fn task_link(conn: &Connection, task: i64) -> rusqlite::Result<Option<(i64, Option<i64>)>> {
    conn.query_row(
        "SELECT chain,followup_of FROM butler_task_link WHERE task_conversation_id=?1",
        [task],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

/// 属于该工作链的独立任务。
pub fn linked_tasks(conn: &Connection, chain: i64) -> rusqlite::Result<Vec<i64>> {
    conn.prepare("SELECT task_conversation_id FROM butler_task_link WHERE chain=?1 ORDER BY task_conversation_id")?
        .query_map([chain], |r| r.get(0))?
        .collect()
}

/// 该工作链涉及的各轮 root（含链本身），用于判断某个会话当前这一轮是否属于这项工作。
pub fn chain_roots(conn: &Connection, chain: i64) -> rusqlite::Result<Vec<i64>> {
    let mut roots: Vec<i64> = conn
        .prepare("SELECT DISTINCT root FROM butler_peer_exchange WHERE coalesce(chain,root)=?1")?
        .query_map([chain], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if !roots.contains(&chain) {
        roots.push(chain);
    }
    Ok(roots)
}

/// 工作链涉及的会话（发起方与接收方）。
pub fn chain_conversations(conn: &Connection, chain: i64) -> rusqlite::Result<Vec<i64>> {
    conn.prepare("SELECT owner FROM butler_peer_exchange WHERE coalesce(chain,root)=?1
                  UNION SELECT target FROM butler_peer_exchange WHERE coalesce(chain,root)=?1")?
        .query_map([chain], |r| r.get(0))?
        .collect()
}

fn assistant_of(conn: &Connection, conversation: i64) -> rusqlite::Result<Option<i64>> {
    Ok(conn
        .query_row("SELECT assistant_id FROM conversation WHERE id=?1", [conversation], |r| r.get::<_, Option<i64>>(0))
        .optional()?
        .flatten())
}

fn read(conn: &Connection, id: i64) -> rusqlite::Result<Exchange> {
    conn.query_row(&format!("{SELECT} WHERE id=?1"), [id], row)
}

pub fn get(conn: &Connection, id: i64) -> rusqlite::Result<Option<Exchange>> {
    read(conn, id).optional()
}
pub fn pending_exchanges(conn: &Connection) -> rusqlite::Result<Vec<Exchange>> {
    let mut stmt = conn.prepare(&format!("{SELECT} WHERE state IN ('queued','waiting','returning') ORDER BY id"))?;
    let rows = stmt.query_map([], row)?;
    rows.collect()
}

pub const ROUND_BLOCK: i64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("协作链 #{chain} 已达到 {limit} 轮")]
pub struct RoundLimit {
    pub chain: i64,
    pub limit: i64,
}

#[derive(Clone, Copy)]
pub struct NewRequest<'a> {
    pub delivery_mode: DeliveryMode,
    pub owner: i64,
    pub target: i64,
    pub sender: &'a str,
    pub recipient: &'a str,
    pub key: &'a str,
    pub body: &'a str,
    pub limit: i64,
    pub tool_message_id: Option<i64>,
    /// None 按默认规则：用户或助手自主发起的委托由受托助手向用户交付；
    /// 受托期间为完成上级委托而请求的协助、独立任务请来的协助默认是内部协作。
    pub report_to_user: Option<bool>,
    pub watch_completion: Option<bool>,
}

pub fn enqueue(conn: &mut Connection, req: NewRequest<'_>) -> anyhow::Result<Exchange> {
    enqueue_reviewed(conn, req, None)
}

/// A completion message and the optional watcher use the same return leg. Only the
/// original receiving conversation may publish it, including after a user interjection.
pub fn notify_sender(conn: &mut Connection, id: i64, current: i64, recipient_id: i64, key: &str, body: &str, anchor: Option<i64>, mode: DeliveryMode) -> anyhow::Result<Exchange> {
    retry_busy(conn, || notify_sender_once(conn, id, current, recipient_id, key, body, anchor, mode))
}

fn notify_sender_once(conn: &Connection, id: i64, current: i64, recipient_id: i64, key: &str, body: &str, anchor: Option<i64>, mode: DeliveryMode) -> anyhow::Result<Exchange> {
    let tx = immediate(conn)?;
    let ex = read(&tx, id)?;
    anyhow::ensure!(ex.target == current && assistant_of(&tx, ex.owner)? == Some(recipient_id),
        "消息 #{id} 的收件会话或原发件人不匹配");
    anyhow::ensure!(!ex.stop_requested, "消息 #{id} 的工作已停止");
    if ex.reply_key.as_deref() == Some(key) {
        anyhow::ensure!(ex.reply.as_deref() == Some(body) && ex.reply_mode == mode, "同一 request_id 已用于不同回信");
        anyhow::ensure!(ex.state != "failed", "消息 #{id} 回信投递失败：{}", ex.error.as_deref().unwrap_or("投递记录缺少原因"));
        return Ok(ex);
    }
    super::butler_control::ensure_delegation(&tx, current)?;
    if let Some(anchor) = anchor {
        let newer: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM message WHERE conversation_id=?1 AND message_type='user' AND id>?2)",
            params![current, anchor], |r| r.get(0))?;
        anyhow::ensure!(!newer, "发信回合已结束");
    }
    anyhow::ensure!(ex.input_id.is_some(), "消息 #{id} 尚未送达");
    super::butler_goal::assert_message_current(&tx, current, ex.input_id)?;
    if ex.reply_key.is_none() && ex.reply.is_some() && matches!(ex.state.as_str(), "returning" | "reply_sending" | "delivered") {
        // The background watcher already claimed this completion.
        anyhow::ensure!(ex.reply.as_deref() == Some(body), "消息 #{id} 的完成提醒已登记；请将补充内容作为新消息发送");
        return Ok(ex);
    }
    anyhow::ensure!(ex.reply.is_none() && matches!(ex.state.as_str(), "waiting" | "delivered"), "消息 #{id} 已有结果或已结束");
    tx.execute("UPDATE butler_peer_exchange SET state='returning',reply=?2,reply_key=?3,reply_mode=?4 WHERE id=?1", params![id,body,key,mode.as_str()])?;
    let anchor = match anchor {
        Some(id) => id,
        None => tx.query_row("SELECT max(id) FROM message WHERE conversation_id=?1", [current], |r| r.get(0))?,
    };
    // The tool call positions the outgoing note in chat. It is not a final response
    // message that preview_message may read as the answer.
    super::butler_timeline::record(&tx, id, current, "manual_reply", true, anchor)?;
    let result = read(&tx, id)?;
    tx.commit()?;
    Ok(result)
}

pub fn enqueue_reviewed(conn: &mut Connection, req: NewRequest<'_>, approved: Option<RoundLimit>) -> anyhow::Result<Exchange> {
    anyhow::ensure!(req.owner != req.target, "不能向同一个联系人派发协作请求");
    retry_busy(conn, || enqueue_once(conn, req, approved))
}

fn enqueue_once(conn: &Connection, req: NewRequest<'_>, approved: Option<RoundLimit>) -> anyhow::Result<Exchange> {
    let tx = immediate(conn)?;
    super::butler_control::ensure_delegation(&tx, req.owner)?;
    let (turn, meta): (i64, Option<String>) = tx.query_row(
        "SELECT id,metadata_json FROM message WHERE conversation_id=?1 AND message_type='user'
           AND (?2 IS NULL OR id<=?2) ORDER BY id DESC LIMIT 1",
        params![req.owner, req.tool_message_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let meta =
        meta.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).unwrap_or_default();
    // 当前回合由协作消息触发时，新请求属于同一条协作链：请求方向的上级就是这条请求；
    // 答复/回执方向沿用受托方当时正在处理的上级委托。
    let (root, parent) = if meta["origin"] == "butler_peer" {
        let root = meta["root"].as_i64().ok_or_else(|| anyhow::anyhow!("协作消息缺少 root"))?;
        let via = meta["exchange_id"]
            .as_i64()
            .ok_or_else(|| anyhow::anyhow!("协作消息缺少 exchange_id"))?;
        let parent = match meta["leg"].as_str() {
            Some("request") => Some(via),
            Some("reply" | "receipt") => tx
                .query_row("SELECT parent FROM butler_peer_exchange WHERE id=?1", [via], |r| {
                    r.get::<_, Option<i64>>(0)
                })
                .optional()?
                .flatten(),
            other => anyhow::bail!("未知协作消息方向 {other:?}"),
        };
        (root, parent.map(|id| read(&tx, id)).transpose()?)
    } else {
        (turn, None)
    };
    // Ordinary messages to the sender are new messages within the same work.
    // Return to its actual conversation (it may have sent from an independent task).
    let mut req = req;
    let mut return_note = false;
    if let Some(incoming) = &parent {
        let target_id = assistant_of(&tx, req.target)?;
        return_note = req.watch_completion == Some(false) && incoming.watch_completion.is_some()
            && target_id.is_some() && target_id == assistant_of(&tx, incoming.owner)?;
        if return_note { req.target = incoming.owner; }
    }
    // 独立任务请来的协助是任务的资料：最终交付由任务本身负责，默认不让协助方直接向用户交付。
    let owner_kind: Option<String> = tx
        .query_row("SELECT conversation_kind FROM conversation WHERE id=?1", [req.owner], |r| r.get(0))
        .optional()?;
    let target_kind: Option<String> = tx
        .query_row("SELECT conversation_kind FROM conversation WHERE id=?1", [req.target], |r| r.get(0))
        .optional()?;
    let owner_is_task = owner_kind.as_deref() == Some("butler_task");
    let owner_is_main = owner_kind.as_deref() == Some("butler_main");
    let target_is_main = target_kind.as_deref() == Some("butler_main");
    let chain = match &parent {
        Some(p) => p.chain,
        None => chain_of(&tx, root, req.owner)?,
    };
    // 飞书来源的工作链：用户在飞书只能与总管家沟通，发给非总管家成员的委托必须收回交付权；
    // 总管家发出时同时强制订阅完成提醒，确保结果一定回流给总管家，不会滞留在成员桌面私聊里。
    let force_sender_delivery = !target_is_main && is_feishu_originated_chain(&tx, chain)?;
    let report_to_user = if force_sender_delivery {
        false
    } else {
        req.report_to_user.unwrap_or(return_note || (parent.is_none() && !owner_is_task))
    };
    let watch_completion = if force_sender_delivery && owner_is_main {
        Some(true)
    } else {
        req.watch_completion
    };
    if let Some(old) = tx
        .query_row(
            &format!("{SELECT} WHERE root=?1 AND request_key=?2"),
            params![root, req.key],
            row,
        )
        .optional()?
    {
        anyhow::ensure!(
            old.owner == req.owner && old.target == req.target && old.body == req.body
                && old.report_to_user == report_to_user && old.delivery_mode == req.delivery_mode
                && old.watch_completion.is_none_or(|v| Some(v) == watch_completion),
            "同一 request_id 已用于不同请求"
        );
        return Ok(old);
    }
    if let Some(anchor) = req.tool_message_id {
        let superseded: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM message WHERE conversation_id=?1 AND message_type='user' AND id>?2)",
            params![req.owner,anchor], |row| row.get(0))?;
        anyhow::ensure!(!superseded, "发起工具所在回合已结束，不能代表较新的用户消息派工");
    }
    if let Some(p) = &parent {
        anyhow::ensure!(
            p.target == req.owner && !p.stop_requested && (p.state == "waiting"
                || (p.watch_completion.is_some() && matches!(p.state.as_str(), "delivered" | "returning" | "reply_sending"))),
            "所属协作 #{} 已结束或已停止，不能再为它联系其他助手；请直接说明现有结果",
            p.id
        );
        anyhow::ensure!(
            return_note || p.depth < MAX_DEPTH,
            "协作已达到 {MAX_DEPTH} 层上限，不能继续转派；请自行完成，或在答复中写明还需要谁协助"
        );
        // 循环保护按助手身份判断：协作链上已出现的助手（无论在联系人、任务还是主会话里）不能再被拉回来。
        let target_assistant = assistant_of(&tx, req.target)?;
        let mut cursor = Some(p.clone());
        while let Some(ancestor) = cursor {
            let mut seen = vec![ancestor.owner, ancestor.target];
            let same_identity = match target_assistant {
                Some(assistant) => [ancestor.owner, ancestor.target]
                    .into_iter()
                    .map(|conversation| assistant_of(&tx, conversation))
                    .collect::<rusqlite::Result<Vec<_>>>()?
                    .contains(&Some(assistant)),
                None => false,
            };
            seen.retain(|conversation| *conversation == req.target);
            anyhow::ensure!(
                return_note || (seen.is_empty() && !same_identity),
                "{} 已在本条协作链中，不能形成循环协作；需要对方补充信息时请在答复中直接提出",
                req.recipient
            );
            cursor = ancestor.parent.map(|id| read(&tx, id)).transpose()?;
        }
    }
    // 轮数预算与停止状态按整条工作链计算，不能靠切换会话或新一轮重新计数。
    let (count, limit, stopped): (i64, Option<i64>, i64) = tx.query_row(
        "SELECT count(*),max(max_rounds),count(CASE WHEN stop_requested=1 THEN 1 END)
         FROM butler_peer_exchange WHERE coalesce(chain,root)=?1",
        [chain],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let limit = limit.unwrap_or(req.limit);
    anyhow::ensure!(stopped == 0, "该协作已停止，请向用户汇报现有结果");

    let busy: bool = tx.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM butler_peer_exchange WHERE root=?1 AND target=?2 AND watch_completion IS NULL AND state IN {ACTIVE})"),
        params![root, req.target],
        |r| r.get(0),
    )?;
    anyhow::ensure!(!busy, "与该助手的上一轮仍在进行，收到回复后可继续发送");
    let depth = parent.as_ref().map_or(1, |p| if return_note { p.depth } else { p.depth + 1 });
    let boundary = RoundLimit { chain, limit };
    if let Some(grant) = approved {
        anyhow::ensure!(grant.chain == chain, "审核期间协作归属已变化");
    }
    let limit = if count < limit {
        limit
    } else if approved == Some(boundary) {
        limit.checked_add(ROUND_BLOCK).ok_or_else(|| anyhow::anyhow!("协作轮数溢出"))?
    } else {
        return Err(boundary.into());
    };
    tx.execute("INSERT INTO butler_peer_exchange(root,owner,target,sender,recipient,request_key,body,state,round_no,max_rounds,report_to_user,parent,depth,chain,watch_completion,delivery_mode)
        VALUES (?1,?2,?3,?4,?5,?6,?7,'queued',?8,?9,?10,?11,?12,?13,?14,?15)",
        params![root,req.owner,req.target,req.sender,req.recipient,req.key,req.body,count+1,limit,report_to_user,
            parent.as_ref().map(|p| p.id),depth,chain,watch_completion,req.delivery_mode.as_str()])?;
    let ex = read(&tx, tx.last_insert_rowid())?;
    let anchor = match req.tool_message_id {
        Some(id) => id,
        None => tx.query_row("SELECT max(id) FROM message WHERE conversation_id=?1", [req.owner], |r| r.get(0))?,
    };
    super::butler_timeline::record(&tx,ex.id,req.owner,"request",true,anchor)?;
    tx.commit()?;
    Ok(ex)
}

pub fn claim(conn: &Connection, ex: &Exchange) -> rusqlite::Result<bool> {
    if ex.stop_requested || !matches!(ex.state.as_str(), "queued" | "returning") {
        return Ok(false);
    }
    let (destination, next) =
        if ex.state == "queued" { (ex.target, "sending") } else { (ex.owner, "reply_sending") };
    super::butler_control::schema(conn)?;

    // 调用方先检查会话是否忙。这里只保留投递互斥和未收尾回合的顺序保护。
    // 有下级待回信时，waiting 只跟踪委托结果，不独占已空闲的收件会话。
    let waiting_for_help = open_child_exists_sql("other.id");
    Ok(conn.execute(
        &format!("UPDATE butler_peer_exchange SET state=?1 WHERE id=?2 AND state=?3 AND stop_requested=0
        AND NOT EXISTS(SELECT 1 FROM butler_task_control c WHERE c.conversation_id=?4 AND (c.paused=1 OR c.cancelled=1))
        AND (?3!='queued' OR NOT EXISTS(SELECT 1 FROM butler_task_control c WHERE c.conversation_id=butler_peer_exchange.owner AND (c.paused=1 OR c.delegation_stopped=1 OR c.cancelled=1)))
        AND NOT EXISTS (
            SELECT 1 FROM butler_peer_exchange other WHERE other.id!=?2 AND (
                (other.target=?4 AND other.state='sending')
                OR (other.owner=?4 AND (other.state='reply_sending' OR other.receipt_state='sending'))
                OR (other.target=?4 AND other.state='waiting' AND other.id IS NOT ?5
                    AND ?6='queue' AND NOT {waiting_for_help})
            ))"),
        params![next, ex.id, ex.state, destination, ex.parent, ex.delivery().1.as_str()],
    )? == 1)
}

// Link the trigger and its provenance in one transaction before the model can start work.
pub fn write_input(
    conn: &mut Connection,
    id: i64,
    leg: &str,
    conversation: i64,
    text: &str,
    model_id: i64,
    model: &str,
) -> anyhow::Result<i64> {
    retry_busy(conn, || write_input_once(conn, id, leg, conversation, text, model_id, model))
}

fn write_input_once(
    conn: &Connection,
    id: i64,
    leg: &str,
    conversation: i64,
    text: &str,
    model_id: i64,
    model: &str,
) -> anyhow::Result<i64> {
    let tx = immediate(conn)?;
    let ex = tx.query_row(&format!("{SELECT} WHERE id=?1"), [id], row)?;
    anyhow::ensure!(matches!(leg, "request" | "reply" | "receipt"), "未知投递方向 {leg}");
    if ex.watch_completion.is_some() {
        anyhow::ensure!(!ex.stop_requested, "消息 #{id} 所属工作已停止");
        let anchor = tx.query_row("SELECT anchor FROM butler_peer_post WHERE exchange_id=?1 AND leg='request' AND outgoing=1",
            [id], |r| r.get::<_, i64>(0))?;
        if let Err(error) = super::butler_goal::assert_message_current(&tx, ex.owner, Some(anchor)) {
            // 读不到目标时不能将锁冲突当作目标失效，否则会永久停止仍有效的协作。
            if is_busy(&error) { return Err(error); }
            let detail = format!("消息 #{id} 的发件目标已失效，已取消投递：{error:#}");
            tx.execute("UPDATE butler_peer_exchange SET state='stopped',stop_requested=1,error=?2,receipt_state=NULL WHERE id=?1", params![id,detail])?;
            tx.commit()?;
            anyhow::bail!(detail);
        }
    }
    let audience = audience(&tx, &ex, leg)?;
    if leg == "receipt" {
        anyhow::ensure!(
            ex.owner == conversation && ex.receipt_state.as_deref() == Some("sending"),
            "exchange={id} 回执投递已处理或归属不符"
        );
        let meta = serde_json::json!({"origin":"butler_peer","exchange_id":id,"root":ex.root,"leg":"receipt","sender_bot":ex.recipient,
            "audience":audience,"parent":ex.parent});
        let now = chrono::Utc::now();
        tx.execute("INSERT INTO message(conversation_id,message_type,content,created_time,llm_model_id,llm_model_name,
            token_count,input_token_count,output_token_count,metadata_json) VALUES (?1,'user',?2,?3,?4,?5,0,0,0,?6)",
            params![conversation,text,now,model_id,model,meta.to_string()])?;
        let message = tx.last_insert_rowid();
        tx.execute("UPDATE conversation SET updated_time=?1 WHERE id=?2", params![now, conversation])?;
        tx.execute("DELETE FROM conversation_summary WHERE conversation_id=?1", [conversation])?;
        tx.execute("UPDATE butler_peer_exchange SET receipt_state='delivered' WHERE id=?1", [id])?;
        tx.commit()?;
        return Ok(message);
    }
    let request = leg == "request";
    // Claiming and delivery are separate: controls may change while a request waits
    // for runtime admission. Never turn a queued delegation into work after stopping it.
    if request { super::butler_control::ensure_delegation(&tx, ex.owner)?; }
    super::butler_control::ensure_turn(&tx, conversation)?;

    let (expected, dest, speaker) = if request {
        ("sending", ex.target, ex.sender)
    } else {
        ("reply_sending", ex.owner, ex.recipient)
    };
    anyhow::ensure!(
        dest == conversation && ex.state == expected,
        "exchange={id} {leg} 投递已停止或归属不符"
    );
    let meta = serde_json::json!({"execution_identity":super::butler_execution::Identity::peer(ex.chain,id),"origin":"butler_peer","exchange_id":id,"root":ex.root,"leg":leg,"sender_bot":speaker,
        "audience":audience,"parent":ex.parent});
    let now = chrono::Utc::now();
    tx.execute("INSERT INTO message(conversation_id,message_type,content,created_time,llm_model_id,llm_model_name,
        token_count,input_token_count,output_token_count,metadata_json) VALUES (?1,'user',?2,?3,?4,?5,0,0,0,?6)",
        params![conversation,text,now,model_id,model,meta.to_string()])?;
    let message = tx.last_insert_rowid();
    tx.execute("UPDATE conversation SET updated_time=?1 WHERE id=?2", params![now, conversation])?;
    tx.execute("DELETE FROM conversation_summary WHERE conversation_id=?1", [conversation])?;
    tx.execute("UPDATE butler_peer_exchange SET state=?1,input_id=CASE WHEN ?2 THEN ?3 ELSE input_id END WHERE id=?4",
        params![if request && ex.watch_completion != Some(false) {"waiting"}else{"delivered"},request,message,id])?;
    super::butler_timeline::record(&tx,id,conversation,leg,false,message)?;
    tx.commit()?;
    Ok(message)
}

/// A late tool can still finish after cancellation. Its original message ID
/// cannot authorize further model calls after a priority peer input was written.
pub fn ensure_not_preempted(conn: &Connection, conversation: i64, source: i64) -> anyhow::Result<()> {
    if !super::butler_group::table_exists(conn, "butler_peer_post")? { return Ok(()); }
    let newer: Option<i64> = conn.query_row(
        "SELECT p.exchange_id FROM butler_peer_post p JOIN butler_peer_exchange e ON e.id=p.exchange_id
         WHERE p.conversation_id=?1 AND p.anchor>?2 AND p.outgoing=0
         AND ((p.leg='request' AND e.delivery_mode!='queue') OR (p.leg='reply' AND e.reply_mode!='queue'))
         ORDER BY p.anchor LIMIT 1", params![conversation,source], |r| r.get(0),
    ).optional()?;
    if let Some(id) = newer { anyhow::bail!("协作 #{id} 已插入会话 {conversation}，旧回合的工具结果不能启动续写"); }
    Ok(())
}

/// 投递消息触发的回合面向谁：user 表示接收方本轮最终回复给用户看；peer 表示只回给其他助手。
/// 请求方向取决于本协作；答复/回执方向取决于接收方当时正在处理的上级委托（没有上级就面向用户）。
pub fn audience(conn: &Connection, ex: &Exchange, leg: &str) -> rusqlite::Result<&'static str> {
    let to_user = if leg == "request" {
        ex.report_to_user
    } else if let Some(parent) = ex.parent {
        conn.query_row("SELECT report_to_user FROM butler_peer_exchange WHERE id=?1", [parent], |r| r.get(0))
            .optional()?
            .unwrap_or(true)
    } else {
        true
    };
    Ok(if to_user { "user" } else { "peer" })
}

// 领取新消息和结算旧委托必须用相同的条件。parent 仅传内部列名或绑定占位符。
fn open_child_exists_sql(parent: &str) -> String {
    format!("EXISTS(SELECT 1 FROM butler_peer_exchange child
        WHERE child.parent={parent} AND coalesce(child.watch_completion,1)
        AND (child.state IN {ACTIVE} OR child.receipt_state IN ('pending','sending')))")
}

/// 受托方为本协作向其他助手发出、尚未结束的下级协作（含待送回执）。
pub fn has_open_children(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    conn.query_row(&format!("SELECT {}", open_child_exists_sql("?1")), [id], |r| r.get(0))
}

/// 会话（如独立任务）自己发起、仍未闭环的协作。任务据此暂缓收尾，避免把“已请人协助”当成最终交付。
pub fn has_open_owned(conn: &Connection, conversation: i64) -> rusqlite::Result<bool> {
    conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM butler_peer_exchange WHERE owner=?1 AND coalesce(watch_completion,1)
            AND ((state IN {ACTIVE} AND stop_requested=0) OR receipt_state IN ('pending','sending')))"),
        [conversation],
        |r| r.get(0),
    )
}

/// 标记失败并排队一次回执给发起方，避免发起方无限等待。
pub fn fail(conn: &Connection, id: i64, detail: &str) -> rusqlite::Result<()> {
    fail_if_state(conn, id, detail, None)
}

pub fn fail_if_state(conn: &Connection, id: i64, detail: &str, expected: Option<&str>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE butler_peer_exchange SET state='failed',error=?1,receipt_state=CASE
            WHEN watch_completion IS NULL OR (watch_completion=1 AND reply IS NULL) THEN coalesce(receipt_state,'pending') END
         WHERE id=?2 AND state!='stopped' AND (?3 IS NULL OR state=?3)",
        params![detail, id, expected],
    )?;
    Ok(())
}

/// 进程启动时收尾：投递中的协作结果未知（不重复投递）。
/// 回执写入消息与标记 delivered 在同一事务，仍为 sending 说明回执消息尚未写入，退回待送可安全重发。
pub fn recover(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE butler_peer_exchange SET state='failed',error='投递过程中应用退出，对方是否已收到并执行未知，未重复投递',
            receipt_state=CASE WHEN coalesce(watch_completion,1) THEN coalesce(receipt_state,'pending') END
         WHERE state IN ('sending','reply_sending')",
        [],
    )?;
    conn.execute(
        "UPDATE butler_peer_exchange SET receipt_state='pending' WHERE receipt_state='sending'",
        [],
    )?;
    // 旧版本遗留：unknown（投递中退出）与首次失败即放弃的 failed（未记录重试次数）都未送达，恢复为待送
    conn.execute(
        "UPDATE butler_peer_exchange SET receipt_state='pending'
         WHERE receipt_state='unknown' OR (receipt_state='failed' AND receipt_attempts=0)",
        [],
    )?;
    Ok(())
}

/// 待送达的失败/停止回执。
pub fn pending_receipts(conn: &Connection) -> rusqlite::Result<Vec<Exchange>> {
    let mut stmt = conn.prepare(&format!("{SELECT} WHERE receipt_state='pending' ORDER BY id"))?;
    let rows = stmt.query_map([], row)?;
    rows.collect()
}

/// 领取一次回执投递；同一发起会话同时只投递一条。
pub fn claim_receipt(conn: &Connection, ex: &Exchange) -> rusqlite::Result<bool> {
    Ok(conn.execute(
        "UPDATE butler_peer_exchange SET receipt_state='sending' WHERE id=?1 AND receipt_state='pending' AND NOT EXISTS (
            SELECT 1 FROM butler_peer_exchange WHERE id!=?1 AND
              ((owner=?2 AND (state='reply_sending' OR receipt_state='sending')) OR (target=?2 AND state='sending')))",
        params![ex.id, ex.owner],
    )? == 1)
}

pub const MAX_RECEIPT_ATTEMPTS: i64 = 5;

/// 回执投递失败：仍为 sending 说明消息未写入（写入与 delivered 同一事务），退回待送重试；
/// 已 delivered 的不受影响，因此不会重复送达。超过上限后标记 failed。
pub fn fail_receipt(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE butler_peer_exchange SET receipt_attempts=receipt_attempts+1,
            receipt_state=CASE WHEN receipt_attempts+1>=?2 THEN 'failed' ELSE 'pending' END
         WHERE id=?1 AND receipt_state='sending'",
        params![id, MAX_RECEIPT_ATTEMPTS],
    )?;
    Ok(())
}

struct ReplyCandidate {
    id: i64,
    role: String,
    body: String,
    finished: bool,
    metadata: Option<String>,
    tool_calls: Option<String>,
}

pub fn settle(conn: &Connection, ex: &Exchange, recovering: bool) -> anyhow::Result<bool> {
    retry_busy(conn, || settle_once(conn, ex, recovering))
}

fn settle_once(conn: &Connection, ex: &Exchange, recovering: bool) -> anyhow::Result<bool> {
    // A manual result may have been queued since the worker selected this row.
    // Keep the state check and the decision to fail/return in the same transaction.
    let tx = conn.unchecked_transaction()?;
    let current = read(&tx, ex.id)?;
    if current.state != "waiting" { return Ok(false); }
    // A priority handoff can close partial model output before publishing the
    // new input. Wait for that handoff to record what happened to the old turn.
    let switching: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM butler_peer_exchange WHERE
        (state='sending' AND target=?1 AND delivery_mode!='queue') OR
        (state='reply_sending' AND owner=?1 AND reply_mode!='queue'))",
        [current.target], |row| row.get(0))?;
    if switching { return Ok(false); }
    let changed = settle_waiting(&tx, &current, recovering)?;
    tx.commit()?;
    Ok(changed)
}

fn settle_waiting(conn: &Connection, ex: &Exchange, recovering: bool) -> anyhow::Result<bool> {
    let input = ex.input_id.ok_or_else(|| anyhow::anyhow!("exchange={} 缺少接收消息", ex.id))?;
    // 受托方还在等它请来的协助：本协作尚未完成，不能把“已请人协助”当成答复。
    if has_open_children(conn, ex.id)? {
        return Ok(false);
    }
    // 等待期间会话可以接其他工作。旧版委托（watch_completion 为 NULL）也从本项最近的下级回信继续。
    let trigger: i64 = conn.query_row("SELECT coalesce(max(m.id),?2) FROM message m
        WHERE m.conversation_id=?1 AND m.id>?2 AND m.message_type='user' AND CASE WHEN json_valid(m.metadata_json) THEN
            json_extract(m.metadata_json,'$.origin')='butler_peer' AND json_extract(m.metadata_json,'$.leg') IN ('reply','receipt')
            AND json_extract(m.metadata_json,'$.exchange_id') IN (SELECT id FROM butler_peer_exchange WHERE parent=?3) END",
        params![ex.target,input,ex.id], |r| r.get(0))?;
    // 下级协作的答复与回执属于本项工作的继续，不是新的用户消息。
    let boundary: Option<i64> = conn.query_row(
        "SELECT min(id) FROM message WHERE conversation_id=?1 AND id>?2 AND message_type='user'
           AND NOT coalesce(CASE WHEN json_valid(metadata_json) THEN
             json_extract(metadata_json,'$.origin')='butler_peer'
             AND json_extract(metadata_json,'$.leg') IN ('reply','receipt')
             AND json_extract(metadata_json,'$.exchange_id') IN (SELECT id FROM butler_peer_exchange WHERE parent=?3)
           END,0)",
        params![ex.target, trigger, ex.id],
        |r| r.get(0),
    )?;
    let last = conn.query_row(
        "SELECT message_type,content,finish_time IS NOT NULL,metadata_json,tool_calls_json,id
           FROM message WHERE conversation_id=?1 AND id>?2 AND (?3 IS NULL OR id<?3)
            AND message_type IN ('assistant','response','error','tool_result') ORDER BY id DESC LIMIT 1",
        params![ex.target,trigger,boundary],
        |r| Ok(ReplyCandidate { id:r.get(5)?, role:r.get(0)?, body:r.get(1)?, finished:r.get(2)?, metadata:r.get(3)?, tool_calls:r.get(4)? })
    ).optional()?;
    if let Some(ReplyCandidate { id: reply_id, role: kind, body, finished, metadata: meta, tool_calls: calls }) =
        last
    {
        if let Err(error) = super::butler_goal::assert_message_current(conn, ex.target, Some(reply_id)) {
            if is_busy(&error) { return Err(error); }
            fail(conn,ex.id,"接收方目标已变更，旧回复仅保留为记录，不作为本次协作结果")?;
            return Ok(true);
        }
        let body = super::butler_execution::agent_final_text(&body, meta.as_deref()).unwrap_or(body);
        let meta = meta
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .unwrap_or_default();
        if kind == "error"
            || matches!(meta["end_reason"].as_str(), Some("interrupted" | "cancelled"))
        {
            fail(conn, ex.id, &format!("接收方回合终止：{kind} {body}"))?;
            return Ok(true);
        }
        let silent = ex.watch_completion == Some(true) && finished && matches!(kind.as_str(), "assistant" | "response")
            && body.trim() == "[[NO_REPLY]]" && calls.as_deref().is_none_or(|s| matches!(s.trim(), "" | "[]" | "null"));
        if silent || super::butler_execution::is_completed_content(&kind,&body,finished,calls.as_deref())
        {
            let result = if silent { "收件助手已处理消息，没有附加说明。" } else { body.as_str() };
            let changed=conn.execute("UPDATE butler_peer_exchange SET state='returning',reply=?1 WHERE id=?2 AND state='waiting'",
                params![result,ex.id])?;
            if changed>0 && !silent { super::butler_timeline::record(conn,ex.id,ex.target,"reply",true,reply_id)?; }
            return Ok(changed>0);
        }
    }
    if boundary.is_some() || recovering {
        fail(conn, ex.id, "接收方回合已中断，没有可确认的最终答复")?;
        return Ok(true);
    }
    Ok(false)
}

/// 停止某会话（如被取消的独立任务）发起的全部进行中协作，连同其下级分工。返回涉及的协作 ID。
pub fn stop_owned(conn: &Connection, conversation: i64) -> rusqlite::Result<Vec<i64>> {
    super::butler_work::stop_task_followups(conn, conversation)?;
    let owned: Vec<i64> = conn
        .prepare(&format!("SELECT id FROM butler_peer_exchange WHERE owner=?1 AND state IN {ACTIVE} ORDER BY id"))?
        .query_map([conversation], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut stopped = Vec::new();
    for id in owned {
        for id in stop_subtree(conn, id)? {
            if !stopped.contains(&id) {
                stopped.push(id);
            }
        }
    }
    // 被整项停止的一方就是发起方本身，不再给它回执；下级成员仍各收到一次停止回执。
    conn.execute(
        "UPDATE butler_peer_exchange SET receipt_state=NULL
         WHERE owner=?1 AND state='stopped' AND receipt_state='pending'",
        [conversation],
    )?;
    Ok(stopped)
}

fn stop_rows(conn: &Connection, filter: &str, key: i64) -> rusqlite::Result<usize> {
    // 被停止的进行中协作也给发起方一次回执；已送达或已失败的保持原状。
    conn.execute(
        &format!("UPDATE butler_peer_exchange SET stop_requested=1,
            receipt_state=CASE WHEN watch_completion IS NOT NULL THEN NULL WHEN state IN ('delivered','failed','stopped') THEN receipt_state ELSE coalesce(receipt_state,'pending') END,
            state=CASE WHEN state IN ('delivered','failed') THEN state ELSE 'stopped' END
         WHERE {filter}"),
        [key],
    )
}

/// 某会话发起、仍在进行的协作。
pub fn active_in_owner(conn: &Connection, owner: i64) -> rusqlite::Result<Vec<Exchange>> {
    conn.prepare(&format!("{SELECT} WHERE owner=?1 AND state IN {ACTIVE} ORDER BY id"))?
        .query_map([owner], row)?
        .collect()
}

/// 某会话正在受理（作为接收方）、仍在进行的协作。
pub fn active_in_target(conn: &Connection, target: i64) -> rusqlite::Result<Vec<Exchange>> {
    conn.prepare(&format!("{SELECT} WHERE target=?1 AND state IN {ACTIVE} ORDER BY id"))?
        .query_map([target], row)?
        .collect()
}

/// 进行中的协作（停止前快照），用于停止后判断哪些执行需要实际打断。
pub fn active_in_chain(conn: &Connection, chain: i64) -> rusqlite::Result<Vec<Exchange>> {
    conn.prepare(&format!("{SELECT} WHERE coalesce(chain,root)=?1 AND state IN {ACTIVE} ORDER BY id"))?
        .query_map([chain], row)?
        .collect()
}

/// 停止整项工作（整条协作链）。
pub fn stop_chain(conn: &Connection, chain: i64) -> rusqlite::Result<usize> {
    super::butler_work::stop_chain_followups(conn, chain)?;
    stop_rows(conn, "coalesce(chain,root)=?1", chain)
}

/// 记录停止时实际发生了什么（已打断、无法确认、未打断的原因），只写给本次停止的协作。
pub fn set_stop_note(conn: &Connection, ids: &[i64], note: &str) -> rusqlite::Result<()> {
    for id in ids {
        conn.execute(
            "UPDATE butler_peer_exchange SET stop_note=?2 WHERE id=?1 AND state='stopped' AND stop_note IS NULL",
            params![id, note],
        )?;
    }
    Ok(())
}

/// 工作链上全部协作 ID。
pub fn chain_ids(conn: &Connection, chain: i64) -> rusqlite::Result<Vec<i64>> {
    conn.prepare("SELECT id FROM butler_peer_exchange WHERE coalesce(chain,root)=?1 ORDER BY id")?
        .query_map([chain], |r| r.get(0))?
        .collect()
}

/// 参与方停止某一轮所在的整项工作：整条协作链（含下级、续接的后续轮次）一起停止。
pub fn stop(conn: &Connection, root: i64, conversation: i64) -> rusqlite::Result<usize> {
    let Some(chain) = conn
        .query_row(
            "SELECT coalesce(chain,root) FROM butler_peer_exchange WHERE root=?1
               AND EXISTS(SELECT 1 FROM butler_peer_exchange WHERE root=?1 AND (owner=?2 OR target=?2)) LIMIT 1",
            params![root, conversation],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(0);
    };
    stop_chain(conn, chain)
}
