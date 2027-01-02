use super::*;

#[tokio::test]
async fn test_group_missing_steer_receipt_releases_check_after_actor_ends() {
    let receipt = std::future::pending::<Result<(), &'static str>>();
    let result = tokio::time::timeout(Duration::from_secs(1),
        interjection::wait_for_receipt(receipt, std::future::ready(()))).await;
    assert!(matches!(result, Ok(None)), "lost receipt must not block settlement forever");
}

#[tokio::test]
async fn test_group_live_steer_waits_and_prefers_actual_receipt() {
    let receipt = async {
        tokio::task::yield_now().await;
        Ok::<_, &'static str>(())
    };
    assert_eq!(interjection::wait_for_receipt(receipt, std::future::pending()).await, Some(Ok(())));
    assert_eq!(interjection::wait_for_receipt(std::future::ready(Err("rejected")),
        std::future::ready(())).await, Some(Err("rejected")));
}

#[test]
fn test_group_stale_activity_releases_queue_only_after_grace() {
    let shared = Shared::default();
    let now = Instant::now();
    let later = now + IDLE_GRACE;
    let focus = Some((1, &[] as &[i64]));
    assert!(activity_busy(&shared, 7, focus, false, now));
    assert!(!activity_busy(&shared, 7, focus, false, later), "stale focus has no executor");
    assert!(activity_busy(&shared, 7, focus, true, later), "live owner must always win");
    assert!(activity_busy(&shared, 7, focus, false, later), "grace restarts when owner leaves");
    assert!(activity_busy(&shared, 7, Some((2, &[10])), false, later + IDLE_GRACE));
    assert!(activity_busy(&shared, 7, Some((2, &[11])), false, later + IDLE_GRACE * 2));
    assert!(!activity_busy(&shared, 7, None, false, later));
    assert!(activity_busy(&shared, 7, None, true, later), "real work between UI updates");
}

#[test]
fn test_group_activity_grace_is_per_conversation_and_restarts_after_owner_returns() {
    let shared = Shared::default();
    let now = Instant::now();
    let focus = Some((7, [17_i64, 18].as_slice()));
    let other = Some((7, [19_i64].as_slice()));
    assert!(activity_busy(&shared, 1, focus, false, now));
    assert!(activity_busy(&shared, 2, other, false, now));
    let later = now + IDLE_GRACE * 100;
    assert!(activity_busy(&shared, 1, focus, true, later));
    assert!(!activity_busy(&shared, 2, other, false, later));
    assert!(activity_busy(&shared, 1, focus, false, later));
    assert!(activity_busy(&shared, 1, focus, false, later + IDLE_GRACE - Duration::from_millis(1)));
    assert!(!activity_busy(&shared, 1, focus, false, later + IDLE_GRACE));
}

#[test]
fn test_group_check_dropped_during_delivery_releases_slot() {
    let state = Shared::default();
    lock(&state).checking.insert(42, Some(8));
    let guard = CheckGuard { state: state.clone(), id: 42, pending: Some(8) };
    drop(guard);
    assert!(!lock(&state).checking.contains_key(&42));
}

#[tokio::test]
async fn test_group_owner_tracks_real_task_until_it_finishes() {
    let manager = crate::state::message_token::MessageTokenManager::new();
    let (send, receive) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move { receive.await.unwrap() });
    manager.store_abort_handle(42, task.abort_handle()).await;
    assert!(manager.has_running_task(42).await);
    send.send(()).unwrap();
    task.await.unwrap();
    assert!(!manager.has_running_task(42).await);
}

#[test]
fn test_group_abandoned_tools_recheck_ownership_and_scope() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE mcp_tool_call(id INTEGER PRIMARY KEY, conversation_id INTEGER,
        status TEXT, finished_time TEXT, error TEXT);
        INSERT INTO mcp_tool_call(id,conversation_id,status) VALUES
        (-90211,1,'pending'),(-90210,1,'executing'),(13,1,'success'),(14,2,'executing');").unwrap();
    let ids = [-90211, -90210];
    assert!(!abandon_unowned_calls(&mut conn, 1, &ids[..1]).unwrap());
    let owner = crate::mcp::execution_api::hold_test_tool_execution(ids[1]);
    assert!(!abandon_unowned_calls(&mut conn, 1, &ids).unwrap());
    assert_eq!(unfinished_calls(&conn, 1).unwrap(), ids);
    drop(owner);
    assert!(abandon_unowned_calls(&mut conn, 1, &ids).unwrap());
    assert!(unfinished_calls(&conn, 1).unwrap().is_empty());
    assert_eq!(unfinished_calls(&conn, 2).unwrap(), [14]);
}

fn turn(round: i64, rounds: i64) -> group::Turn {
    group::Turn {
        id: 1, group_id: 1, member_id: 1, trigger_seq: 1, origin_seq: 1, depth: 0, round, rounds, state: "running".into(),
        input_through: Some(1), input_message_id: None, reply_seq: None, error: None, pending_interjection: None,
    }
}

#[test]
fn test_group_turn_situation_explains_concurrency_and_discussion_rounds() {
    let peers = vec!["李四".to_string(), "王五".to_string()];
    assert_eq!(turn_situation(&turn(1, 1), &[]), None);
    assert_eq!(turn_situation(&turn(1, 1), &peers).unwrap(), "本轮：李四、王五 也在同时回复，你看不到他们正在写的内容，只说你自己的看法。");
    let first = turn_situation(&turn(1, 3), &peers).unwrap();
    assert!(first.starts_with("讨论：第 1/3 轮。先亮出你的观点") && first.contains("李四、王五 也在同时回复"), "{first}");
    assert!(turn_situation(&turn(2, 3), &[]).unwrap().contains("没有新内容就只回复 [[NO_REPLY]]"));
    assert!(turn_situation(&turn(3, 3), &[]).unwrap().contains("这是最后一轮"));
}

#[test]
fn test_group_context_prefix_sends_snapshot_once_and_skips_unchanged_turns() {
    let room = group::Group { id: 1, name: "周报".into(), seq: 3, created_at: String::new(), updated_at: String::new() };
    let member = |id: i64, name: &str| group::Member { id, group_id: 1, assistant_id: id + 10, name: name.into(),
        conversation_id: id + 100, joined_after: 0, delivered_through: 0, active: true };
    let members = vec![member(1, "张三"), member(2, "李四")];
    let mut roster = HashMap::new();
    roster.insert(12, RosterEntry { name: "李四".into(), description: "擅长写作".into(), chief: false });

    // 首次发言：带群名、自己身份与当前成员列表，但不再每轮重复固定说话方式/引用/表情规则。
    let first = context_prefix_for_history(&room, &members[0], &members, &roster, &turn(1, 1), &["李四".into()], &[], false)
        .expect("首次应发送群状态快照");
    assert!(first.starts_with("<group_chat name=\"周报\" you=\"张三\">\n当前成员：张三（你）、李四（擅长写作）\n本轮：李四 也在同时回复"), "{first}");
    assert!(!first.contains("不要拆成 1、2、3 逐条列点"), "固定说话规则已收口进 system prompt：{first}");
    assert!(!first.contains("react_to_group_message"), "固定表情规则已收口进 system prompt：{first}");
    assert!(first.ends_with("</group_chat>"));

    // 模拟已落库的新版 system + 第一轮带附加上下文的用户消息
    let new_system = "系统规则：report_progress / read_group_history / react_to_group_message";
    let first_user = crate::utils::turn_context::append(
        "群聊「周报」的新消息：\n\n用户：大家好",
        crate::utils::turn_context::wrap([first.as_str()]).as_deref(),
    );
    let history = vec![
        ("system", new_system),
        ("user", first_user.as_str()),
        ("response", "大家好！"),
    ];

    // 连续回复（群名和成员均未变、单人普通回复）：完全省略 <group_chat>
    assert_eq!(
        context_prefix_for_history(&room, &members[0], &members, &roster, &turn(1, 1), &[], &history, false),
        None
    );

    // 多轮讨论第 2 轮（成员未变）：只附带讨论情况，不重复群名与成员列表
    let round2 = context_prefix_for_history(&room, &members[0], &members, &roster, &turn(2, 3), &[], &history, false)
        .expect("多轮讨论应保留本轮情况");
    assert!(round2.starts_with("<group_chat>\n讨论：第 2/3 轮。"), "{round2}");
    assert!(!round2.contains("当前成员："), "成员未变不应重复输出成员列表：{round2}");

    // 第 2 轮纯 situation 块不覆盖早前的群状态基线，紧接着单人回复仍为 None
    let round2_user = crate::utils::turn_context::append(
        "群聊「周报」的新消息：\n\n李四：同意",
        crate::utils::turn_context::wrap([round2.as_str()]).as_deref(),
    );
    let history_after_r2 = vec![
        ("system", new_system),
        ("user", first_user.as_str()),
        ("response", "大家好！"),
        ("user", round2_user.as_str()),
        ("response", "补充一点"),
    ];
    assert_eq!(
        context_prefix_for_history(&room, &members[0], &members, &roster, &turn(1, 1), &[], &history_after_r2, false),
        None
    );

    // 成员变化（新增王五）：重新附带最新成员快照，后续未变轮次再次回到 None
    let mut members_v2 = members.clone();
    members_v2.push(member(3, "王五"));
    roster.insert(13, RosterEntry { name: "王五".into(), description: "前端开发".into(), chief: false });
    let updated = context_prefix_for_history(&room, &members[0], &members_v2, &roster, &turn(1, 1), &[], &history_after_r2, false)
        .expect("成员新增应补齐最新群状态");
    assert_eq!(
        updated,
        "<group_chat name=\"周报\" you=\"张三\">\n当前成员：张三（你）、李四（擅长写作）、王五（前端开发）\n</group_chat>"
    );
    let updated_user = crate::utils::turn_context::append(
        "群聊「周报」的新消息：\n\n〔系统〕用户邀请 王五 加入了群聊\n\n用户：欢迎王五",
        crate::utils::turn_context::wrap([updated.as_str()]).as_deref(),
    );
    let mut history_after_join = history_after_r2.clone();
    history_after_join.push(("user", updated_user.as_str()));
    history_after_join.push(("response", "欢迎！"));
    assert_eq!(
        context_prefix_for_history(&room, &members[0], &members_v2, &roster, &turn(1, 1), &[], &history_after_join, false),
        None
    );

    // 群名包含双引号或尖括号时，属性规范化后仍能稳定识别未变，不会反复重发
    let quoted_room = group::Group { name: "产品\"A\">评审".into(), ..room };
    let quoted_first = context_prefix_for_history(&quoted_room, &members[0], &members, &roster, &turn(1, 1), &[], &[], false)
        .expect("含引号群名首次应生成快照");
    let quoted_user = crate::utils::turn_context::append(
        "新消息",
        crate::utils::turn_context::wrap([quoted_first.as_str()]).as_deref(),
    );
    let quoted_history = vec![("system", new_system), ("user", quoted_user.as_str()), ("response", "收到")];
    assert_eq!(
        context_prefix_for_history(&quoted_room, &members[0], &members, &roster, &turn(1, 1), &[], &quoted_history, false),
        None
    );
}

#[test]
fn test_group_context_legacy_rules_fallback_and_compaction_checkpoint() {
    let room = group::Group { id: 1, name: "周报".into(), seq: 5, created_at: String::new(), updated_at: String::new() };
    let members = vec![member(1, "张三"), member(2, "李四")];
    let roster = HashMap::new();

    // 升级前的老会话（首条 system 缺少新版群规则，且可见历史尚未出现规则）：只一次性补齐
    let legacy_history = vec![
        ("system", "旧版群聊提示词"),
        ("user", "早期消息"),
        ("response", "早期回复"),
    ];
    let fallback = context_prefix_for_history(&room, &members[0], &members, &roster, &turn(1, 1), &[], &legacy_history, false)
        .expect("老会话应补齐群状态与规则");
    assert!(fallback.contains("当前成员：张三（你）、李四"), "{fallback}");
    assert!(fallback.contains("report_progress") && fallback.contains("read_group_history") && fallback.contains("react_to_group_message"));

    // 补发一次后，后续轮次不再重复
    let fallback_user = crate::utils::turn_context::append(
        "新消息",
        crate::utils::turn_context::wrap([fallback.as_str()]).as_deref(),
    );
    let after_fallback = vec![
        ("system", "旧版群聊提示词"),
        ("user", fallback_user.as_str()),
        ("response", "收到"),
    ];
    assert_eq!(
        context_prefix_for_history(&room, &members[0], &members, &roster, &turn(1, 1), &[], &after_fallback, false),
        None
    );

    // 原生 Agent 每次通过 native_butler_role 拿最新规则，绝不走老会话规则补发
    let native_first = context_prefix_for_history(&room, &members[0], &members, &roster, &turn(1, 1), &[], &legacy_history, true)
        .expect("原生 Agent 首次缺少群状态应补群状态");
    assert!(!native_first.contains("report_progress"), "原生 Agent 不应附带老规则兜底：{native_first}");

    // 压缩检查点后附带的 <group_chat> 能被识别：不重复发送
    let new_system = "系统规则：report_progress / read_group_history / react_to_group_message";
    let snapshot = context::GroupStateSnapshot::from_group(&room, &members[0], &members, &roster).render_block();
    let checkpoint = format!("<context_summary>\n摘要正文\n</context_summary>\n\n{snapshot}");
    let compacted_history = vec![
        ("system", new_system),
        ("system", checkpoint.as_str()),
        ("user", "近期消息"),
        ("response", "近期回复"),
    ];
    assert_eq!(
        context_prefix_for_history(&room, &members[0], &members, &roster, &turn(1, 1), &[], &compacted_history, false),
        None
    );

    // 压缩摘要输入会剥离用户附加上下文和旧检查点尾部的 <group_chat>，但保留正文与时间
    let user_with_ctx = crate::utils::turn_context::append(
        "群聊「周报」的新消息：\n\n用户：继续推进",
        crate::utils::turn_context::wrap(["<current_time>2026-12-03 18:00 (UTC+08:00) 周四</current_time>", &snapshot]).as_deref(),
    );
    let stripped_user = context::without_group_context("user", &user_with_ctx);
    assert!(stripped_user.contains("继续推进") && stripped_user.contains("<current_time>"), "{stripped_user}");
    assert!(!stripped_user.contains("<group_chat"), "{stripped_user}");
    let stripped_ckpt = context::without_group_context("system", &checkpoint);
    assert_eq!(stripped_ckpt, "<context_summary>\n摘要正文\n</context_summary>");
}

fn member(id: i64, name: &str) -> group::Member {
    group::Member { id, group_id: 1, assistant_id: id + 10, name: name.into(), conversation_id: id + 100,
        joined_after: 0, delivered_through: 0, active: true }
}

fn message(seq: i64, sender: Option<i64>, body: &str) -> group::Message {
    group::Message { message_uid: None, reactions: None, request_key: None, attachment_list: Vec::new(), group_id: 1, seq, sender_member: sender, sender_assistant: sender.map(|id| id + 10),
        sender_name: if sender.is_some() { "成员".into() } else { "我".into() }, kind: "message".into(),
        body: body.into(), reply_to: None, created_at: String::new(), source_conversation_id: None, source_message_id: None }
}

#[test]
fn test_group_quick_route_explicit_mention_overrides_quote_and_rejoin_respects_history() {
    let mut rejoined = member(3, "小明");
    rejoined.joined_after = 8;
    let members = [member(1, "小明同学"), rejoined];
    let old = group::Message { sender_assistant: Some(13), ..message(7, Some(2), "旧消息") };
    let current = message(9, Some(3), "新消息");
    let follow = message(10, None, "补充");
    assert_eq!(quick_route(&follow, &members, Some(&old)), Routing::Ask(None));
    assert_eq!(quick_route(&follow, &members, Some(&current)),
        Routing::Plan(Plan { responders: vec![3], rounds: 1 }));
    let request = message(11, None, "@小明同学 核对一下 @小明同学");
    assert_eq!(quick_route(&request, &members, Some(&current)),
        Routing::Plan(Plan { responders: vec![1], rounds: 1 }));
}

#[test]
fn test_group_quick_route_sends_everyone_mentions_to_the_router_with_a_fixed_roster() {
    let members = vec![member(1, "总管家"), member(2, "写作助手"), member(3, "Coder")];
    // @所有人：名单固定为全部成员，只让调度判断要不要讨论
    assert_eq!(quick_route(&message(5, None, "@所有人 说说看法"), &members, None), Routing::Ask(Some(vec![1, 2, 3])));
    assert_eq!(quick_route(&message(5, None, "@写作助手 @Coder 你俩讨论下"), &members, None), Routing::Ask(Some(vec![2, 3])));
    assert_eq!(quick_route(&message(5, None, "@Coder 看下报错"), &members, None),
        Routing::Plan(Plan { responders: vec![3], rounds: 1 }));
}

#[test]
fn test_group_quick_route_uses_quote_author_single_member_or_router() {
    let members = vec![member(1, "总管家"), member(2, "写作助手")];
    let quoted = message(3, Some(2), "初稿");
    assert_eq!(quick_route(&message(5, None, "改短点"), &members, Some(&quoted)),
        Routing::Plan(Plan { responders: vec![2], rounds: 1 }));
    let previous = group::Message { sender_member: Some(42), sender_assistant: Some(12), ..quoted };
    assert_eq!(quick_route(&message(5, None, "改短点"), &members, Some(&previous)),
        Routing::Plan(Plan { responders: vec![2], rounds: 1 }));
    // 引用自己的消息或系统提示不算点名
    assert_eq!(quick_route(&message(5, None, "补充"), &members, Some(&message(4, None, "我说的"))), Routing::Ask(None));
    assert_eq!(quick_route(&message(5, None, "在吗"), &members[..1], None),
        Routing::Plan(Plan { responders: vec![1], rounds: 1 }));
    assert_eq!(quick_route(&message(5, None, "大家好"), &members, None), Routing::Ask(None));
}

#[test]
fn test_group_member_prefix_stability_across_replies_member_change_question_card_and_compaction() {
    use crate::api::ai::config::apply_anthropic_prompt_cache_breakpoints;
    use crate::api::ai::conversation::{build_chat_request_from_messages, ToolCallStrategy};
    use crate::api::butler_work::current_time_prefix_for_turn;
    use crate::utils::turn_context;
    use chrono::TimeZone;

    let tz = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let room = group::Group { id: 1, name: "架构评审".into(), seq: 10, created_at: String::new(), updated_at: String::new() };
    let mut members = vec![member(1, "张三"), member(2, "李四")];
    let mut roster = HashMap::new();
    roster.insert(12, RosterEntry { name: "李四".into(), description: "后端架构".into(), chief: false });
    let system_prompt = "系统规则：report_progress / read_group_history / react_to_group_message".to_string();

    let mut history: Vec<(String, String, Vec<crate::db::conversation_db::MessageAttachment>)> = vec![
        ("system".into(), system_prompt.clone(), vec![]),
    ];

    let build_user_msg = |body: &str,
                          now: chrono::DateTime<chrono::FixedOffset>,
                          members: &[group::Member],
                          roster: &HashMap<i64, RosterEntry>,
                          hist: &[(String, String, Vec<crate::db::conversation_db::MessageAttachment>)]|
     -> String {
        let replayed: Vec<(&str, &str)> = hist.iter().map(|(k, c, _)| (k.as_str(), c.as_str())).collect();
        let ctxs: Vec<String> = hist
            .iter()
            .filter(|(k, _, _)| k == "user")
            .filter_map(|(_, c, _)| turn_context::context(c).map(str::to_owned))
            .collect();
        let mut sections = Vec::new();
        if let Some(time) = current_time_prefix_for_turn(group::MEMBER_KIND, now, &ctxs) {
            sections.push(time);
        }
        if let Some(group_block) = context_prefix_for_history(&room, &members[0], members, roster, &turn(1, 1), &[], &replayed, false) {
            sections.push(group_block);
        }
        turn_context::append(body, turn_context::wrap(sections).as_deref())
    };

    // 第 1 轮：首次发言，附带时间与群状态快照
    let t1 = tz.with_ymd_and_hms(2026, 12, 3, 18, 0, 0).unwrap();
    let u1 = build_user_msg("群聊「架构评审」的新消息：\n\n用户：先看下缓存方案", t1, &members, &roster, &history);
    assert!(u1.contains("<current_time>") && u1.contains("<group_chat name=\"架构评审\""), "{u1}");
    history.push(("user".into(), u1.clone(), vec![]));
    let req_t1 = build_chat_request_from_messages(&history, ToolCallStrategy::NativeWithToolResponsePairing, None).chat_request;
    let prefix_after_t1: Vec<String> = history.iter().map(|(_, c, _)| c.clone()).collect();
    history.push(("response".into(), "我先检查一下前缀稳定性。".into(), vec![]));

    // 第 2 轮（3 分钟后，成员未变）：零重复附加上下文，历史前缀 100% 字节一致
    let t2 = tz.with_ymd_and_hms(2026, 12, 3, 18, 3, 0).unwrap();
    let u2 = build_user_msg("群聊「架构评审」的新消息：\n\n用户：再看下延迟", t2, &members, &roster, &history);
    assert!(!u2.contains("<aipp_turn_context>"), "连续短间隔回复不应再附带任何上下文外壳：{u2}");
    history.push(("user".into(), u2.clone(), vec![]));
    assert_eq!(history[..prefix_after_t1.len()].iter().map(|(_, c, _)| c.clone()).collect::<Vec<_>>(), prefix_after_t1);

    // 模拟原问答卡作答（tool_call + tool_result 续写），校验 Anthropic 断点衔接且不改变前置历史
    history.push(("response".into(), r#"<!-- MCP_TOOL_CALL:{"id":"call_ask_1","name":"ui_interaction__ask_user_question","arguments":{"questions":[]}} -->"#.into(), vec![]));
    history.push(("tool_result".into(), r#"Tool execution completed:
Tool: ask_user_question
Call ID: call_ask_1
Result: {"answers":{"范围":"全部会话"}}"#.into(), vec![]));
    let mut req_after_ask = build_chat_request_from_messages(&history, ToolCallStrategy::NativeWithToolResponsePairing, None).chat_request;
    let features = HashMap::new();
    assert!(apply_anthropic_prompt_cache_breakpoints(&mut req_after_ask, "claude-sonnet-4-5", "anthropic", "anthropic_messages", &features));
    assert_eq!(req_t1.messages[0].content.joined_texts(), req_after_ask.messages[0].content.joined_texts());
    let marked_count = req_after_ask.messages.iter().filter(|m| m.options.as_ref().and_then(|o| o.cache_control.as_ref()).is_some()).count();
    assert_eq!(marked_count, 3, "system + 最近两轮 user/tool 应命中 3 个断点");
    history.push(("response".into(), "已按全部会话范围调整。".into(), vec![]));

    // 成员变更（新增王五）：补齐最新成员列表，既有历史前缀仍 100% 字节一致
    let prefix_before_join: Vec<String> = history.iter().map(|(_, c, _)| c.clone()).collect();
    members.push(member(3, "王五"));
    roster.insert(13, RosterEntry { name: "王五".into(), description: "测试专家".into(), chief: false });
    let t3 = tz.with_ymd_and_hms(2026, 12, 3, 18, 6, 0).unwrap();
    let u3 = build_user_msg("群聊「架构评审」的新消息：\n\n〔系统〕用户邀请 王五 加入了群聊\n\n用户：请王五补充用例", t3, &members, &roster, &history);
    assert!(u3.contains("王五（测试专家）"), "成员变化应补齐：{u3}");
    assert!(!u3.contains("<current_time>"), "10 分钟内仍跳过重复时间：{u3}");
    history.push(("user".into(), u3, vec![]));
    assert_eq!(history[..prefix_before_join.len()].iter().map(|(_, c, _)| c.clone()).collect::<Vec<_>>(), prefix_before_join);

    // 模拟上下文压缩后（检查点不含旧消息，检查点尾部未带快照时下一轮自动补齐）
    let compacted_without_snapshot = vec![
        ("system".to_string(), system_prompt, vec![]),
        ("system".to_string(), "<context_summary>\n已达成缓存方案共识\n</context_summary>".to_string(), vec![]),
    ];
    let t4 = tz.with_ymd_and_hms(2026, 12, 3, 18, 8, 0).unwrap();
    let u4 = build_user_msg("群聊「架构评审」的新消息：\n\n用户：开始落地", t4, &members, &roster, &compacted_without_snapshot);
    assert!(u4.contains("<current_time>") && u4.contains("王五（测试专家）"), "压缩后缺失群状态与时间应自动补齐：{u4}");
}
