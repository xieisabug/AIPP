//! 群聊成员上下文构建：静态规则已收口进系统提示词，这里按实际回放历史增量附带群状态与本轮情况。
//!
//! 规则：
//! - 首次发言、重开会话、上下文压缩或群名/成员/简介变更时，发送当前群状态快照；
//! - 连续回复且群状态未变时省略成员名单和规则，无并发/多轮讨论情况时整个 `<group_chat>` 省略；
//! - 升级前创建的旧成员会话若首条系统提示不含新版规则且可见历史中未补发过，仅一次性补齐；
//! - 压缩检查点在 `tail` 未含最新群状态时附带当前快照；压缩摘要输入剥离历史 `<group_chat>` 块。
use std::borrow::Cow;
use std::collections::HashMap;

use rusqlite::OptionalExtension;
use tauri::AppHandle;

use crate::api::butler_group::RosterEntry;
use crate::db::assistant_db::AssistantDatabase;
use crate::db::butler_group::{self as group, MEMBER_KIND};
use crate::db::conversation_db::ConversationDatabase;
use crate::utils::turn_context;

const CHECKPOINT_SUMMARY_CLOSE: &str = "</context_summary>";
const ROSTER_LINE_PREFIX: &str = "当前成员：";
const REQUIRED_SYSTEM_RULE_MARKERS: [&str; 3] = [
    "report_progress",
    "read_group_history",
    "react_to_group_message",
];

/// 旧版成员会话（系统提示词里尚无新版群规则）在当前可见历史缺失时的一次性规则补齐。
const LEGACY_GROUP_RULES_REMINDER: &str = "说话方式：像真人在群里聊天，保持你自己的性格和口吻。简短自然、按意思分段，不要拆成 1、2、3 逐条列点，不加标题和成片的加粗；不说客套和套话，不总结全场，不重复别人说过的。接到执行任务时先用 report_progress 顺口说一句准备做什么，接着做；普通聊天讨论直接发言。需要完整报告或文件时照常产出，群里顺口说清结果和产物位置。\n需要核对之前的群发言时，先用 read_group_history 翻本群最近发言或按原词查找。要回应较早的某条消息或某人的某句话时，回复第一行只写 [[QUOTE:原话片段]]（从那条消息里原样抄 5～20 个字），第二行起写回复；直接接最新消息时不用。\n你可以用 react_to_group_message 给群里的一条发言点表情。按你对那条消息的真实反应和自己的说话风格决定要不要点、用哪个表情。可以再用文字接着聊，只想点个表情就用 [[NO_REPLY]] 结束本轮。";

/// 群聊成员当前可见的群状态快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupStateSnapshot {
    pub room_name: String,
    pub self_name: String,
    pub roster_line: String,
}

fn sanitize_attr(value: &str) -> String {
    value
        .replace('"', "'")
        .replace(['\r', '\n', '>'], " ")
        .trim()
        .to_owned()
}

impl GroupStateSnapshot {
    pub(in crate::api) fn from_group(
        room: &group::Group,
        me: &group::Member,
        members: &[group::Member],
        roster: &HashMap<i64, RosterEntry>,
    ) -> Self {
        let names = members
            .iter()
            .map(|m| {
                if m.id == me.id {
                    format!("{}（你）", m.name)
                } else {
                    let description = roster
                        .get(&m.assistant_id)
                        .map(|e| e.description.trim().chars().take(40).collect::<String>())
                        .filter(|d| !d.is_empty());
                    match description {
                        Some(description) => format!("{}（{description}）", m.name),
                        None => m.name.clone(),
                    }
                }
            })
            .collect::<Vec<_>>()
            .join("、");
        Self {
            room_name: sanitize_attr(&room.name),
            self_name: sanitize_attr(&me.name),
            roster_line: format!("{ROSTER_LINE_PREFIX}{names}"),
        }
    }

    pub(crate) fn render_block(&self) -> String {
        format!(
            "<group_chat name=\"{}\" you=\"{}\">\n{}\n</group_chat>",
            self.room_name, self.self_name, self.roster_line
        )
    }
}

fn parse_snapshot_from_element(element: &str) -> Option<GroupStateSnapshot> {
    let room_name = turn_context::attribute(element, "name")?.to_owned();
    let self_name = turn_context::attribute(element, "you")?.to_owned();
    let open_end = element.find('>')?;
    let body = element[open_end + 1..].strip_suffix("</group_chat>")?;
    let roster_line = body
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with(ROSTER_LINE_PREFIX))?
        .to_owned();
    Some(GroupStateSnapshot {
        room_name,
        self_name,
        roster_line,
    })
}

fn group_chat_elements_in_message<'a>(kind: &str, content: &'a str) -> Vec<&'a str> {
    match kind {
        "user" => turn_context::context(content)
            .map(|ctx| turn_context::elements(ctx, "group_chat"))
            .unwrap_or_default(),
        "system" => content
            .rfind(CHECKPOINT_SUMMARY_CLOSE)
            .map(|at| turn_context::elements(&content[at + CHECKPOINT_SUMMARY_CLOSE.len()..], "group_chat"))
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// 从发给模型的可见历史中找出最近一次包含群名、身份和成员列表的群状态快照。
pub(crate) fn last_group_state_in_history<'a>(
    replayed: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<GroupStateSnapshot> {
    let items: Vec<(&str, &str)> = replayed.into_iter().collect();
    for (kind, content) in items.into_iter().rev() {
        for element in group_chat_elements_in_message(kind, content).into_iter().rev() {
            if let Some(snapshot) = parse_snapshot_from_element(element) {
                return Some(snapshot);
            }
        }
    }
    None
}

fn contains_all_rule_markers(text: &str) -> bool {
    REQUIRED_SYSTEM_RULE_MARKERS.iter().all(|marker| text.contains(marker))
}

/// 仅对升级前创建的普通模型旧会话兜底：
/// - 原生 Agent 每次都使用最新 `native_butler_role`，不需要补发；
/// - 新建会话（尚无 system 行）即将写入最新系统提示词，不需要补发；
/// - 已有首条系统提示词已包含新版群规则（含 `/reload` 或压缩刷新后），不需要补发；
/// - 若老会话可见历史里已经出现过完整规则提醒，也不再重复补发。
pub(crate) fn needs_legacy_rules_reminder<'a>(
    replayed: &[(&'a str, &'a str)],
    is_native_agent: bool,
) -> bool {
    if is_native_agent {
        return false;
    }
    let Some((_, head_system)) = replayed
        .iter()
        .find(|(kind, content)| *kind == "system" && !content.contains("<context_summary>"))
    else {
        return false;
    };
    if contains_all_rule_markers(head_system) {
        return false;
    }
    !replayed.iter().any(|(kind, content)| {
        group_chat_elements_in_message(kind, content)
            .into_iter()
            .any(contains_all_rule_markers)
    })
}

/// 组装本轮需要附带的 `<group_chat>` 块；群状态未变且无本轮情况/旧规则兜底时返回 `None`。
pub(crate) fn build_group_context_block(
    snapshot: &GroupStateSnapshot,
    situation: Option<&str>,
    replayed: &[(&str, &str)],
    is_native_agent: bool,
) -> Option<String> {
    let last_state = last_group_state_in_history(replayed.iter().copied());
    let state_changed = last_state.as_ref() != Some(snapshot);
    let legacy_rules = needs_legacy_rules_reminder(replayed, is_native_agent);
    let situation = situation.map(str::trim).filter(|s| !s.is_empty());

    if !state_changed && situation.is_none() && !legacy_rules {
        return None;
    }

    let mut lines: Vec<&str> = Vec::new();
    if state_changed {
        lines.push(&snapshot.roster_line);
    }
    if let Some(situation) = situation {
        lines.push(situation);
    }
    if legacy_rules {
        lines.push(LEGACY_GROUP_RULES_REMINDER);
    }

    if state_changed {
        Some(format!(
            "<group_chat name=\"{}\" you=\"{}\">\n{}\n</group_chat>",
            snapshot.room_name,
            snapshot.self_name,
            lines.join("\n")
        ))
    } else {
        Some(format!("<group_chat>\n{}\n</group_chat>", lines.join("\n")))
    }
}

/// 压缩检查点用：当群成员会话发生压缩且 `tail` 里没有与当前一致的群状态快照时，
/// 生成一份附在检查点摘要之后的 `<group_chat>` 快照，保证压缩当轮及后续轮次都可见且不重复发。
pub(crate) fn checkpoint_group_snapshot(
    app: &AppHandle,
    db: &ConversationDatabase,
    conversation_id: i64,
    tail: &[(&str, &str)],
) -> anyhow::Result<Option<String>> {
    let conn = db.get_connection()?;
    let kind: Option<String> = conn
        .query_row(
            "SELECT conversation_kind FROM conversation WHERE id=?1",
            [conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    if kind.as_deref() != Some(MEMBER_KIND) {
        return Ok(None);
    }
    let member_row: Option<(i64, i64)> = conn
        .query_row(
            "SELECT id, group_id FROM butler_chat_group_member WHERE conversation_id=?1 AND active=1",
            [conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((member_id, group_id)) = member_row else {
        return Ok(None);
    };
    let room = group::get(&conn, group_id)?;
    let me = group::member(&conn, member_id)?;
    let members = group::active_members(&conn, group_id)?;
    let roster = load_roster_sync(app)?;
    let snapshot = GroupStateSnapshot::from_group(&room, &me, &members, &roster);
    if last_group_state_in_history(tail.iter().copied()).as_ref() == Some(&snapshot) {
        return Ok(None);
    }
    Ok(Some(snapshot.render_block()))
}

fn load_roster_sync(app: &AppHandle) -> anyhow::Result<HashMap<i64, RosterEntry>> {
    let label = crate::db::system_db::SystemDatabase::new(app)
        .ok()
        .and_then(|db| db.get_feature_config("experimental", "butler_display_name").ok().flatten())
        .map(|cfg| cfg.value)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "总管家".into());
    let assistants = AssistantDatabase::new(app)?.get_assistants()?;
    Ok(assistants
        .into_iter()
        .map(|a| {
            let chief = crate::api::butler_api::is_butler_system_assistant(&a);
            let entry = RosterEntry {
                name: if chief { label.clone() } else { a.name.clone() },
                description: if chief {
                    "总管家，熟悉整个助手团队".into()
                } else {
                    a.description.clone().unwrap_or_default()
                },
                chief,
            };
            (a.id, entry)
        })
        .collect())
}

/// 交给摘要模型的正文：剥离用户附加上下文或旧检查点尾部中的 `<group_chat>` 块，
/// 减少摘要输入噪音；压缩后由新检查点或下一轮自动补齐最新群状态。
pub(crate) fn without_group_context<'a>(kind: &str, content: &'a str) -> Cow<'a, str> {
    match kind {
        "user" => {
            let (text, Some(context)) = turn_context::split(content) else {
                return Cow::Borrowed(content);
            };
            match strip_group_chat_blocks(context) {
                Cow::Borrowed(_) => Cow::Borrowed(content),
                Cow::Owned(rest) => {
                    Cow::Owned(turn_context::append(text, turn_context::wrap([rest]).as_deref()))
                }
            }
        }
        "system" => {
            let Some(at) = content.rfind(CHECKPOINT_SUMMARY_CLOSE) else {
                return Cow::Borrowed(content);
            };
            let (summary, after) = content.split_at(at + CHECKPOINT_SUMMARY_CLOSE.len());
            match strip_group_chat_blocks(after) {
                Cow::Borrowed(_) => Cow::Borrowed(content),
                Cow::Owned(rest) if rest.is_empty() => Cow::Borrowed(summary),
                Cow::Owned(rest) => Cow::Owned(format!("{summary}\n\n{rest}")),
            }
        }
        _ => Cow::Borrowed(content),
    }
}

fn strip_group_chat_blocks(text: &str) -> Cow<'_, str> {
    let elements = turn_context::elements(text, "group_chat");
    if elements.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let base = text.as_ptr() as usize;
    let mut cursor = 0usize;
    for element in elements {
        let start = element.as_ptr() as usize - base;
        let end = start + element.len();
        out.push_str(&text[cursor..start]);
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    let cleaned = out
        .split("\n\n")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    Cow::Owned(cleaned)
}
