//! 主动整理专用工具集（挂在内置 `aipp:agent` 下，仅在 `butler_proactive_run` 会话可见和可执行）。
//!
//! 取代旧版写死的 5 种 JSON `findings` 协议与硬编码只读工具表：
//! AI 在主动整理会话中可自由组合这些工具与全局 MCP / Skills / 文件工具，
//! 同时保留防幻觉原话校验、作用域隔离、记忆一键撤销与跨设备同步表结构兼容性。
use super::{config, connection, delivery, delta, memory, runner, topics, usage, watch, Config};
use crate::db::butler_memory::Viewer;
use crate::mcp::builtin_mcp::templates::BuiltinToolInfo;
use anyhow::{anyhow, bail, ensure, Context, Result};
use chrono::{Duration, Local};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::HashMap;
use tauri::{AppHandle, Emitter};

pub const PROACTIVE_RUN_KIND: &str = "butler_proactive_run";

pub const TOOL_LIST_CONVERSATIONS: &str = "proactive_list_conversations";
pub const TOOL_READ_THREAD: &str = "proactive_read_thread";
pub const TOOL_LIST_ASSISTANTS: &str = "proactive_list_assistants";
pub const TOOL_SEARCH_HISTORY: &str = "proactive_search_history";
pub const TOOL_USAGE_STATS: &str = "proactive_usage_stats";
pub const TOOL_SCHEDULED_TASKS: &str = "proactive_scheduled_tasks";
pub const TOOL_WATCH: &str = "proactive_watch";
pub const TOOL_MEMORY: &str = "proactive_memory";
pub const TOOL_TRACK: &str = "proactive_track";
pub const TOOL_NOTIFY: &str = "proactive_notify";
pub const TOOL_PROPOSE: &str = "proactive_propose";
pub const TOOL_NOTE: &str = "proactive_note";
pub const TOOL_ESCALATE: &str = "proactive_escalate";

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;

pub fn is_proactive_tool(name: &str) -> bool {
    matches!(
        name,
        TOOL_LIST_CONVERSATIONS
            | TOOL_READ_THREAD
            | TOOL_LIST_ASSISTANTS
            | TOOL_SEARCH_HISTORY
            | TOOL_USAGE_STATS
            | TOOL_SCHEDULED_TASKS
            | TOOL_WATCH
            | TOOL_MEMORY
            | TOOL_TRACK
            | TOOL_NOTIFY
            | TOOL_PROPOSE
            | TOOL_NOTE
            | TOOL_ESCALATE
    )
}

pub fn definitions() -> Vec<BuiltinToolInfo> {
    vec![
        BuiltinToolInfo {
            name: TOOL_LIST_CONVERSATIONS.into(),
            description: "按最近活跃时间列出授权范围内的会话、群聊与独立任务（含标题、所属助手、消息数与最新用户/助手摘要），供主动整理像人一样决定先翻看哪些记录。".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "kind": {
                        "type": "string",
                        "enum": ["butler_main", "butler_contact", "butler_task", "butler_group", "normal", "scheduled_run"],
                        "description": "可选：按会话类型过滤；留空返回常规授权会话（不含定时任务运行会话），传 scheduled_run 可专门列举定时任务运行会话"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 50,
                        "description": "返回条数，默认 20"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_READ_THREAD.into(),
            description: "翻看指定会话或独立任务的完整对话上下文（同时包含用户发言、助手回复及工具调用摘要，自动脱敏。以 tool_calls 的 success/failed 等状态为准，正文里的 MCP_TOOL_CALL 是记录格式。状态缺失只能说明无法核实，不能断定未执行）。当活动摘要信息不足、需要查明助手提到的 PR/MR 链接、仓库路径、报错或任务结论时务必调用。".into(),
            input_schema: json!({
                "type": "object",
                "required": ["conversation_id"],
                "properties": {
                    "conversation_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "目标会话 ID"
                    },
                    "around_position": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：围绕指定消息 ID（群聊为 seq）查看前后上下文"
                    },
                    "before_position": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：向前翻页，读取早于该位置的消息"
                    },
                    "after_position": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：向后翻页，读取晚于该位置的消息"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 40,
                        "description": "返回消息条数，默认 16"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_LIST_ASSISTANTS.into(),
            description: "列出管家模式下的所有助手、简介、已授权工作区路径与 Agent 默认工作目录，以及总管家可信工作区列表。用于快速识别用户正在开发的代码仓库、项目目录及对应负责人助手。".into(),
            input_schema: json!({
                "type": "object",
                "properties": {}
            }),
        },
        BuiltinToolInfo {
            name: TOOL_SEARCH_HISTORY.into(),
            description: "在用户授权的主动整理范围内按关键词检索历史对话（同时搜索用户发言、助手回复、独立任务与群聊消息，大小写不敏感，自动过滤敏感信息）。适合追查 PR/MR 链接、仓库名、Issue 或历史决定。".into(),
            input_schema: json!({
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": {
                        "type": "string",
                        "minLength": 2,
                        "maxLength": 80,
                        "description": "具体检索关键词（2-80字）"
                    },
                    "assistant_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：仅检索指定助手相关会话"
                    },
                    "conversation_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：仅检索指定会话"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 24,
                        "description": "返回条数，默认 12"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_USAGE_STATS.into(),
            description: "只读查询授权范围内的 Token 用量统计、覆盖率（含未知项数量）、高消耗会话、工具高频报错热点与定时任务低效空转情况。未纳入整理范围的会话不会被读取或统计；Token 为 0 的原生 Agent 或未上报记录明确归入 unknown_messages，绝不编造。".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "days": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 30,
                        "description": "统计窗口天数，默认 7 天"
                    },
                    "assistant_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：仅统计指定助手相关会话与定时任务"
                    },
                    "conversation_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：仅统计指定会话"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_SCHEDULED_TASKS.into(),
            description: "主动翻看定时任务的配置、执行健康度、近期运行记录与执行日志（需在主动整理中开启「定时任务」范围）。支持 list（列出全部/启用/需关注定时任务及近期运行统计）、detail（查看单任务的完整指令、调度设置、近期运行及每轮工具成败统计）、run_logs（查看某次运行的过程日志：轮次、工具调用、重试、被拒、空转/超时与报错）。拿到 conversation_id 后还可配合 proactive_read_thread 翻看该次运行的完整对话过程。".into(),
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "detail", "run_logs"],
                        "description": "list 列出定时任务与近期运行统计；detail 查看单个任务详情和运行列表；run_logs 查看某次运行的过程日志"
                    },
                    "filter": {
                        "type": "string",
                        "enum": ["all", "enabled", "attention"],
                        "description": "list 时可选：all 全部任务（默认）；enabled 仅启用；attention 仅连续失败/自动暂停/最近失败任务"
                    },
                    "task_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "detail / run_logs 必填：定时任务 ID"
                    },
                    "run_id": {
                        "type": "string",
                        "description": "run_logs 必填：运行 ID"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "description": "返回条数上限（list 默认 20，detail 运行列表默认 10，run_logs 默认 40）"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_WATCH.into(),
            description: "管理「持续关注清单（Watchlist）」：追踪需要周期性核查外部真实状态的对象（如未合并的 MR/PR、活跃代码仓库的新 PR/CI、持续推进的项目、等待回复的外部线索）。每个关注对象保存 last_state_json 快照与巡检间隔，到点自动唤醒后台巡检，仅在发现实质变化或风险时打扰用户，目标闭环（如 PR 已合并）后标为 resolved。".into(),
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "upsert", "update", "pause", "resume", "resolve", "remove"],
                        "description": "list 列出关注对象；upsert 新增或按(watch_kind,target_ref)更新关注对象；update 刷新巡检快照/摘要/周期；pause 暂停；resume 恢复；resolve 标为已闭环；remove 删除"
                    },
                    "include_closed": {
                        "type": "boolean",
                        "description": "list 时可选：是否包含已暂停/已闭环对象，默认 false"
                    },
                    "id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "update/pause/resume/resolve/remove 必填：关注对象 ID"
                    },
                    "revision": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "update/pause/resume/resolve/remove 必填：当前 revision"
                    },
                    "watch_kind": {
                        "type": "string",
                        "enum": ["pr_mr", "repo", "project", "external_thread", "custom"],
                        "description": "upsert 必填：pr_mr 跟踪单个 PR/MR；repo 监控仓库新 PR/主干动态；project 跟踪持续项目；external_thread 跟踪外部审批/消息/工单；custom 其他"
                    },
                    "title": {
                        "type": "string",
                        "maxLength": 300,
                        "description": "upsert 必填 / update 可选：简明标题（如「PR #142 修复登录态」或「监控仓库 aipp 的新 PR」）"
                    },
                    "target_ref": {
                        "type": "string",
                        "maxLength": 500,
                        "description": "upsert 必填：唯一目标标识（如 PR URL、owner/repo#142、仓库绝对路径或 owner/repo）"
                    },
                    "check_instruction": {
                        "type": "string",
                        "maxLength": 2000,
                        "description": "下次巡检如何核查及关注哪些风险（如「用 gh pr view/checks 检查合并状态、CI、评论与冲突，审视 diff 潜在问题」）"
                    },
                    "check_interval_hours": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 168,
                        "description": "巡检间隔小时数（1-168，默认 6；活跃 PR 建议 4-6，仓库巡检建议 12-24）"
                    },
                    "last_state_json": {
                        "type": "string",
                        "maxLength": 16000,
                        "description": "结构化 JSON 状态快照（如 {\"state\":\"open\",\"head_sha\":\"abc\",\"ci\":\"pass\",\"seen_prs\":[140,141]}），供下次对比变化"
                    },
                    "last_summary": {
                        "type": "string",
                        "maxLength": 1000,
                        "description": "本轮成功核查该对象后的结论，包括已核实无变化。未查询或查询失败时省略快照和摘要，失败原因写入 proactive_note。"
                    },
                    "keep_notice_ids": {
                        "type": "array",
                        "items": {"type": "integer", "minimum": 1},
                        "description": "update 或 upsert 核实进展后，逐条复核 pending_notices，只传原文仍完全成立且需要发送的 notice_id。快照或摘要变化时，其余旧提醒和建议会取消。"
                    },
                    "source_conversation_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "upsert 可选：发现该线索的来源会话 ID"
                    },
                    "source_message_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "upsert 可选：来源消息 ID"
                    },
                    "owner_assistant_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "upsert 可选：关联负责人助手 ID"
                    },
                    "status": {
                        "type": "string",
                        "enum": ["active", "paused", "resolved"],
                        "description": "update 时可选：更新状态"
                    },
                    "check_immediately": {
                        "type": "boolean",
                        "description": "upsert 时可选：是否立即到期等待巡检，默认 false（若本轮刚核查过并写入了 last_state_json 请保持 false）"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_MEMORY.into(),
            description: "主动整理专用的长期记忆工具：查询（recall）、新增（remember）、更新/合并（update）或移除（forget）长期记忆。\n\
- 从新对话沉淀新记忆（remember）或基于新原话更正（update）时，须提供真实的来源原话（source_conversation_id、source_position、quote），并遵循隐私隔离（私聊默认助手私有，群聊只属本群，仅用户明确要求跨助手共享时 global=true）。\n\
- 在每日复盘或手动整理中整理存量记忆时：用 recall(scope_type, scope_id) 翻看有变动作用域的完整记忆；精炼存量或合并多条相近/重复记忆用 update（填 id、revision、content、reason，合并时附带可选数组 merge_from:[{id,revision}]，系统会在单事务内保留主条、继承所有关联消息来源并移除被吸收条目）；移除过期/冗余/无用记忆用 forget（填 id、revision、reason）。用户手动编辑的记忆（origin=manual_ui）禁止单独 forget，只允许通过 update(merge_from) 合并保留或用 proactive_propose 提建议。所有改动均支持一键撤销。".into(),
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["recall", "remember", "update", "forget"],
                        "description": "recall 查询记忆；remember 新增长期记忆；update 更正、精炼或合并记忆；forget 移除过期/无用/重复记忆"
                    },
                    "scope_type": {
                        "type": "string",
                        "enum": ["global", "assistant", "group"],
                        "description": "recall 时可选：按精确作用域查询（整理存量记忆时优先使用）"
                    },
                    "scope_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "recall 时当 scope_type 为 assistant 或 group 时必填：对应的助手 ID 或群聊 ID"
                    },
                    "conversation_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "recall 时可选（未传 scope_type 时生效）：按指定会话的作用域查询；留空则查总管家与全局记忆"
                    },
                    "query": {
                        "type": "string",
                        "maxLength": 120,
                        "description": "recall 时可选的关键词过滤"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "description": "recall 时可选：返回条数上限，默认 60"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "recall 时可选：分页偏移量，默认 0"
                    },
                    "source_conversation_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "remember 必填（update 仅在基于新对话原话更正时填写）：来源会话编号"
                    },
                    "source_position": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "remember 必填（update 仅在基于新对话原话更正时填写）：来源消息编号（群聊为 seq）"
                    },
                    "quote": {
                        "type": "string",
                        "maxLength": 1000,
                        "description": "remember 必填（update 仅在基于新对话原话更正时填写）：来源消息中的逐字原话片段"
                    },
                    "content": {
                        "type": "string",
                        "maxLength": 300,
                        "description": "remember/update 必填：记忆正文，一条一个要点，陈述句，不含敏感凭据"
                    },
                    "global": {
                        "type": "boolean",
                        "description": "remember 时可选：仅当用户原话明确要求所有助手都知道时设为 true（群聊无效）"
                    },
                    "id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "update/forget 必填：目标记忆 ID（合并时为保留的主记忆 ID）"
                    },
                    "revision": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "update/forget 必填：目标记忆的当前 revision"
                    },
                    "merge_from": {
                        "type": "array",
                        "maxItems": 10,
                        "description": "update 时可选：要合并进当前主记忆的同作用域其他记忆列表，系统会自动继承它们关联的全部来源消息并移除这些旧条目",
                        "items": {
                            "type": "object",
                            "required": ["id", "revision"],
                            "properties": {
                                "id": { "type": "integer", "minimum": 1 },
                                "revision": { "type": "integer", "minimum": 1 }
                            }
                        }
                    },
                    "merged_into_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "forget 时可选：若该条已被合并进另一条同作用域记忆，填写目标记忆 ID 以迁移其来源消息"
                    },
                    "reason": {
                        "type": "string",
                        "maxLength": 200,
                        "description": "存量整理 update（无新原话或合并）与 forget 必填：简明说明移除、合并或精炼的原因"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_TRACK.into(),
            description: "管理长期跟进事项（待办、纪念日/农历、带日期的提前准备主题）：支持 list、create、update、dismiss。仅适合用户明确需要跨天追踪、改期同步、提前唤醒准备或每年重复的事项；不要把一次性的“怎么操作（How-to）”问答或用户自行处理的临时手工操作建成跟进事项。更新简报或当前安排时请用 update。".into(),
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "create", "update", "dismiss"],
                        "description": "list 列出跟进中事项；create 新建事项；update 更新事项/日期/简报/追加关联原话；dismiss 停止跟进"
                    },
                    "id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "update/dismiss 必填：事项 ID"
                    },
                    "revision": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "update/dismiss 必填：事项当前 revision"
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["open_loop", "milestone", "prep_topic"],
                        "description": "create 可选：open_loop 跟进待办；milestone 纪念日/生日；prep_topic 需提前调研准备的主题"
                    },
                    "title": {
                        "type": "string",
                        "maxLength": 300,
                        "description": "事项短标题"
                    },
                    "detail": {
                        "type": "string",
                        "maxLength": 16000,
                        "description": "完整简报、调研结果或详细说明（可在提醒卡片中展开查看）"
                    },
                    "tracking_summary": {
                        "type": "string",
                        "maxLength": 1000,
                        "description": "将多轮/跨会话发言归纳出的简短当前安排"
                    },
                    "date": {
                        "type": "string",
                        "description": "可选日期：一次性 YYYY-MM-DD，或年度 MM-DD（农历闰月前缀 L，如 L06-15）"
                    },
                    "lunar": {
                        "type": "boolean",
                        "description": "是否农历日期，默认 false"
                    },
                    "yearly": {
                        "type": "boolean",
                        "description": "是否每年重复，默认 false"
                    },
                    "lead_days": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 366,
                        "description": "提前多少天开始准备或提醒，默认 0"
                    },
                    "high_priority": {
                        "type": "boolean",
                        "description": "仅用户明确紧急或临近重要截止日时设为 true"
                    },
                    "source_conversation_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "create 必填（或改传 watch_id）：来源会话 ID（支持私聊、群聊、独立任务）"
                    },
                    "source_position": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "使用对话来源时必填：来源消息 ID / 群 seq（可引用用户发言或助手回复）"
                    },
                    "quote": {
                        "type": "string",
                        "maxLength": 1000,
                        "description": "使用对话来源时必填：来源消息中的逐字原话片段"
                    },
                    "watch_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：来自关注对象巡检的新发现时传入对应 watch_id（此时可不传 source_position/quote）"
                    },
                    "scheduled_task_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：来自定时任务巡检发现的问题或优化点时传入对应 task_id（此时可不传 source_position/quote）"
                    },
                    "evidence_note": {
                        "type": "string",
                        "maxLength": 500,
                        "description": "配合 watch_id 或 scheduled_task_id 使用：本次核查到的证据摘要（如 PR URL、CI 状态、定时任务 run_id/报错/空转统计）"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_NOTIFY.into(),
            description: "向用户安排或送达一条主动提醒、巡检简报或纪念日祝福（自动遵守免打扰时段、夜间合并、每日配额、未读退避，高优先级会由总管家自动同步到已开启的飞书通道）。只有在确实有实质变化、风险或重要事项时才调用；检查后一切正常、没有需要用户改动或处理的地方时禁止调用（不要报平安或汇报“查了几个、都没问题”），改用 proactive_note 记录。".into(),
            input_schema: json!({
                "type": "object",
                "required": ["summary"],
                "properties": {
                    "item_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：关联已有的跟进事项 ID（如刚通过 proactive_track 创建或已唤醒的事项）"
                    },
                    "occurrence_key": {
                        "type": "string",
                        "description": "通知 waking_items 中的事项时，连同 item_id 原样传入该次唤醒的 occurrence_key，区分提前准备和到期提醒"
                    },
                    "watch_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：来自关注对象巡检的变化/风险通知时传入对应 watch_id（此时无需提供用户原话 quote）"
                    },
                    "scheduled_task_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "定时任务通知须先在本轮读 detail，传 task_id 与最新 scheduled_run_id"
                    },
                    "scheduled_run_id": {
                        "type": "string",
                        "description": "定时任务通知必填，取最新 detail.runs[0].run_id，已恢复或没有新情况时不通知"
                    },
                    "evidence_note": {
                        "type": "string",
                        "maxLength": 500,
                        "description": "配合 watch_id 或 scheduled_task_id 使用：本次核查证据（如 PR 链接、失败 job、定时任务 run_id 与异常摘要）"
                    },
                    "title": {
                        "type": "string",
                        "maxLength": 300,
                        "description": "未传 item_id 时必填：提醒标题"
                    },
                    "summary": {
                        "type": "string",
                        "maxLength": 400,
                        "description": "用户可直接读懂的提醒：交代原目标、最新变化和影响，区分核实时间与当前状态。同一件事已提建议则不再单发提醒。"
                    },
                    "brief": {
                        "type": "string",
                        "maxLength": 16000,
                        "description": "可选：详细调研/审查简报正文（如 PR 变更分析、潜在 bug 与风险点），用户可在卡片中展开阅读"
                    },
                    "high_priority": {
                        "type": "boolean",
                        "description": "是否高优先级（高优先级在管家飞书开启时会同步推送到飞书）"
                    },
                    "deliver_via": {
                        "type": "string",
                        "enum": ["auto", "butler"],
                        "description": "投递身份：auto（默认，私聊事项优先由原联系人发，定时任务复盘等其余由总管家发）或 butler（强制由总管家主会话发）"
                    },
                    "source_conversation_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "未传 item_id 且未传 watch_id 时必填：来源会话 ID"
                    },
                    "source_position": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "未传 item_id 且未传 watch_id 时必填：来源消息 ID / 群 seq（可引用用户或助手回复）"
                    },
                    "quote": {
                        "type": "string",
                        "maxLength": 1000,
                        "description": "未传 item_id 且未传 watch_id 时必填：来源消息逐字片段"
                    },
                    "related_sources": {
                        "type": "array",
                        "maxItems": 8,
                        "description": "可选：跨多条会话/消息汇总时的补充原始证据列表（每条均需真实存在于授权范围内），方便用户在卡片中分别跳回原对话核对",
                        "items": {
                            "type": "object",
                            "required": ["conversation_id", "position", "quote"],
                            "properties": {
                                "conversation_id": { "type": "integer", "minimum": 1 },
                                "position": { "type": "integer", "minimum": 1 },
                                "quote": { "type": "string", "maxLength": 1000 }
                            }
                        }
                    },
                    "pattern_key": {
                        "type": "string",
                        "maxLength": 160,
                        "description": "可选：跨会话汇总型提醒的模式去重键（如 usage:task:12、usage:tool:playwright:browser_click），避免同类模式被忽略或解决后无变化反复提醒"
                    },
                    "state_fingerprint": {
                        "type": "string",
                        "maxLength": 200,
                        "description": "配合 pattern_key 使用：本次核查到的状态指纹（如最新消耗量/失败次数/证据计数），仅当指纹发生实质变化时才允许再次提醒"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_PROPOSE.into(),
            description: "仅当「后台巡检/持续关注发现新变化或阻塞、需要后续外部写入动作（如发表 PR 评论、修改并推送代码、合并 PR、发外部消息）」，或「用户在对话中明确要求助手代办但因需用户拍板或被安全审核拒绝而尚未执行」时，生成一张「主动建议」卡片交由用户拍板。用户点击「采纳并执行」后会以普通对话形式派发给对应助手执行。严禁对用户的“怎么做（How-to）”咨询或用户可能已在聊天外自行处理的一次性本地/运维操作（如下载文件、拷贝备份、运行命令）擅自提议代劳，也不要越界指派职责不符的助手。".into(),
            input_schema: json!({
                "type": "object",
                "required": ["title", "reason", "instruction"],
                "properties": {
                    "title": {
                        "type": "string",
                        "maxLength": 300,
                        "description": "写明事情和建议动作，不能只写代号、路径或版本号"
                    },
                    "instruction": {
                        "type": "string",
                        "maxLength": 4000,
                        "description": "用户确认后将发给目标助手的完整、自包含执行指令（含仓库路径、PR 编号、建议内容或修复方案）"
                    },
                    "reason": {
                        "type": "string",
                        "maxLength": 1000,
                        "minLength": 1,
                        "description": "直接给用户看的两三句话。回顾原目标，交代何时查到什么、为什么现在需要处理，采纳后得到什么及重要影响。不要堆执行参数。"
                    },
                    "owner_assistant_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：建议由哪位联系人助手执行；留空则沿用来源私聊/关注对象负责人或总管家"
                    },
                    "watch_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：来自关注对象巡检发现的建议时传入对应 watch_id（此时无需提供用户原话 quote）"
                    },
                    "scheduled_task_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "可选：针对定时任务提出的修复或优化建议时传入对应 task_id（此时无需提供用户原话 quote）"
                    },
                    "evidence_note": {
                        "type": "string",
                        "maxLength": 500,
                        "description": "配合 watch_id 或 scheduled_task_id 使用：本次核查证据（如 PR 链接、定时任务 run_id、失败/空转数据）"
                    },
                    "source_conversation_id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "未传 watch_id 时必填：来源会话 ID"
                    },
                    "source_position": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "未传 watch_id 时必填：来源消息 ID / 群 seq（可引用用户或助手回复）"
                    },
                    "quote": {
                        "type": "string",
                        "maxLength": 1000,
                        "description": "未传 watch_id 时必填：支持该建议的消息逐字片段"
                    },
                    "related_sources": {
                        "type": "array",
                        "maxItems": 8,
                        "description": "可选：跨多次实践或多次异常时的补充原始证据列表。当 pattern_key 以 skill: 开头时，主来源加上 related_sources 至少须包含 3 条不同消息证据（硬门槛）。",
                        "items": {
                            "type": "object",
                            "required": ["conversation_id", "position", "quote"],
                            "properties": {
                                "conversation_id": { "type": "integer", "minimum": 1 },
                                "position": { "type": "integer", "minimum": 1 },
                                "quote": { "type": "string", "maxLength": 1000 }
                            }
                        }
                    },
                    "pattern_key": {
                        "type": "string",
                        "maxLength": 160,
                        "description": "可选：跨会话汇总型建议的归一化模式去重键（用量优化建议用 usage:<目标>，Skill 沉淀建议必须用 skill:<规范化主题名>）。单次复盘最多允许生成 1 条 skill: 建议。"
                    },
                    "state_fingerprint": {
                        "type": "string",
                        "maxLength": 200,
                        "description": "配合 pattern_key 使用：当前核查状态指纹（如失败次数、Token 消耗区间或复现次数），忽略/解决后指纹不变时不重复提议"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_NOTE.into(),
            description: "记录本轮主动整理的观察与手记（写入「整理手记」并会在下次整理时作为历史参考带入上下文，避免重复跟进或反复打扰同一话题）。每轮结束前建议调用一次做简短收尾。".into(),
            input_schema: json!({
                "type": "object",
                "required": ["summary"],
                "properties": {
                    "summary": {
                        "type": "string",
                        "maxLength": 1000,
                        "description": "本轮整理做了什么、或为何决定静默不打扰的简短记录"
                    }
                }
            }),
        },
        BuiltinToolInfo {
            name: TOOL_ESCALATE.into(),
            description: "（仅轻量侦察阶段可用）当你通过翻看会话或调用工具核查后，发现某项线索存在复杂变化、潜在风险、需要强模型做深度阅读/综合分析/撰写长篇简报或拟定复杂执行方案时，调用此工具把已查到的事实底稿无缝移交给主力「整理执行者」接力深挖。若常规事项你已自行处理完毕或无需介入，不要调用此工具。".into(),
            input_schema: json!({
                "type": "object",
                "required": ["reason", "findings_brief"],
                "properties": {
                    "reason": {
                        "type": "string",
                        "maxLength": 400,
                        "description": "为何需要升级给主力整理执行者的简明理由"
                    },
                    "focus_conversations": {
                        "type": "array",
                        "items": { "type": "integer", "minimum": 1 },
                        "description": "建议主力重点翻看的会话 ID 列表"
                    },
                    "focus_watches": {
                        "type": "array",
                        "items": { "type": "integer", "minimum": 1 },
                        "description": "建议主力重点深挖的关注对象 ID 列表"
                    },
                    "findings_brief": {
                        "type": "string",
                        "maxLength": 8000,
                        "description": "你已翻看会话和调用外部工具核查到的关键事实底稿、链接与待深挖问题，避免主力重复查询"
                    }
                }
            }),
        },
    ]
}

fn ensure_proactive_session(conn: &Connection, conversation_id: i64) -> Result<i64> {
    let (kind, assistant_id): (String, Option<i64>) = conn
        .query_row(
            "SELECT conversation_kind, assistant_id FROM conversation WHERE id=?1",
            [conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .with_context(|| format!("会话 #{conversation_id} 不存在"))?;
    ensure!(kind == PROACTIVE_RUN_KIND, "此工具仅在主动整理运行会话中可用");
    Ok(assistant_id.unwrap_or_default())
}

fn chief_assistant_id(app: &AppHandle, conn: &Connection, fallback: i64) -> Result<i64> {
    if let Ok(Some(main)) = crate::api::butler_api::active_butler_main_conversation_id(app) {
        if let Ok(id) = conn.query_row("SELECT assistant_id FROM conversation WHERE id=?1", [main], |r| r.get::<_, i64>(0)) {
            if id > 0 {
                return Ok(id);
            }
        }
    }
    ensure!(fallback > 0, "找不到总管家助手");
    Ok(fallback)
}

pub(super) fn load_assistant_names(app: &AppHandle) -> HashMap<i64, String> {
    let mut names = HashMap::new();
    let Ok(db) = crate::db::assistant_db::AssistantDatabase::new(app) else {
        return names;
    };
    let Ok(assistants) = db.get_assistants() else {
        return names;
    };
    for a in assistants {
        names.insert(a.id, a.name);
    }
    names
}

fn verify_source_from_args(conn: &Connection, cfg: &Config, args: &Value) -> Result<delta::Source> {
    let conversation_id = args["source_conversation_id"]
        .as_i64()
        .context("缺少 source_conversation_id")?;
    let position = args["source_position"].as_i64().context("缺少 source_position")?;
    let quote = args["quote"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("缺少 quote")?;
    let source = delta::quote(conn, cfg, conversation_id, position, quote)?
        .context("来源原话不在授权扫描范围内、已变化或与原文不符")?;
    delta::verify(conn, &source)?;
    Ok(source)
}

enum ResolvedEvidence {
    Conversation(delta::Source),
    Watch {
        watch: Box<watch::Watch>,
        conversation_id: i64,
        owner_assistant_id: Option<i64>,
        evidence_key: String,
    },
    ScheduledTask {
        conversation_id: i64,
        owner_assistant_id: Option<i64>,
        evidence_key: String,
    },
}

impl ResolvedEvidence {
    fn bind_watch_notice(&self, tx: &rusqlite::Transaction<'_>, queue: i64, args: &Value) -> Result<()> {
        if let Self::Watch { watch, .. } = self {
            watch::bind_notice(tx, queue, watch)?;
        } else if let Some(id) = args["watch_id"].as_i64() {
            // 同时引用原话时仍保留关注对象，原话只用于消息定位。
            let watch = watch::get(tx, id)?.context("关注对象不存在")?;
            watch::bind_notice(tx, queue, &watch)?;
        }
        Ok(())
    }

    fn conversation_id(&self) -> i64 {
        match self {
            Self::Conversation(s) => s.conversation,
            Self::Watch { conversation_id, .. } | Self::ScheduledTask { conversation_id, .. } => *conversation_id,
        }
    }
    fn position(&self) -> i64 {
        match self {
            Self::Conversation(s) => s.position,
            Self::Watch { .. } | Self::ScheduledTask { .. } => 0,
        }
    }
    fn owner(&self) -> Option<i64> {
        match self {
            Self::Conversation(s) => if s.kind == "butler_contact" { s.assistant } else { None },
            Self::Watch { owner_assistant_id, .. } | Self::ScheduledTask { owner_assistant_id, .. } => {
                *owner_assistant_id
            }
        }
    }
    fn source_kind(&self) -> &str {
        match self {
            Self::Conversation(s) => &s.kind,
            Self::Watch { .. } => "watch",
            Self::ScheduledTask { .. } => "scheduled_task",
        }
    }
    fn evidence_quote(&self) -> &str {
        match self {
            Self::Conversation(s) => &s.text,
            Self::Watch { evidence_key, .. } | Self::ScheduledTask { evidence_key, .. } => evidence_key,
        }
    }
    fn conversation_source(&self) -> Option<&delta::Source> {
        match self {
            Self::Conversation(s) => Some(s),
            Self::Watch { .. } | Self::ScheduledTask { .. } => None,
        }
    }
}

/// 统一证据溯源：优先验证对话原话（支持用户发言与助手回复），也支持以已登记的 `watch_id` 或 `scheduled_task_id` 作为来源。
fn resolve_evidence(
    app: &AppHandle,
    conn: &Connection,
    cfg: &Config,
    args: &Value,
) -> Result<ResolvedEvidence> {
    if let (Some(conversation_id), Some(position), Some(quote)) = (
        args["source_conversation_id"].as_i64(),
        args["source_position"].as_i64(),
        args["quote"].as_str().map(str::trim).filter(|s| !s.is_empty()),
    ) {
        let source = delta::quote(conn, cfg, conversation_id, position, quote)?
            .or(delta::quote_any(conn, cfg, conversation_id, position, quote)?)
            .context("来源原话不在授权扫描范围内、已变化或与原文不符")?;
        return Ok(ResolvedEvidence::Conversation(source));
    }
    if let Some(watch_id) = args["watch_id"].as_i64() {
        let w = watch::get(conn, watch_id)?
            .with_context(|| format!("关注对象 #{watch_id} 不存在"))?;
        let note = args["evidence_note"].as_str().map(str::trim).unwrap_or("");
        ensure!(!delta::sensitive(note), "外部证据说明含疑似敏感信息");
        let main_cid = crate::api::butler_api::active_butler_main_conversation_id(app)
            .ok()
            .flatten();
        let conversation_id = w
            .source_conversation_id
            .or(main_cid)
            .context("无法解析关注对象关联会话（请先配置总管家主会话）")?;
        let evidence_key = if note.is_empty() {
            format!("watch:{}:{}", w.id, w.target_ref)
        } else {
            format!("watch:{}:{}", w.id, note.chars().take(300).collect::<String>())
        };
        return Ok(ResolvedEvidence::Watch {
            conversation_id,
            owner_assistant_id: w.owner_assistant_id,
            watch: Box::new(w),
            evidence_key,
        });
    }
    if let Some(task_id) = args["scheduled_task_id"].as_i64() {
        ensure!(cfg.scheduled_tasks, "主动整理未开启「定时任务」翻看范围");
        let (task_name, created_in): (String, Option<i64>) = conn
            .query_row(
                "SELECT name, created_in_conversation_id FROM scheduled_task WHERE id=?1",
                [task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .with_context(|| format!("定时任务 #{task_id} 不存在"))?;
        let note = args["evidence_note"].as_str().map(str::trim).unwrap_or("");
        ensure!(!delta::sensitive(note), "定时任务证据说明含疑似敏感信息");
        let main_cid = crate::api::butler_api::active_butler_main_conversation_id(app)
            .ok()
            .flatten();
        let durable_created = created_in.filter(|&cid| {
            conn.query_row(
                "SELECT conversation_kind!='scheduled_run' FROM conversation WHERE id=?1",
                [cid],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
        });
        let conversation_id = durable_created
            .or(main_cid)
            .context("无法解析定时任务关联会话（请先配置总管家主会话）")?;
        let evidence_key = if note.is_empty() {
            format!("scheduled_task:{task_id}:{task_name}")
        } else {
            format!(
                "scheduled_task:{task_id}:{}",
                note.chars().take(300).collect::<String>()
            )
        };
        // 定时任务复盘是总管家的整理结论，不归某个任务的执行助手：一次汇总常覆盖多个任务，
        // 按被引用任务的执行助手投递会让无关助手发言。采纳后的修改也由总管家用 schedule_task 完成。
        return Ok(ResolvedEvidence::ScheduledTask {
            conversation_id,
            owner_assistant_id: None,
            evidence_key,
        });
    }
    bail!("缺少来源证据：请提供 (source_conversation_id, source_position, quote)、watch_id 或 scheduled_task_id")
}

pub async fn dispatch(app: &AppHandle, conversation_id: i64, tool_name: &str, args: &Value) -> Result<Value> {
    let cfg = config(app)?;
    let mut conn = connection(app)?;
    let fallback_chief = ensure_proactive_session(&conn, conversation_id)?;
    let chief = chief_assistant_id(app, &conn, fallback_chief)?;

    match tool_name {
        TOOL_LIST_CONVERSATIONS => handle_list_conversations(app, &conn, &cfg, args),
        TOOL_READ_THREAD => handle_read_thread(app, &mut conn, &cfg, conversation_id, args),
        TOOL_LIST_ASSISTANTS => handle_list_assistants(app, chief).await,
        TOOL_SEARCH_HISTORY => {
            let query = args["query"].as_str().context("缺少 query")?.trim();
            let assistant_filter = args["assistant_id"].as_i64().filter(|&v| v > 0);
            let conv_filter = args["conversation_id"].as_i64().filter(|&v| v > 0);
            let limit = args["limit"].as_u64().unwrap_or(12) as usize;
            let names = load_assistant_names(app);
            let hits = delta::search_all(&conn, &cfg, &names, query, assistant_filter, conv_filter, limit)?;
            Ok(json!({ "hits": hits, "count": hits.len() }))
        }
        TOOL_USAGE_STATS => handle_usage_stats(app, &conn, &cfg, args),
        TOOL_SCHEDULED_TASKS => handle_scheduled_tasks(app, &mut conn, &cfg, conversation_id, args),
        TOOL_WATCH => {
            let result = handle_watch(&mut conn, conversation_id, Local::now().timestamp(), args)?;
            if args["action"] != "list" {
                let _ = app.emit("butler_proactive_changed", ());
            }
            Ok(result)
        }
        TOOL_MEMORY => handle_memory(app, &mut conn, &cfg, chief, conversation_id, args),
        TOOL_TRACK => handle_track(app, &mut conn, &cfg, conversation_id, args),
        TOOL_NOTIFY => handle_notify(app, &mut conn, &cfg, conversation_id, args),
        TOOL_PROPOSE => handle_propose(app, &mut conn, &cfg, chief, conversation_id, args),
        TOOL_NOTE => handle_note(&mut conn, conversation_id, args),
        TOOL_ESCALATE => handle_escalate(&mut conn, conversation_id, args),
        _ => bail!("未知的主动整理工具：{tool_name}"),
    }
}

fn update_run_trace<F>(conn: &mut Connection, session: i64, mutate: F) -> Result<()>
where
    F: FnOnce(&mut Value),
{
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let raw: String = tx.query_row(
        "SELECT trace_json FROM butler_proactive_run WHERE conversation_id=?1 ORDER BY started_at DESC LIMIT 1",
        [session], |r| r.get(0),
    )?;
    let mut doc = serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| json!({}));
    if !doc.is_object() {
        doc = json!({});
    }
    mutate(&mut doc);
    tx.execute(
        "UPDATE butler_proactive_run SET trace_json=?2 WHERE conversation_id=?1",
        params![session, serde_json::to_string(&doc)?],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn read_escalation_handoff(conn: &Connection, session: i64) -> Option<Value> {
    let raw: String = conn
        .query_row(
            "SELECT trace_json FROM butler_proactive_run WHERE conversation_id=?1 ORDER BY started_at DESC LIMIT 1",
            [session],
            |r| r.get(0),
        )
        .ok()?;
    let doc: Value = serde_json::from_str(&raw).ok()?;
    let esc = doc.get("escalation")?;
    esc.is_object().then(|| esc.clone())
}

fn push_unique_labeled(arr: &mut Vec<Value>, id: i64, label: &str) {
    if arr.iter().any(|v| v["id"].as_i64() == Some(id)) {
        return;
    }
    if arr.len() < 24 {
        arr.push(json!({ "id": id, "label": label }));
    }
}

fn handle_list_conversations(app: &AppHandle, conn: &Connection, cfg: &Config, args: &Value) -> Result<Value> {
    let kind_filter = args["kind"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let limit = args["limit"].as_u64().unwrap_or(20) as usize;
    let names = load_assistant_names(app);
    let conversations = delta::list_conversations(conn, cfg, &names, kind_filter, limit)?;
    Ok(json!({ "conversations": conversations, "count": conversations.len() }))
}

fn sanitize_clip(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if delta::sensitive(trimmed) {
        return "[已隐藏敏感内容]".into();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    if trimmed.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn duration_secs_between(start: &str, finish: Option<&str>) -> Option<i64> {
    let finish = finish?;
    let s = chrono::DateTime::parse_from_rfc3339(start).ok()?;
    let f = chrono::DateTime::parse_from_rfc3339(finish).ok()?;
    Some((f - s).num_seconds().max(0))
}

pub(super) fn inspect_scheduled_tasks_db(
    conn: &Connection,
    cfg: &Config,
    assistant_names: &HashMap<i64, String>,
    args: &Value,
) -> Result<(Value, Option<(i64, String)>)> {
    ensure!(cfg.scheduled_tasks, "主动整理未开启「定时任务」翻看范围");
    let action = args["action"].as_str().context("缺少 action")?;
    match action {
        "list" => {
            let filter = args["filter"].as_str().unwrap_or("all");
            ensure!(
                matches!(filter, "all" | "enabled" | "attention"),
                "filter 只能是 all、enabled 或 attention"
            );
            let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 50) as usize;
            let mut stmt = conn.prepare(
                "SELECT id, name, is_enabled, COALESCE(schedule_expr,''), assistant_id,
                        COALESCE(deliver_policy,'always'), COALESCE(run_count,0),
                        COALESCE(consecutive_failures,0), paused_reason, last_run_at, next_run_at
                 FROM scheduled_task
                 ORDER BY is_enabled DESC, consecutive_failures DESC, COALESCE(last_run_at, updated_time) DESC, id DESC
                 LIMIT 100",
            )?;
            let rows: Vec<(
                i64,
                String,
                bool,
                String,
                i64,
                String,
                i64,
                i64,
                Option<String>,
                Option<String>,
                Option<String>,
            )> = stmt
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut reason_stmt = conn.prepare(
                "SELECT CASE WHEN json_valid(outcome_json) THEN json_extract(outcome_json,'$.end_reason') END
                 FROM scheduled_task_run_outcome WHERE run_id=?1",
            )?;
            let mut run_stmt = conn.prepare(
                "SELECT run_id, status, notify, summary, error_message, started_time, finished_time,
                        conversation_id, delivery_error
                 FROM scheduled_task_run
                 WHERE task_id=?1
                 ORDER BY started_time DESC, id DESC
                 LIMIT 10",
            )?;
            let mut tasks = Vec::new();
            for (
                id,
                name,
                enabled,
                schedule_expr,
                assistant_id,
                deliver_policy,
                run_count,
                consecutive_failures,
                paused_reason,
                last_run_at,
                next_run_at,
            ) in rows
            {
                let runs: Vec<(
                    String,
                    String,
                    bool,
                    Option<String>,
                    Option<String>,
                    String,
                    Option<String>,
                    Option<i64>,
                    Option<String>,
                )> = run_stmt
                    .query_map([id], |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                            r.get(8)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;

                let (mut delivered, mut quiet, mut failed, mut skipped, mut missed, mut cancelled) =
                    (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
                for (_, st, notify, _, _, _, _, _, _) in &runs {
                    match st.as_str() {
                        "delivered" => delivered += 1,
                        "quiet" => quiet += 1,
                        "success" if *notify => delivered += 1,
                        "success" => quiet += 1,
                        "failed" => failed += 1,
                        "skipped" => skipped += 1,
                        "missed" => missed += 1,
                        "cancelled" => cancelled += 1,
                        _ => {}
                    }
                }
                let reason: Option<String> = match runs.first() {
                    Some(run) => reason_stmt.query_row([&run.0], |r| r.get(0)).optional()?.flatten(),
                    None => None,
                };
                let last_run = runs.first().map(|(rid, st, notify, summary, err, started, finished, cid, del_err)| {
                    json!({
                        "run_id": rid,
                        "status": st,
                        "status_text": crate::scheduler::service::outcome_label(st, *notify, reason.as_deref(), del_err.is_some()),
                        "end_reason": reason,
                        "sent": notify,
                        "summary": summary.as_deref().map(|s| sanitize_clip(s, 200)),
                        "error": err.as_deref().map(|s| sanitize_clip(s, 300)),
                        "started_time": started,
                        "finished_time": finished,
                        "duration_secs": duration_secs_between(started, finished.as_deref()),
                        "conversation_id": cid,
                        "delivery_error": del_err.as_deref().map(|s| sanitize_clip(s, 200)),
                    })
                });
                let last_failed = runs
                    .first()
                    .is_some_and(|(_, st, _, _, _, _, _, _, del_err)| st == "failed" || del_err.is_some());
                let auto_paused = !enabled
                    && paused_reason
                        .as_deref()
                        .is_some_and(|r| r != "已完成" && r != "已手动暂停");
                let needs_attention = consecutive_failures >= 2 || auto_paused || last_failed || reason.as_deref() == Some("partial");

                if filter == "enabled" && !enabled {
                    continue;
                }
                if filter == "attention" && !needs_attention {
                    continue;
                }

                let assistant_name = assistant_names
                    .get(&assistant_id)
                    .cloned()
                    .unwrap_or_else(|| format!("助手 #{assistant_id}"));
                tasks.push(json!({
                    "task_id": id,
                    "name": sanitize_clip(&name, 120),
                    "enabled": enabled,
                    "schedule_expr": schedule_expr,
                    "assistant_id": assistant_id,
                    "assistant_name": assistant_name,
                    "deliver_policy": deliver_policy,
                    "run_count": run_count,
                    "consecutive_failures": consecutive_failures,
                    "paused_reason": paused_reason.as_deref().map(|s| sanitize_clip(s, 200)),
                    "needs_attention": needs_attention,
                    "last_run_at": last_run_at,
                    "next_run_at": next_run_at,
                    "recent_stats": {
                        "sample_size": runs.len(),
                        "delivered": delivered,
                        "quiet": quiet,
                        "failed": failed,
                        "skipped": skipped,
                        "missed": missed,
                        "cancelled": cancelled,
                    },
                    "last_run": last_run,
                }));
                if tasks.len() >= limit {
                    break;
                }
            }
            Ok((json!({ "tasks": tasks, "count": tasks.len(), "filter": filter }), None))
        }
        "detail" => {
            let task_id = args["task_id"].as_i64().context("detail 缺少 task_id")?;
            let run_limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 30) as i64;
            let task = conn
                .query_row(
                    "SELECT name, is_enabled, COALESCE(schedule_expr,''), assistant_id, task_prompt,
                            COALESCE(deliver_policy,'always'), COALESCE(deliver_to,'owner_chat'),
                            COALESCE(butler_mode,0), ends_at, max_runs, COALESCE(run_count,0),
                            COALESCE(missed_policy,'run_once'), COALESCE(consecutive_failures,0),
                            paused_reason, last_run_at, next_run_at, updated_time
                     FROM scheduled_task WHERE id=?1",
                    [task_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, bool>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, String>(6)?,
                            r.get::<_, bool>(7)?,
                            r.get::<_, Option<String>>(8)?,
                            r.get::<_, Option<i64>>(9)?,
                            r.get::<_, i64>(10)?,
                            r.get::<_, String>(11)?,
                            r.get::<_, i64>(12)?,
                            r.get::<_, Option<String>>(13)?,
                            r.get::<_, Option<String>>(14)?,
                            r.get::<_, Option<String>>(15)?,
                            r.get::<_, String>(16)?,
                        ))
                    },
                )
                .optional()?
                .with_context(|| format!("定时任务 #{task_id} 不存在"))?;
            let (
                name,
                enabled,
                schedule_expr,
                assistant_id,
                task_prompt,
                deliver_policy,
                deliver_to,
                butler_mode,
                ends_at,
                max_runs,
                run_count,
                missed_policy,
                consecutive_failures,
                paused_reason,
                last_run_at,
                next_run_at,
                updated_time,
            ) = task;

            let mut run_stmt = conn.prepare(
                "SELECT run_id, status, notify, summary, error_message, scheduled_for,
                        started_time, finished_time, conversation_id, delivery_error
                 FROM scheduled_task_run
                 WHERE task_id=?1
                 ORDER BY started_time DESC, id DESC
                 LIMIT ?2",
            )?;
            let mut loop_stmt = conn.prepare(
                "SELECT content FROM scheduled_task_log
                 WHERE task_id=?1 AND run_id=?2 AND message_type='loop_done'
                 ORDER BY id DESC LIMIT 1",
            )?;
            let mut warn_stmt = conn.prepare(
                "SELECT count(*) FROM scheduled_task_log
                 WHERE task_id=?1 AND run_id=?2
                   AND message_type IN ('error','timeout','max_rounds','loop_stuck','loop_nudge','llm_retry')",
            )?;
            let runs_raw: Vec<_> = run_stmt
                .query_map(params![task_id, run_limit], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, Option<i64>>(8)?,
                        r.get::<_, Option<String>>(9)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut reason_stmt = conn.prepare(
                "SELECT CASE WHEN json_valid(outcome_json) THEN json_extract(outcome_json,'$.end_reason') END
                 FROM scheduled_task_run_outcome WHERE run_id=?1",
            )?;
            let mut runs = Vec::with_capacity(runs_raw.len());
            for (rid, st, notify, summary, err, scheduled_for, started, finished, cid, del_err) in runs_raw {
                let loop_done: Option<String> = loop_stmt
                    .query_row(params![task_id, &rid], |r| r.get(0))
                    .optional()?;
                let warning_log_count: i64 = warn_stmt
                    .query_row(params![task_id, &rid], |r| r.get(0))
                    .unwrap_or(0);
                let reason: Option<String> = reason_stmt.query_row([&rid], |r| r.get(0)).optional()?.flatten();
                runs.push(json!({
                    "run_id": rid,
                    "status": st,
                    "status_text": crate::scheduler::service::outcome_label(&st, notify, reason.as_deref(), del_err.is_some()),
                    "end_reason": reason,
                    "sent": notify,
                    "summary": summary.as_deref().map(|s| sanitize_clip(s, 260)),
                    "error": err.as_deref().map(|s| sanitize_clip(s, 400)),
                    "scheduled_for": scheduled_for,
                    "started_time": started,
                    "finished_time": finished,
                    "duration_secs": duration_secs_between(&started, finished.as_deref()),
                    "conversation_id": cid,
                    "delivery_error": del_err.as_deref().map(|s| sanitize_clip(s, 240)),
                    "loop_summary": loop_done.as_deref().map(|s| sanitize_clip(s, 200)),
                    "warning_log_count": warning_log_count,
                }));
            }
            let safe_name = sanitize_clip(&name, 120);
            let assistant_name = assistant_names
                .get(&assistant_id)
                .cloned()
                .unwrap_or_else(|| format!("助手 #{assistant_id}"));
            let payload = json!({
                "task_id": task_id,
                "name": safe_name,
                "enabled": enabled,
                "schedule_expr": schedule_expr,
                "assistant_id": assistant_id,
                "assistant_name": assistant_name,
                "task_prompt": sanitize_clip(&task_prompt, 4000),
                "deliver_policy": deliver_policy,
                "deliver_to": deliver_to,
                "butler_mode": butler_mode,
                "ends_at": ends_at,
                "max_runs": max_runs,
                "run_count": run_count,
                "missed_policy": missed_policy,
                "consecutive_failures": consecutive_failures,
                "paused_reason": paused_reason.as_deref().map(|s| sanitize_clip(s, 200)),
                "last_run_at": last_run_at,
                "next_run_at": next_run_at,
                "updated_time": updated_time,
                "runs": runs,
            });
            Ok((payload, Some((task_id, safe_name))))
        }
        "run_logs" => {
            let task_id = args["task_id"].as_i64().context("run_logs 缺少 task_id")?;
            let run_id = args["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("run_logs 缺少 run_id")?;
            let limit = args["limit"].as_u64().unwrap_or(40).clamp(1, 100) as i64;
            let name: String = conn
                .query_row("SELECT name FROM scheduled_task WHERE id=?1", [task_id], |r| r.get(0))
                .optional()?
                .with_context(|| format!("定时任务 #{task_id} 不存在"))?;
            let total_logs: i64 = conn.query_row(
                "SELECT count(*) FROM scheduled_task_log WHERE task_id=?1 AND run_id=?2",
                params![task_id, run_id],
                |r| r.get(0),
            )?;
            let mut stmt = conn.prepare(
                "SELECT id, message_type, content, created_time
                 FROM scheduled_task_log
                 WHERE task_id=?1 AND run_id=?2
                 ORDER BY id DESC
                 LIMIT ?3",
            )?;
            let mut rows: Vec<(i64, String, String, String)> = stmt
                .query_map(params![task_id, run_id, limit], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.reverse();
            let logs: Vec<Value> = rows
                .into_iter()
                .map(|(id, message_type, content, created_time)| {
                    json!({
                        "id": id,
                        "type": message_type,
                        "content": sanitize_clip(&content, 800),
                        "time": created_time,
                    })
                })
                .collect();
            let safe_name = sanitize_clip(&name, 120);
            let payload = json!({
                "task_id": task_id,
                "task_name": safe_name,
                "run_id": run_id,
                "total_logs": total_logs,
                "truncated": total_logs > logs.len() as i64,
                "logs": logs,
            });
            Ok((payload, Some((task_id, safe_name))))
        }
        other => bail!("不支持的 proactive_scheduled_tasks action: {other}"),
    }
}

fn handle_scheduled_tasks(
    app: &AppHandle,
    conn: &mut Connection,
    cfg: &Config,
    session: i64,
    args: &Value,
) -> Result<Value> {
    let names = load_assistant_names(app);
    let (payload, inspected) = inspect_scheduled_tasks_db(conn, cfg, &names, args)?;
    if let Some((task_id, label)) = inspected {
        update_run_trace(conn, session, |doc| {
            if args["action"] == "detail" {
                doc["schedule_checks"][task_id.to_string()] = json!({
                    "run": payload["runs"][0]["run_id"],
                    "status": payload["runs"][0]["status"],
                    "updated": payload["updated_time"],
                });
            }
            let list = doc
                .as_object_mut()
                .unwrap()
                .entry("inspected_scheduled_tasks")
                .or_insert_with(|| json!([]));
            if let Some(arr) = list.as_array_mut() {
                push_unique_labeled(arr, task_id, &label);
            }
        })?;
    }
    Ok(payload)
}

fn handle_read_thread(
    app: &AppHandle,
    conn: &mut Connection,
    cfg: &Config,
    session: i64,
    args: &Value,
) -> Result<Value> {
    let cid = args["conversation_id"].as_i64().context("缺少 conversation_id")?;
    let before = args["before_position"].as_i64().filter(|&v| v > 0);
    let after = args["after_position"].as_i64().filter(|&v| v > 0);
    let around = args["around_position"].as_i64().filter(|&v| v > 0);
    let limit = args["limit"].as_u64().unwrap_or(16) as usize;
    let names = load_assistant_names(app);
    let mcp = crate::db::mcp_db::MCPDatabase::new(app)?;
    let page = delta::read_thread(conn, &mcp.conn, cfg, &names, cid, before, after, around, limit)?;
    let display = if !page.name.trim().is_empty() {
        page.name.clone()
    } else if !page.assistant_name.trim().is_empty() {
        page.assistant_name.clone()
    } else {
        format!("会话 #{cid}")
    };
    update_run_trace(conn, session, |doc| {
        let list = doc
            .as_object_mut()
            .unwrap()
            .entry("read_conversations")
            .or_insert_with(|| json!([]));
        if let Some(arr) = list.as_array_mut() {
            push_unique_labeled(arr, cid, &display);
        }
    })?;
    Ok(serde_json::to_value(page)?)
}

async fn handle_list_assistants(app: &AppHandle, chief: i64) -> Result<Value> {
    let assistant_db = crate::db::assistant_db::AssistantDatabase::new(app)?;
    let llm_db = crate::db::llm_db::LLMDatabase::new(app).ok();
    let assistants = assistant_db.get_assistants()?;
    let mut items = Vec::with_capacity(assistants.len());
    for a in assistants {
        let mut workspaces: Vec<String> = assistant_db
            .get_assistant_workspaces(a.id)
            .unwrap_or_default()
            .into_iter()
            .map(|w| w.path)
            .collect();
        if let Some(ref ldb) = llm_db {
            if let Ok(Some(cwd)) = crate::api::assistant_api::configured_agent_workspace(&assistant_db, ldb, a.id) {
                let cwd_str = cwd.to_string_lossy().to_string();
                if !cwd_str.is_empty() && !workspaces.iter().any(|w| w == &cwd_str) {
                    workspaces.push(cwd_str);
                }
            }
        }
        let desc = a.description.as_deref().unwrap_or_default();
        let safe_desc: String = if delta::sensitive(desc) {
            String::new()
        } else {
            desc.chars().take(240).collect()
        };
        items.push(json!({
            "assistant_id": a.id,
            "name": a.name,
            "description": safe_desc,
            "assistant_type": a.assistant_type,
            "is_chief": crate::api::butler_api::is_butler_system_assistant(&a),
            "workspaces": workspaces,
        }));
    }
    let trusted_raw = crate::db::system_db::SystemDatabase::new(app)
        .ok()
        .and_then(|db| db.get_feature_config("experimental", "butler_trusted_workspaces").ok().flatten())
        .map(|c| c.value)
        .unwrap_or_default();
    let butler_workspaces: Vec<Value> = crate::api::butler_api::parse_trusted_workspaces(&trusted_raw)
        .into_iter()
        .map(|w| json!({ "path": w.path, "description": w.description }))
        .collect();
    let installed_skills: Vec<Value> = crate::skills::collect_all_skills_for_assistant(app, chief, &[])
        .await
        .map(|info| {
            info.enabled_skills
                .into_iter()
                .take(80)
                .map(|s| {
                    let desc = s.metadata.description.as_deref().unwrap_or_default();
                    let safe = if delta::sensitive(desc) {
                        String::new()
                    } else {
                        desc.chars().take(120).collect()
                    };
                    json!({
                        "identifier": s.identifier,
                        "name": s.display_name,
                        "description": safe,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "assistants": items,
        "butler_trusted_workspaces": butler_workspaces,
        "installed_skills": installed_skills,
    }))
}

fn handle_usage_stats(app: &AppHandle, conn: &Connection, cfg: &Config, args: &Value) -> Result<Value> {
    let days = args["days"].as_u64().unwrap_or(7).clamp(1, 30) as u32;
    let assistant_filter = args["assistant_id"].as_i64().filter(|&v| v > 0);
    let conv_filter = args["conversation_id"].as_i64().filter(|&v| v > 0);
    let mcp = crate::db::mcp_db::MCPDatabase::new(app)?;
    let names = load_assistant_names(app);
    usage::detailed_stats(
        conn,
        &mcp.conn,
        cfg,
        &names,
        days,
        Local::now().timestamp(),
        assistant_filter,
        conv_filter,
    )
}

fn record_checked_watch(tx: &rusqlite::Transaction<'_>, session: i64, w: &watch::Watch, args: &Value) -> Result<()> {
    if let Some(ids) = args["keep_notice_ids"].as_array().filter(|ids| !ids.is_empty()) {
        watch::confirm_notices(tx, w, ids)?;
    }
    tx.execute(
        "UPDATE butler_proactive_run SET scanned=scanned+1,
             trace_json=json_set(trace_json,'$.checked_watches',
                 json_insert(COALESCE(json_extract(trace_json,'$.checked_watches'),'[]'),
                             '$[#]',json_object('id',?2,'label',?3)))
         WHERE conversation_id=?1 AND COALESCE(json_array_length(trace_json,'$.checked_watches'),0)<24
           AND NOT EXISTS(SELECT 1 FROM json_each(trace_json,'$.checked_watches') WHERE json_extract(value,'$.id')=?2)",
        params![session, w.id, w.title],
    )?;
    Ok(())
}

fn handle_watch(conn: &mut Connection, session: i64, now_ts: i64, args: &Value) -> Result<Value> {
    let action = args["action"].as_str().context("缺少 action")?;
    if action == "list" {
        let include_closed = args["include_closed"].as_bool().unwrap_or(false);
        let watches = watch::list(conn, include_closed)?;
        return Ok(json!({ "watches": watches, "count": watches.len() }));
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let running: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM butler_proactive_run WHERE conversation_id=?1 AND status='running')",
        [session], |r| r.get(0),
    )?;
    ensure!(running, "本轮巡检已结束或已交接，无法写入关注对象");
    let receipt = match action {
        "upsert" => {
            let watch_kind = args["watch_kind"].as_str().context("upsert 缺少 watch_kind")?;
            let title = args["title"].as_str().context("upsert 缺少 title")?;
            let target_ref = args["target_ref"].as_str().context("upsert 缺少 target_ref")?;
            let check_instruction = args["check_instruction"].as_str().unwrap_or("");
            let check_interval_hours = args["check_interval_hours"]
                .as_u64()
                .map(|v| v as u32)
                .unwrap_or(watch::DEFAULT_INTERVAL_HOURS);
            let result = watch::CheckResult::new(args["last_state_json"].as_str(), args["last_summary"].as_str())?;
            let source_conversation_id = args["source_conversation_id"].as_i64().filter(|&v| v > 0);
            let source_message_id = args["source_message_id"].as_i64().filter(|&v| v > 0);
            let owner_assistant_id = args["owner_assistant_id"].as_i64().filter(|&v| v > 0);
            let check_immediately = args["check_immediately"].as_bool().unwrap_or(false);
            let (w, created) = watch::upsert(
                &tx,
                now_ts,
                watch::UpsertWatchInput {
                    watch_kind,
                    title,
                    target_ref,
                    check_instruction,
                    check_interval_hours,
                    result,
                    source_conversation_id,
                    source_message_id,
                    owner_assistant_id,
                    check_immediately,
                },
            )?;
            if result.reported() {
                record_checked_watch(&tx, session, &w, args)?;
            }
            json!({ "watch": w, "created": created })
        }
        "update" | "resolve" => {
            let id = args["id"].as_i64().context("缺少 id")?;
            let revision = args["revision"].as_i64().context("缺少 revision")?;
            let result = watch::CheckResult::new(args["last_state_json"].as_str(), args["last_summary"].as_str())?;
            let updated = watch::update(
                &tx,
                now_ts,
                watch::UpdateWatchInput {
                    id,
                    revision,
                    title: args["title"].as_str(),
                    check_instruction: args["check_instruction"].as_str(),
                    check_interval_hours: args["check_interval_hours"].as_u64().map(|v| v as u32),
                    result,
                    status: if action == "resolve" { Some("resolved") } else { args["status"].as_str() },
                },
            )?;
            if result.reported() {
                record_checked_watch(&tx, session, &updated, args)?;
            }
            if action == "resolve" {
                json!({ "id": id, "action": action, "ok": true })
            } else {
                json!({ "watch": updated, "updated": true })
            }
        }
        "pause" | "resume" => {
            let id = args["id"].as_i64().context("缺少 id")?;
            let revision = args["revision"].as_i64().context("缺少 revision")?;
            watch::apply_action(&tx, now_ts, id, revision, action)?;
            json!({ "id": id, "action": action, "ok": true })
        }
        "remove" => {
            let id = args["id"].as_i64().context("remove 缺少 id")?;
            let revision = args["revision"].as_i64().context("remove 缺少 revision")?;
            watch::apply_action(&tx, now_ts, id, revision, "delete")?;
            json!({ "id": id, "removed": true })
        }
        other => bail!("不支持的 proactive_watch action: {other}"),
    };
    tx.commit()?;
    Ok(receipt)
}

fn current_run_id(conn: &Connection, session: i64) -> String {
    conn.query_row(
        "SELECT id FROM butler_proactive_run WHERE conversation_id=?1 ORDER BY started_at DESC LIMIT 1",
        [session],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or_default()
}

fn memory_to_json(conn: &Connection, m: &crate::db::butler_memory::Memory) -> Value {
    let source_count = crate::db::butler_memory::list_sources(conn, m.id)
        .map(|s| s.len())
        .unwrap_or(0);
    json!({
        "id": m.id,
        "revision": m.revision,
        "scope_type": m.scope_type,
        "scope_id": m.scope_id,
        "content": m.content,
        "origin": m.origin,
        "created_at": m.created_at,
        "updated_at": m.updated_at,
        "source_count": source_count,
    })
}

fn recall_scope_page(
    conn: &mut Connection, session: i64, scope: crate::db::butler_memory::Scope,
    query: &str, offset: usize, limit: usize,
) -> Result<Value> {
    let (scope_type, id) = memory::scope_key(scope);
    let scope_id = (id > 0).then_some(id);
    let snapshot = crate::db::butler_memory::list_scope(conn, scope)?;
    let digest = memory::snapshot_digest(&snapshot);
    let all_in_scope: Vec<_> = snapshot
            .into_iter()
            .filter(|m| !delta::sensitive(&m.content))
            .filter(|m| query.is_empty() || m.content.contains(query))
            .collect();
    let total = all_in_scope.len();
    let memories: Vec<Value> = all_in_scope
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|m| memory_to_json(conn, &m))
        .collect();
    let mut response = json!({
        "scope_type": scope_type,
        "scope_id": scope_id,
        "memories": memories,
        "count": memories.len(),
        "total": total,
    });
    // 查助手私有或群记忆时一并附带全局记忆列表，便于识别与全局重复的条目（但绝不泄露其他助手隐私）。
    if scope != crate::db::butler_memory::Scope::Global {
        let global_memories: Vec<Value> =
            crate::db::butler_memory::list_scope(conn, crate::db::butler_memory::Scope::Global)?
                .into_iter()
                .filter(|m| !delta::sensitive(&m.content))
                .take(60)
                .map(|m| memory_to_json(conn, &m))
                .collect();
        response["global_memories"] = json!(global_memories);
    }
    // 搜索、附带的全局示例、跳页都不能充当对这个范围的完整检查。
    if query.is_empty() {
        update_run_trace(conn, session, |doc| {
            let page = &mut doc["memory_reads"][format!("{scope_type}:{id}")];
            let next = if page["digest"] == digest {
                page["next"].as_u64().unwrap_or(0) as usize
            } else {
                0
            };
            if offset <= next {
                let read = next.max(offset + memories.len());
                *page = json!({"digest": digest, "next": read, "complete": read == total});
            }
        })?;
    }
    Ok(response)
}

fn handle_memory(
    app: &AppHandle,
    conn: &mut Connection,
    cfg: &Config,
    chief: i64,
    session: i64,
    args: &Value,
) -> Result<Value> {
    let action = args["action"].as_str().context("缺少 action")?;
    match action {
        "recall" => {
            let query = args["query"].as_str().map(str::trim).unwrap_or("");
            let limit = args["limit"].as_u64().unwrap_or(60).clamp(1, 100) as usize;
            let offset = args["offset"].as_u64().unwrap_or(0) as usize;

            if let Some(scope_type) = args["scope_type"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                let scope_id = args["scope_id"].as_i64();
                let scope = memory::scope_from_parts(scope_type, scope_id)?;
                memory::ensure_scope_authorized(cfg, chief, scope)?;
                return recall_scope_page(conn, session, scope, query, offset, limit);
            }

            let viewer = if let Some(cid) = args["conversation_id"].as_i64() {
                let row: Option<(String, Option<i64>)> = conn
                    .query_row("SELECT conversation_kind, assistant_id FROM conversation WHERE id=?1", [cid], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })
                    .optional()?;
                match row {
                    Some((kind, _)) if kind == "butler_group" => {
                        ensure!(cfg.groups, "群聊不在当前扫描范围内");
                        Viewer::Group(cid)
                    }
                    Some((kind, assistant)) if kind == "butler_contact" => {
                        ensure!(cfg.private_chats, "联系人私聊不在当前扫描范围内");
                        Viewer::Assistant(assistant.unwrap_or(chief))
                    }
                    _ => Viewer::Assistant(chief),
                }
            } else {
                Viewer::Assistant(chief)
            };
            let all_visible: Vec<crate::db::butler_memory::Memory> =
                crate::db::butler_memory::list(conn, viewer)?
                    .into_iter()
                    .filter(|m| !delta::sensitive(&m.content))
                    .filter(|m| query.is_empty() || m.content.contains(query))
                    .collect();
            let total = all_visible.len();
            let memories: Vec<Value> = all_visible
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|m| memory_to_json(conn, &m))
                .collect();
            Ok(json!({ "memories": memories, "count": memories.len(), "total": total }))
        }
        "remember" => {
            let content = args["content"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("缺少记忆内容 content")?;
            ensure!(content.chars().count() <= 300, "记忆内容超过 300 字上限");
            ensure!(!delta::sensitive(content), "记忆内容含疑似敏感信息，禁止保存");
            let source = verify_source_from_args(conn, cfg, args)?;
            let global = args["global"].as_bool().unwrap_or(false);
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let undone_before: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM butler_proactive_evidence WHERE conversation_id=?1 AND source_position=?2 AND kind='memory' AND quote=?3)",
                params![source.conversation, source.position, source.text],
                |r| r.get(0),
            )?;
            if undone_before {
                return Ok(json!({ "saved": false, "reason": "该原话曾整理并被用户撤销，跳过重复写入" }));
            }
            let evidence_kind = serde_json::to_string(&("memory", content))?;
            if tx.execute(
                "INSERT OR IGNORE INTO butler_proactive_evidence VALUES(?1,?2,?3,?4)",
                params![source.conversation, source.position, evidence_kind, source.text],
            )? == 0
            {
                return Ok(json!({ "saved": false, "reason": "相同来源与内容的记忆已整理过" }));
            }
            memory::save(&tx, &source, chief, content, None, global)?;
            tx.commit()?;
            crate::sync::schedule_sync_after_local_change(app);
            let _ = app.emit(crate::api::butler_memory::CHANGED_EVENT, ());
            Ok(json!({ "saved": true, "action": "remember", "content": content }))
        }
        "update" => {
            let content = args["content"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("缺少记忆内容 content")?;
            ensure!(content.chars().count() <= 300, "记忆内容超过 300 字上限");
            ensure!(!delta::sensitive(content), "记忆内容含疑似敏感信息，禁止保存");
            let id = args["id"].as_i64().context("update 缺少 id")?;
            let revision = args["revision"].as_i64().context("update 缺少 revision")?;
            let has_chat_source = args.get("source_conversation_id").and_then(Value::as_i64).is_some()
                || args.get("quote").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
            let mut merge_from = Vec::new();
            if let Some(arr) = args.get("merge_from").and_then(Value::as_array) {
                ensure!(arr.len() <= 10, "单次最多合并 10 条记忆");
                for item in arr {
                    let mid = item["id"].as_i64().context("merge_from 项缺少 id")?;
                    let mrev = item["revision"].as_i64().context("merge_from 项缺少 revision")?;
                    merge_from.push((mid, mrev));
                }
            }

            if has_chat_source && merge_from.is_empty() {
                let source = verify_source_from_args(conn, cfg, args)?;
                let global = args["global"].as_bool().unwrap_or(false);
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                memory::save(&tx, &source, chief, content, Some((id, revision)), global)?;
                tx.commit()?;
                crate::sync::schedule_sync_after_local_change(app);
                let _ = app.emit(crate::api::butler_memory::CHANGED_EVENT, ());
                return Ok(json!({ "saved": true, "action": "update", "id": id, "content": content }));
            }

            let reason = args["reason"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("存量记忆整理/合并 update 必须提供 reason（若基于新对话更正请提供 source_conversation_id/source_position/quote）")?;
            let run_id = current_run_id(conn, session);
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (updated, log_id, copied_sources) = memory::tidy_update(
                &tx,
                cfg,
                chief,
                &run_id,
                id,
                revision,
                content,
                &merge_from,
                reason,
            )?;
            tx.commit()?;
            crate::sync::schedule_sync_after_local_change(app);
            let _ = app.emit(crate::api::butler_memory::CHANGED_EVENT, ());
            Ok(json!({
                "saved": true,
                "action": "update",
                "id": updated.id,
                "revision": updated.revision,
                "content": updated.content,
                "merged_count": merge_from.len(),
                "inherited_sources": copied_sources,
                "tidy_log_id": log_id,
            }))
        }
        "forget" => {
            let id = args["id"].as_i64().context("forget 缺少 id")?;
            let revision = args["revision"].as_i64().context("forget 缺少 revision")?;
            let reason = args["reason"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("forget 必须提供 reason 说明移除原因")?;
            let merged_into_id = args["merged_into_id"].as_i64();
            let run_id = current_run_id(conn, session);
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let log_id = memory::tidy_forget(&tx, cfg, chief, &run_id, id, revision, reason, merged_into_id)?;
            tx.commit()?;
            crate::sync::schedule_sync_after_local_change(app);
            let _ = app.emit(crate::api::butler_memory::CHANGED_EVENT, ());
            Ok(json!({
                "removed": true,
                "action": "forget",
                "id": id,
                "tidy_log_id": log_id,
            }))
        }
        other => bail!("不支持的 proactive_memory action: {other}"),
    }
}

fn handle_track(
    app: &AppHandle,
    conn: &mut Connection,
    cfg: &Config,
    session: i64,
    args: &Value,
) -> Result<Value> {
    let action = args["action"].as_str().context("缺少 action")?;
    let today = Local::now().date_naive();
    match action {
        "list" => {
            let items = topics::active(conn, cfg)?;
            Ok(json!({ "items": items, "count": items.len() }))
        }
        "create" => {
            let title = args["title"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("缺少 title")?;
            let detail = args["detail"].as_str().unwrap_or("").trim();
            let tracking_summary = args["tracking_summary"].as_str().unwrap_or("").trim();
            ensure!(title.chars().count() <= 300, "事项标题过长");
            ensure!(detail.chars().count() <= 16_000, "事项详情/简报超过 16000 字上限");
            ensure!(tracking_summary.chars().count() <= 1000, "事项追踪摘要过长");
            ensure!(
                ![title, detail, tracking_summary].iter().any(|s| delta::sensitive(s)),
                "事项内容含疑似敏感信息"
            );
            let date = args["date"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let lunar = args["lunar"].as_bool().unwrap_or(false);
            let yearly = args["yearly"].as_bool().unwrap_or(false);
            let lead_days = args["lead_days"].as_u64().unwrap_or(0) as u32;
            let high_priority = args["high_priority"].as_bool().unwrap_or(false);
            ensure!(lead_days <= 366, "提前天数超过 366 天上限");
            ensure!(!yearly || date.is_some(), "年度事项缺少日期");
            let kind = match args["kind"].as_str() {
                Some(k @ ("open_loop" | "milestone" | "prep_topic")) => k,
                Some(other) => bail!("无效的事项类型：{other}"),
                None => {
                    if yearly {
                        "milestone"
                    } else if date.is_some() && (lead_days > 0 || !detail.is_empty()) {
                        "prep_topic"
                    } else {
                        "open_loop"
                    }
                }
            };
            let occurrence = match date {
                Some(raw) => runner::event_date(raw, yearly, lunar, today)?,
                None => today,
            };
            let next_check = occurrence - Duration::days(lead_days.into());
            let evidence = resolve_evidence(app, conn, cfg, args)?;
            let owner = evidence.owner();
            let src_conv = evidence.conversation_id();
            let src_pos = evidence.position();
            let src_kind = evidence.source_kind().to_owned();
            let src_quote = evidence.evidence_quote().to_owned();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let evidence_kind = serde_json::to_string(&(kind, title, date, yearly, lunar, ""))?;
            let _ = tx.execute(
                "INSERT OR IGNORE INTO butler_proactive_evidence VALUES(?1,?2,?3,?4)",
                params![src_conv, src_pos, evidence_kind, src_quote],
            )?;
            let mut final_title = title.to_owned();
            let mut ordinal = 1usize;
            let existing_id: Option<i64> = loop {
                let row: Option<(i64, bool)> = tx
                    .query_row(
                        "SELECT id, event_date IS ?5 AND yearly=?6 AND (calendar_type='lunar')=?7
                         FROM butler_proactive_item WHERE source_conversation_id=?1 AND
                         coalesce(source_message_id,(SELECT seq FROM butler_chat_group_message WHERE id=source_group_post_id),source_position)=?2
                         AND kind=?3 AND title=?4",
                        params![src_conv, src_pos, kind, final_title, date, yearly, lunar],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match row {
                    None => break None,
                    Some((id, true)) => break Some(id),
                    Some((_, false)) => {
                        ordinal += 1;
                        final_title = match (date, ordinal) {
                            (Some(d), 2) => format!("{title}（{d}）"),
                            _ => format!("{title}（{ordinal}）"),
                        };
                    }
                }
            };
            if let Some(id) = existing_id {
                return Ok(json!({ "item_id": id, "created": false, "reason": "相同事项已存在" }));
            }
            let item_uuid = uuid::Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO butler_proactive_item(uuid,kind,title,detail,tracking_summary,source_conversation_id,source_position,owner_assistant_id,
                 event_date,yearly,calendar_type,lead_days,next_check_at,action_prompt,updated_at,source_message_id,source_group_post_id,high_priority)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'',unixepoch(),
                    CASE WHEN ?14 NOT IN ('butler_group','watch','scheduled_task') AND ?7>0 THEN ?7 END,
                    CASE WHEN ?14='butler_group' THEN (SELECT id FROM butler_chat_group_message WHERE group_id=?6 AND seq=?7) END,?15)",
                params![
                    item_uuid, kind, final_title, detail, tracking_summary,
                    src_conv, src_pos, owner,
                    date, yearly, if lunar { "lunar" } else { "solar" },
                    lead_days, next_check.to_string(), src_kind, high_priority
                ],
            )?;
            let item_id = tx.last_insert_rowid();
            if let Some(conv_source) = evidence.conversation_source() {
                topics::link(&tx, item_id, conv_source, &conv_source.text)?;
            }
            if !detail.is_empty() && kind == "prep_topic" {
                tx.execute(
                    "INSERT INTO message(conversation_id,message_type,content,metadata_json,token_count)
                     VALUES(?1,'response',?2,json_object('origin','proactive_brief','item_id',?3),0)",
                    params![session, detail, item_id],
                )?;
                tx.execute(
                    "UPDATE butler_proactive_item SET prep_message_id=?2 WHERE id=?1",
                    params![item_id, tx.last_insert_rowid()],
                )?;
            }
            delivery::schedule(&tx, Local::now(), cfg)?;
            let (_, waking_items) = topics::waking_jobs(&tx, cfg, Some(item_id))?;
            tx.commit()?;
            crate::sync::schedule_sync_after_local_change(app);
            let _ = app.emit("butler_proactive_changed", ());
            Ok(json!({ "item_id": item_id, "revision": 1, "created": true, "kind": kind, "title": final_title, "waking_items": waking_items }))
        }
        "update" => {
            let id = args["id"].as_i64().context("update 缺少 id")?;
            let revision = args["revision"].as_i64().context("update 缺少 revision")?;
            let extra_source = if args.get("source_conversation_id").and_then(Value::as_i64).is_some() {
                match resolve_evidence(app, conn, cfg, args)? {
                    ResolvedEvidence::Conversation(src) => Some(src),
                    ResolvedEvidence::Watch { .. } | ResolvedEvidence::ScheduledTask { .. } => None,
                }
            } else {
                None
            };
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (cur_rev, cur_title, cur_detail, cur_summary, cur_date, cur_yearly, cur_calendar, cur_lead, cur_hp): (
                i64, String, String, String, Option<String>, bool, String, u32, bool,
            ) = tx
                .query_row(
                    "SELECT revision,title,detail,tracking_summary,event_date,yearly,calendar_type,lead_days,high_priority
                     FROM butler_proactive_item WHERE id=?1 AND status='active' AND kind!='proposal'",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
                )
                .optional()?
                .with_context(|| format!("事项 #{id} 不存在或已关闭"))?;
            ensure!(cur_rev == revision, "事项版本已变更，请先 list 获取最新 revision");

            let new_title = args["title"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&cur_title);
            let new_detail = args["detail"].as_str().map(str::trim).unwrap_or(&cur_detail);
            let new_summary = args["tracking_summary"].as_str().map(str::trim).unwrap_or(&cur_summary);
            ensure!(new_title.chars().count() <= 300 && new_detail.chars().count() <= 16_000 && new_summary.chars().count() <= 1000, "事项内容超限");
            ensure!(![new_title, new_detail, new_summary].iter().any(|s| delta::sensitive(s)), "事项内容含疑似敏感信息");

            let new_date = match args.get("date") {
                Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_owned()),
                Some(Value::String(_)) | Some(Value::Null) => None,
                _ => cur_date.clone(),
            };
            let new_yearly = args["yearly"].as_bool().unwrap_or(cur_yearly);
            let new_lunar = args["lunar"].as_bool().unwrap_or(cur_calendar == "lunar");
            let new_lead = args["lead_days"].as_u64().map(|v| v as u32).unwrap_or(cur_lead);
            let new_hp = args["high_priority"].as_bool().unwrap_or(cur_hp);
            ensure!(new_lead <= 366, "提前天数超限");
            ensure!(!new_yearly || new_date.is_some(), "年度事项缺少日期");

            let timing_changed = new_date != cur_date
                || new_yearly != cur_yearly
                || (if new_lunar { "lunar" } else { "solar" }) != cur_calendar
                || new_lead != cur_lead;
            let next_check = if timing_changed {
                let occ = match new_date.as_deref() {
                    Some(raw) => runner::event_date(raw, new_yearly, new_lunar, today)?,
                    None => today,
                };
                Some((occ - Duration::days(new_lead.into())).to_string())
            } else {
                None
            };
            tx.execute(
                "UPDATE butler_proactive_item SET title=?2,detail=?3,tracking_summary=?4,event_date=?5,yearly=?6,
                 calendar_type=?7,lead_days=?8,high_priority=?9,next_check_at=COALESCE(?10,next_check_at),
                 revision=revision+1,updated_at=unixepoch() WHERE id=?1",
                params![
                    id, new_title, new_detail, new_summary, new_date, new_yearly,
                    if new_lunar { "lunar" } else { "solar" }, new_lead, new_hp, next_check
                ],
            )?;
            if timing_changed {
                topics::reset_schedule(&tx, id)?;
                delivery::schedule(&tx, Local::now(), cfg)?;
            }
            if let Some(src) = &extra_source {
                topics::link(&tx, id, src, &src.text)?;
                tx.execute(
                    "UPDATE butler_proactive_item SET owner_assistant_id=NULL,updated_at=unixepoch()
                     WHERE id=?1 AND owner_assistant_id IS NOT NULL AND EXISTS(
                         SELECT 1 FROM butler_proactive_source WHERE item_id=?1 AND conversation_id!=butler_proactive_item.source_conversation_id
                     )",
                    [id],
                )?;
            }
            let waking_items = if timing_changed {
                topics::waking_jobs(&tx, cfg, Some(id))?.1
            } else {
                vec![]
            };
            tx.commit()?;
            crate::sync::schedule_sync_after_local_change(app);
            let _ = app.emit("butler_proactive_changed", ());
            Ok(json!({ "item_id": id, "revision": cur_rev + 1, "updated": true, "waking_items": waking_items }))
        }
        "dismiss" => {
            let id = args["id"].as_i64().context("dismiss 缺少 id")?;
            let revision = args["revision"].as_i64().context("dismiss 缺少 revision")?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = tx.execute(
                "UPDATE butler_proactive_item SET status='dismissed',next_check_at=NULL,revision=revision+1,updated_at=unixepoch()
                 WHERE id=?1 AND revision=?2 AND status='active'",
                params![id, revision],
            )?;
            ensure!(changed == 1, "事项不存在、已关闭或版本不匹配");
            tx.execute(
                "UPDATE butler_proactive_delivery_queue SET status='cancelled' WHERE item_id=?1 AND status='queued'",
                [id],
            )?;
            tx.commit()?;
            crate::sync::schedule_sync_after_local_change(app);
            let _ = app.emit("butler_proactive_changed", ());
            Ok(json!({ "item_id": id, "dismissed": true }))
        }
        other => bail!("不支持的 proactive_track action: {other}"),
    }
}

const PATTERN_COOLDOWN_SECS: i64 = 30 * 86_400;
const SKILL_PATTERN_PREFIX: &str = "skill:";
const SKILL_MIN_DISTINCT_SOURCES: usize = 3;

fn normalize_pattern_key(raw: Option<&str>) -> Result<Option<String>> {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let normalized = text.to_lowercase();
    ensure!(normalized.chars().count() <= 160, "pattern_key 过长");
    ensure!(!delta::sensitive(&normalized), "pattern_key 含疑似敏感信息");
    Ok(Some(normalized))
}

fn normalize_fingerprint(raw: Option<&str>) -> Result<String> {
    let fp = raw.map(str::trim).unwrap_or("");
    ensure!(fp.chars().count() <= 200, "state_fingerprint 过长");
    ensure!(!delta::sensitive(fp), "state_fingerprint 含疑似敏感信息");
    Ok(fp.to_string())
}

fn parse_related_sources(conn: &Connection, cfg: &Config, args: &Value) -> Result<Vec<delta::Source>> {
    let Some(arr) = args.get("related_sources").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    ensure!(arr.len() <= 8, "related_sources 最多提供 8 条补充证据");
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let cid = entry["conversation_id"].as_i64().context("related_sources 项缺少 conversation_id")?;
        let pos = entry["position"].as_i64().context("related_sources 项缺少 position")?;
        let quote = entry["quote"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("related_sources 项缺少 quote")?;
        let source = delta::quote(conn, cfg, cid, pos, quote)?
            .or(delta::quote_any(conn, cfg, cid, pos, quote)?)
            .with_context(|| format!("补充证据（会话 #{cid} 位置 #{pos}）不在授权扫描范围内或与原文不符"))?;
        out.push(source);
    }
    Ok(out)
}

fn distinct_source_count(primary: Option<&delta::Source>, related: &[delta::Source]) -> usize {
    let mut seen = std::collections::HashSet::new();
    if let Some(s) = primary {
        seen.insert((s.conversation, s.position));
    }
    for s in related {
        seen.insert((s.conversation, s.position));
    }
    seen.len()
}

/// 跨会话模式型建议防重与 Skill 高门槛校验。
/// - 返回 `Ok(Some(reason))` 表示命中防重或单次上限，应当跳过创建；
/// - 返回 `Err(...)` 表示未达到硬门槛（如 skill: 来源不足 3 条），应报错驳回。
pub(super) fn check_pattern_notice(
    conn: &Connection,
    session: i64,
    pattern_key: &str,
    state_fingerprint: &str,
    distinct_sources: usize,
    now_ts: i64,
) -> Result<Option<String>> {
    if pattern_key.starts_with(SKILL_PATTERN_PREFIX) {
        ensure!(
            distinct_sources >= SKILL_MIN_DISTINCT_SOURCES,
            "Skill 沉淀建议未达到高门槛：主来源与 related_sources 至少需提供 {SKILL_MIN_DISTINCT_SOURCES} 条不同的真实对话证据（当前仅 {distinct_sources} 条）"
        );
        let run_trace: Option<String> = conn
            .query_row(
                "SELECT trace_json FROM butler_proactive_run WHERE conversation_id=?1 ORDER BY started_at DESC LIMIT 1",
                [session],
                |r| r.get(0),
            )
            .optional()?;
        let created_in_run = run_trace
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|doc| doc["skill_proposals_created"].as_u64())
            .unwrap_or(0);
        if created_in_run >= 1 {
            return Ok(Some("本轮复盘已生成 1 条 Skill 沉淀建议（单次上限 1 条），跳过其余候选".into()));
        }
    }

    let has_active: bool = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM butler_proactive_pattern_notice p
            JOIN butler_proactive_item i ON i.id = p.item_id
            WHERE p.pattern_key = ?1 AND i.status = 'active'
        )",
        [pattern_key],
        |r| r.get(0),
    )?;
    if has_active {
        return Ok(Some("同类模式建议仍在跟进中，跳过重复提醒".into()));
    }

    let last_closed: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT i.status, p.state_fingerprint, p.created_at
             FROM butler_proactive_pattern_notice p
             JOIN butler_proactive_item i ON i.id = p.item_id
             WHERE p.pattern_key = ?1 AND i.status IN ('dismissed','done')
             ORDER BY p.created_at DESC, p.id DESC LIMIT 1",
            [pattern_key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((status, prev_fp, created_at)) = last_closed {
        let same_state = !prev_fp.is_empty() && prev_fp == state_fingerprint;
        let within_cooldown = state_fingerprint.is_empty() && (now_ts - created_at) < PATTERN_COOLDOWN_SECS;
        if same_state || within_cooldown {
            let label = if status == "done" { "已解决" } else { "已忽略" };
            return Ok(Some(format!("该模式{label}且状态未发生实质变化，跳过重复提醒")));
        }
    }
    Ok(None)
}

pub(super) fn bind_pattern_notice(
    tx: &rusqlite::Transaction<'_>,
    session: i64,
    item_id: i64,
    pattern_key: &str,
    state_fingerprint: &str,
    now_ts: i64,
) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO butler_proactive_pattern_notice(item_id, pattern_key, state_fingerprint, created_at)
         VALUES(?1, ?2, ?3, ?4)",
        params![item_id, pattern_key, state_fingerprint, now_ts],
    )?;
    if pattern_key.starts_with(SKILL_PATTERN_PREFIX) {
        let raw: Option<String> = tx
            .query_row(
                "SELECT trace_json FROM butler_proactive_run WHERE conversation_id=?1 ORDER BY started_at DESC LIMIT 1",
                [session],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = raw {
            let mut doc = serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| json!({}));
            if let Some(obj) = doc.as_object_mut() {
                let count = obj
                    .get("skill_proposals_created")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                obj.insert("skill_proposals_created".to_string(), json!(count + 1));
                let _ = tx.execute(
                    "UPDATE butler_proactive_run SET trace_json=?2 WHERE conversation_id=?1",
                    params![session, serde_json::to_string(&doc)?],
                );
            }
        }
    }
    Ok(())
}

// 与通知入队共用写事务，避免核查后恰好出现新一轮，或夜间排队后仍按旧结果提醒。
fn bind_task_notice(conn: &Connection, session: i64, item: i64, task: i64, run: &str) -> Result<()> {
    let raw: String = conn.query_row(
        "SELECT trace_json FROM butler_proactive_run WHERE conversation_id=?1 AND status='running'",
        [session], |r| r.get(0),
    )?;
    let trace: Value = serde_json::from_str(&raw)?;
    let checked = &trace["schedule_checks"][task.to_string()];
    ensure!(checked["run"] == run && !run.is_empty(),
        "请先用 proactive_scheduled_tasks 的 detail 核实最新运行，传入最新 scheduled_run_id");
    let (latest, status, updated): (String, String, String) = conn.query_row(
        "SELECT r.run_id,r.status,t.updated_time FROM scheduled_task t JOIN scheduled_task_run r ON r.task_id=t.id
         WHERE t.id=?1 ORDER BY r.started_time DESC,r.id DESC LIMIT 1", [task],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).context("定时任务或运行记录已删除")?;
    ensure!(latest == run && status != "running" && checked["status"] == status && checked["updated"] == updated,
        "任务配置或最新运行已变化，重新查 detail，已恢复时无需通知");
    let inserted = conn.execute(
        "INSERT INTO butler_proactive_task_notice(item_id,task_id,run_id,task_updated) VALUES(?1,?2,?3,?4)
         ON CONFLICT(task_id,run_id,task_updated) DO NOTHING",
        params![item, task, run, updated],
    )?;
    ensure!(inserted == 1, "已安排过这次运行的提醒，不要重复通知");
    Ok(())
}

fn handle_notify(
    app: &AppHandle,
    conn: &mut Connection,
    cfg: &Config,
    session: i64,
    args: &Value,
) -> Result<Value> {
    ensure!(cfg.allow_notifications, "用户已关闭主动提醒与推送（静默模式），本次不能发送提醒");
    let summary = args["summary"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("缺少 summary")?;
    let brief = args["brief"].as_str().map(str::trim).unwrap_or("");
    ensure!(summary.chars().count() <= 400, "summary 超过 400 字上限");
    ensure!(brief.chars().count() <= 16_000, "brief 超过 16000 字上限");
    ensure!(!delta::sensitive(summary) && !delta::sensitive(brief), "提醒内容含疑似敏感信息");
    let high_priority = args["high_priority"].as_bool().unwrap_or(false);
    let force_butler = args["deliver_via"].as_str() == Some("butler");

    let now = Local::now();
    let today = now.date_naive();
    let time = now.format("%H:%M").to_string();
    let deliver_after = if cfg.quiet(&time) {
        let tomorrow = cfg.quiet_start > cfg.quiet_end && time >= cfg.quiet_start;
        let release_day = if tomorrow { today + Duration::days(1) } else { today };
        release_day
            .and_time(chrono::NaiveTime::parse_from_str(&cfg.release, "%H:%M")?)
            .and_local_timezone(Local)
            .earliest()
            .context("免打扰释放时间无效")?
            .timestamp()
    } else {
        now.timestamp()
    };
    let morning = cfg.quiet(&time)
        || (cfg.quiet_start != cfg.quiet_end && time >= cfg.quiet_end && time < cfg.release);

    let task_id = args["scheduled_task_id"].as_i64();
    if task_id.is_some() {
        ensure!(cfg.scheduled_tasks && !args["item_id"].is_i64(), "定时任务复盘需开启对应范围并单独新建提醒");
    }
    let occurrence_key = args["occurrence_key"].as_str();
    ensure!(occurrence_key.is_none() || args["item_id"].is_i64(), "唤醒提醒缺少 item_id");
    let item_id = if let Some(existing_id) = args["item_id"].as_i64() {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let item_uuid: String = tx
            .query_row(
                "SELECT uuid FROM butler_proactive_item WHERE id=?1 AND status='active' AND kind!='proposal'",
                [existing_id],
                |r| r.get(0),
            )
            .optional()?
            .with_context(|| format!("事项 #{existing_id} 不存在、已关闭或是已单独投递的建议"))?;
        if !brief.is_empty() {
            tx.execute(
                "UPDATE butler_proactive_item SET detail=?2,updated_at=unixepoch() WHERE id=?1",
                params![existing_id, brief],
            )?;
        }
        if high_priority {
            tx.execute("UPDATE butler_proactive_item SET high_priority=1 WHERE id=?1", [existing_id])?;
        }
        if force_butler {
            tx.execute("UPDATE butler_proactive_item SET owner_assistant_id=NULL WHERE id=?1", [existing_id])?;
        }
        // 优先更新该事项已存在且未送达的队列行，避免重复投递
        let queue = match delivery::update_pending_reminder(&tx, existing_id, occurrence_key, today, summary, deliver_after, morning)? {
            Some(id) => id,
            None => {
                let occ_key = format!("{item_uuid}/{}/notify-{}", today, uuid::Uuid::new_v4());
                tx.execute(
                    "INSERT INTO butler_proactive_delivery_queue(item_id,occurrence,stage,status,deliver_after,morning,researched,summary,occurrence_key)
                     VALUES(?1,?2,'due','queued',?3,?4,1,?5,?6)",
                    params![existing_id, today.to_string(), deliver_after, morning, summary, occ_key],
                )?;
                tx.last_insert_rowid()
            }
        };
        if let Some(id) = args["watch_id"].as_i64() {
            let watch = watch::get(&tx, id)?.context("关注对象不存在")?;
            watch::bind_notice(&tx, queue, &watch)?;
        }
        tx.commit()?;
        existing_id
    } else {
        let title = args["title"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("未传 item_id 时缺少 title")?;
        ensure!(title.chars().count() <= 300 && !delta::sensitive(title), "标题无效或含敏感信息");
        let evidence = resolve_evidence(app, conn, cfg, args)?;
        let related_sources = parse_related_sources(conn, cfg, args)?;
        let pattern_key = normalize_pattern_key(args["pattern_key"].as_str())?;
        let state_fingerprint = normalize_fingerprint(args["state_fingerprint"].as_str())?;
        let now_ts = now.timestamp();
        if let Some(ref pk) = pattern_key {
            let count = distinct_source_count(evidence.conversation_source(), &related_sources);
            if let Some(skip_reason) = check_pattern_notice(conn, session, pk, &state_fingerprint, count, now_ts)? {
                return Ok(json!({ "queued": false, "reason": skip_reason }));
            }
        }
        let owner = if force_butler { None } else { evidence.owner() };
        let src_conv = evidence.conversation_id();
        let src_pos = evidence.position();
        let src_kind = evidence.source_kind().to_owned();
        let kind = if !brief.is_empty() { "prep_topic" } else { "open_loop" };
        let item_uuid = uuid::Uuid::new_v4().to_string();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO butler_proactive_item(uuid,kind,title,detail,source_conversation_id,source_position,owner_assistant_id,
             event_date,yearly,calendar_type,lead_days,next_check_at,action_prompt,updated_at,source_message_id,source_group_post_id,high_priority)
             VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,0,'solar',0,NULL,'',unixepoch(),
                CASE WHEN ?8 NOT IN ('butler_group','watch','scheduled_task') AND ?6>0 THEN ?6 END,
                CASE WHEN ?8='butler_group' THEN (SELECT id FROM butler_chat_group_message WHERE group_id=?5 AND seq=?6) END,?9)",
            params![
                item_uuid, kind, title, brief, src_conv, src_pos, owner, src_kind, high_priority
            ],
        )?;
        let new_id = tx.last_insert_rowid();
        if let Some(source) = evidence.conversation_source().filter(|s| s.kind == "scheduled_run") {
            let (task, run): (i64, String) = tx.query_row(
                "SELECT task_id, run_id FROM scheduled_task_run WHERE conversation_id=?1",
                [source.conversation], |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            ensure!(Some(task) == task_id && args["scheduled_run_id"] == run,
                "引用的运行会话须与 scheduled_task_id 和最新 scheduled_run_id 一致");
        }
        if let Some(task) = task_id {
            bind_task_notice(&tx, session, new_id, task, args["scheduled_run_id"].as_str().unwrap_or(""))?;
        }
        if let Some(conv_source) = evidence.conversation_source() {
            topics::link(&tx, new_id, conv_source, &conv_source.text)?;
        }
        for rel in &related_sources {
            topics::link(&tx, new_id, rel, &rel.text)?;
        }
        if let Some(ref pk) = pattern_key {
            bind_pattern_notice(&tx, session, new_id, pk, &state_fingerprint, now_ts)?;
        }
        if !brief.is_empty() {
            tx.execute(
                "INSERT INTO message(conversation_id,message_type,content,metadata_json,token_count)
                 VALUES(?1,'response',?2,json_object('origin','proactive_brief','item_id',?3),0)",
                params![session, brief, new_id],
            )?;
            tx.execute(
                "UPDATE butler_proactive_item SET prep_message_id=?2 WHERE id=?1",
                params![new_id, tx.last_insert_rowid()],
            )?;
        }
        let occ_key = format!("{item_uuid}/{}/due", today);
        tx.execute(
            "INSERT INTO butler_proactive_delivery_queue(item_id,occurrence,stage,status,deliver_after,morning,researched,summary,occurrence_key)
             VALUES(?1,?2,'due','queued',?3,?4,1,?5,?6)",
            params![new_id, today.to_string(), deliver_after, morning, summary, occ_key],
        )?;
        evidence.bind_watch_notice(&tx, tx.last_insert_rowid(), args)?;
        tx.commit()?;
        new_id
    };

    crate::sync::schedule_sync_after_local_change(app);
    let _ = app.emit("butler_proactive_changed", ());
    Ok(json!({
        "queued": true,
        "item_id": item_id,
        "deferred_until_release": cfg.quiet(&time),
    }))
}

fn handle_propose(
    app: &AppHandle,
    conn: &mut Connection,
    cfg: &Config,
    chief: i64,
    session: i64,
    args: &Value,
) -> Result<Value> {
    ensure!(cfg.allow_notifications, "用户已关闭主动提醒与推送（静默模式），本次不能发送建议");
    let title = args["title"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("缺少 title")?;
    let instruction = args["instruction"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("缺少 instruction")?;
    let reason = args["reason"].as_str().map(str::trim).filter(|s| !s.is_empty())
        .context("缺少 reason，请说明原目标、最新核查依据、建议原因和采纳后的结果")?;
    ensure!(title.chars().count() <= 300, "建议标题过长");
    ensure!(instruction.chars().count() <= 4000, "执行指令超过 4000 字上限");
    ensure!(reason.chars().count() <= 1000, "理由过长");
    ensure!(![title, instruction, reason].iter().any(|s| delta::sensitive(s)), "建议内容含疑似敏感信息");

    let evidence = resolve_evidence(app, conn, cfg, args)?;
    let related_sources = parse_related_sources(conn, cfg, args)?;
    let pattern_key = normalize_pattern_key(args["pattern_key"].as_str())?;
    let state_fingerprint = normalize_fingerprint(args["state_fingerprint"].as_str())?;
    let now_ts = Local::now().timestamp();
    if let Some(ref pk) = pattern_key {
        let count = distinct_source_count(evidence.conversation_source(), &related_sources);
        if let Some(skip_reason) = check_pattern_notice(conn, session, pk, &state_fingerprint, count, now_ts)? {
            return Ok(json!({ "created": false, "reason": skip_reason }));
        }
    }
    let owner = args["owner_assistant_id"]
        .as_i64()
        .filter(|id| *id > 0)
        .or_else(|| evidence.owner());
    let src_conv = evidence.conversation_id();
    let src_pos = evidence.position();
    let src_kind = evidence.source_kind().to_owned();
    let src_quote = evidence.evidence_quote().to_owned();
    let check_assistant = owner.unwrap_or(chief);
    let covered: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM scheduled_task WHERE is_enabled=1 AND assistant_id=?1
         AND (trim(name)=trim(?2) OR trim(task_prompt)=trim(?3)))",
        params![check_assistant, title, instruction],
        |r| r.get(0),
    )?;
    if covered {
        return Ok(json!({ "created": false, "reason": "已有启用的同类定时任务覆盖此指令" }));
    }

    let today = Local::now().date_naive();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let evidence_kind = serde_json::to_string(&("proposal", title, None::<&str>, false, false, instruction))?;
    if tx.execute(
        "INSERT OR IGNORE INTO butler_proactive_evidence VALUES(?1,?2,?3,?4)",
        params![src_conv, src_pos, evidence_kind, src_quote],
    )? == 0
    {
        return Ok(json!({ "created": false, "reason": "相同建议已生成过" }));
    }
    let item_uuid = uuid::Uuid::new_v4().to_string();
    tx.execute(
        "INSERT INTO butler_proactive_item(uuid,kind,title,detail,source_conversation_id,source_position,owner_assistant_id,
         event_date,yearly,calendar_type,lead_days,next_check_at,action_prompt,updated_at,source_message_id,source_group_post_id,high_priority)
         VALUES(?1,'proposal',?2,?3,?4,?5,?6,NULL,0,'solar',0,?7,?8,unixepoch(),
            CASE WHEN ?9 NOT IN ('butler_group','watch','scheduled_task') AND ?5>0 THEN ?5 END,
            CASE WHEN ?9='butler_group' THEN (SELECT id FROM butler_chat_group_message WHERE group_id=?4 AND seq=?5) END,0)",
        params![
            item_uuid, title, reason, src_conv, src_pos, owner,
            today.to_string(), instruction, src_kind
        ],
    )?;
    let item_id = tx.last_insert_rowid();
    if let Some(conv_source) = evidence.conversation_source() {
        topics::link(&tx, item_id, conv_source, &conv_source.text)?;
    }
    for rel in &related_sources {
        topics::link(&tx, item_id, rel, &rel.text)?;
    }
    if let Some(ref pk) = pattern_key {
        bind_pattern_notice(&tx, session, item_id, pk, &state_fingerprint, now_ts)?;
    }
    delivery::schedule(&tx, Local::now(), cfg)?;
    if args["watch_id"].is_i64() {
        let queue = tx.query_row(
            "SELECT id FROM butler_proactive_delivery_queue WHERE item_id=?1 AND status='queued'",
            [item_id], |r| r.get(0),
        ).context("建议尚未入队，请稍后重试")?;
        evidence.bind_watch_notice(&tx, queue, args)?;
    }
    tx.commit()?;
    crate::sync::schedule_sync_after_local_change(app);
    let _ = app.emit("butler_proactive_changed", ());
    Ok(json!({ "created": true, "item_id": item_id, "title": title }))
}

fn handle_note(conn: &mut Connection, session: i64, args: &Value) -> Result<Value> {
    let summary = args["summary"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("缺少 summary")?;
    ensure!(summary.chars().count() <= 1000, "整理手记超过 1000 字上限");
    ensure!(!delta::sensitive(summary), "整理手记含疑似敏感信息");
    let updated = conn.execute(
        "UPDATE butler_proactive_run SET summary=?2 WHERE conversation_id=?1",
        params![session, summary],
    )?;
    if updated == 0 {
        return Err(anyhow!("未找到会话 #{session} 对应的主动整理运行记录"));
    }
    Ok(json!({ "recorded": true }))
}

fn handle_escalate(conn: &mut Connection, session: i64, args: &Value) -> Result<Value> {
    let reason = args["reason"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("缺少 reason")?;
    let findings_brief = args["findings_brief"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("缺少 findings_brief")?;
    ensure!(reason.chars().count() <= 400, "升级理由超过 400 字上限");
    ensure!(findings_brief.chars().count() <= 8000, "侦察底稿超过 8000 字上限");
    ensure!(
        !delta::sensitive(reason) && !delta::sensitive(findings_brief),
        "升级内容含疑似敏感信息"
    );
    let focus_conversations: Vec<i64> = args["focus_conversations"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_i64).filter(|&v| v > 0).take(16).collect())
        .unwrap_or_default();
    let focus_watches: Vec<i64> = args["focus_watches"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_i64).filter(|&v| v > 0).take(16).collect())
        .unwrap_or_default();
    let payload = json!({
        "reason": reason,
        "focus_conversations": focus_conversations,
        "focus_watches": focus_watches,
        "findings_brief": findings_brief,
    });
    update_run_trace(conn, session, |doc| {
        if let Some(obj) = doc.as_object_mut() {
            obj.insert("escalation".to_string(), payload.clone());
        }
    })?;
    Ok(json!({
        "escalated": true,
        "message": "已登记升级移交，主力整理执行者将带着你的侦察底稿接力深挖；请结束本轮并可简短记录手记。"
    }))
}
