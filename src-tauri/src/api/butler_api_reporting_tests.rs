// Prompt contracts: these tests do not claim that a live model follows the instructions.
// 完整的汇报约定只在系统提示词里出现一次；回调只给事实加一句简短引用。
fn assert_callback_contract(prompt: &str) {
    assert!(prompt.contains(super::CALLBACK_GUIDANCE));
    assert!(prompt.contains("不能因等待其他结果而隐瞒"));
    assert!(!prompt.contains("## 汇报约定"), "回调不再重复整段约定");
    assert!(!prompt.contains("全部完成后再一次性向用户交付"));
    assert!(!prompt.contains("结果回来后会汇总"));
}

#[test]
fn reporting_system_prompt_holds_the_full_policy_once() {
    let prompt = super::BUTLER_SYSTEM_PROMPT_BASE.replace("{BUTLER_NAME}", "总管家");
    for phrase in [
        "用户主动提问",
        "原请求如果还没有任何人交付",
        "不能把部分完成说成全部完成",
        "未经用户明确允许，不换成员",
        "`<scheduled_task_approval>`",
        "manual_review_required",
        "`<current_time>`",
        "`read_work_context`",
        "`preview_message`",
    ] {
        assert!(prompt.contains(phrase), "缺少：{phrase}");
    }
    assert!(!prompt.contains("{REPORTING_POLICY}") && !prompt.contains("!cd"), "日期改为每轮注入");
    assert!(!prompt.contains("全部完成→验收后汇总交付"));
}

#[test]
fn schedule_guidance_keeps_chat_policy_and_leaves_argument_help_to_the_tool() {
    let chief = super::BUTLER_SYSTEM_PROMPT_BASE;
    assert_eq!(chief.matches("<scheduled_task_approval>").count(), 1);
    assert!(chief.contains("专用裁决会话"));
    for role in [chief, super::BUTLER_MEMBER_CORE_PROMPT] {
        assert!(role.contains("`schedule_task`"));
        assert!(role.contains("聊天授权不可复用"));
        assert!(!role.contains("operations.ai="));
        assert!(!role.contains("pending_confirmation"));
    }
}

#[test]
fn reporting_single_result_preserves_direct_delivery_failure_and_cancellation() {
    for direct in [true, false] {
        for status in [STATUS_SUCCEEDED, STATUS_FAILED, STATUS_CANCELLED] {
            for cancelled in [true, false] {
                let task = build_task_list_item(10, status, "测试工作");
                let prompt = super::build_butler_task_result_followup_prompt(&task, cancelled, direct);
                assert_callback_contract(&prompt);
                assert_eq!(prompt.contains("直接交付给用户，不要转述"), direct && status == STATUS_SUCCEEDED);
                assert_eq!(prompt.contains("错误与修复"), status != STATUS_SUCCEEDED);
                assert_eq!(prompt.contains("伴随过取消请求"), cancelled);
                assert_eq!(
                    prompt.contains("`preview_message`（work_ref=task:10）"),
                    !direct && status == STATUS_SUCCEEDED,
                    "只有交回给总管家的成功结果才引导原样展示"
                );
            }
        }
    }
}

#[test]
fn reporting_batches_distinguish_delivered_results_from_pending_delivery() {
    for direct_flags in [[true, true], [true, false], [false, false]] {
        for statuses in [[STATUS_SUCCEEDED, STATUS_SUCCEEDED], [STATUS_SUCCEEDED, STATUS_FAILED]] {
            let batch: Vec<_> = direct_flags.iter().zip(statuses).enumerate().map(|(i, (direct, status))| {
                let id = 10 + i as i64;
                let mut definition = build_task_definition(id);
                definition.result_handling_mode = Some(if *direct { RESULT_MODE_DIRECT_REPORT } else { RESULT_MODE_NOTIFY_ONLY }.to_string());
                FollowupBatchEntry {
                    task: build_task_list_item(id, status, &format!("工作{i}")),
                    definition, result: build_task_result(id),
                    cancel_requested: i == 1, inject_system_message: true,
                    handoff_message_id: None, claim: test_claim(),
                }
            }).collect();
            let prompt = build_batched_followup_prompt(&batch);
            assert_callback_contract(&prompt);
            assert!(prompt.contains("工作0") && prompt.contains("工作1"));
            let delivered = direct_flags.iter().zip(statuses).filter(|(direct, status)| **direct && *status == STATUS_SUCCEEDED).count();
            assert_eq!(prompt.matches("已由执行助手直接交付给用户").count(), delivered);
            assert_eq!(prompt.matches("伴随取消请求").count(), 1);
        }
    }
}

#[test]
fn reporting_member_prompts_share_core_and_keep_user_intervention_exception() {
    let core = super::BUTLER_MEMBER_CORE_PROMPT;
    assert!(core.contains("watch_completion=true") && core.contains("没有需要说明的内容时只写 `[[NO_REPLY]]`"));
    assert!(core.contains("需要用户拍板、授权") && core.contains("ask_user_question"));
    assert!(core.contains("如实说明错误并停止"));
    assert!(core.contains("不能代替用户授权") && core.contains("未经用户允许的内容"));
    assert!(core.contains("配置修复由总管家或用户决定"), "成员不自行修复配置");
    assert!(core.contains("「交付与展示」"), "成员直接交付，也要遵守交付格式");
    assert!(core.contains("`preview_message`") && core.contains("不要转述"), "原样展示其他成员的答复");
    assert!(core.contains("assistant.reset_conversation") && core.contains("conversation.group_reset_member"), "成员提示词说明可通过 SuperAdmin 重开助手或群成员上下文");
    assert!(super::BUTLER_GROUP_MEMBER_PROMPT.contains("assistant.reset_conversation") && super::BUTLER_GROUP_MEMBER_PROMPT.contains("conversation.group_reset_member"), "群成员提示词说明可通过 SuperAdmin 重开上下文");
    let legacy_task = super::BUTLER_MEMBER_TASK_PROMPT;
    assert!(legacy_task.contains("确需等待时最终回复只写 `[[NO_REPLY]]`"));
    assert!(legacy_task.contains("watch_completion=true") && legacy_task.contains("答复会送回本任务会话"));
    for specific in [super::BUTLER_MEMBER_CONTACT_PROMPT, super::BUTLER_MEMBER_TASK_PROMPT] {
        assert!(!specific.contains("不能代替用户授权"), "通用约定只写在共享部分");
    }
}

#[test]
fn saved_work_guidance_refresh_preserves_custom_lines_and_task_boundaries() {
    let custom = "用户备注中提到 `continue_work`，保留原文。";
    let mut prompt = format!("{custom}\n- 用户引用某项工作（`<quoted_work>`）时只围绕它回答，使用 `continue_work`。\n- 用户自然表达想恢复暂停工作时，先用 `read_work_context` 再用 `resume_work`。\n- 给运行中的独立任务补充要求用 `continue_work`。");
    super::refresh_retired_work_guidance(&mut prompt);
    assert!(prompt.starts_with(custom));
    assert_eq!(prompt.matches("continue_work").count(), 1);
    assert!(!prompt.contains("resume_work"));
    assert!(prompt.contains("只用于解除阻塞") && prompt.contains("read_work_context"));
    let once = prompt.clone();
    super::refresh_retired_work_guidance(&mut prompt);
    assert_eq!(prompt, once);
}

#[test]
fn test_butler_prompts_omit_retired_work_tools() {
    for prompt in [super::BUTLER_SYSTEM_PROMPT_BASE, super::BUTLER_MEMBER_CONTACT_PROMPT] {
        assert!(!prompt.contains("spawn_task_conversation"));
        assert!(!prompt.contains("continue_work") && !prompt.contains("resume_work"));
        assert!(prompt.contains("read_work_context"));
        assert!(prompt.contains("`message_bot`"));
    }
}

#[test]
fn delivery_details_come_only_from_the_tool_aware_section() {
    // 交付载体按本轮实际注入的工具生成（`butler_delivery`），静态模板只引用它，避免提到未注入的工具。
    for prompt in [
        super::BUTLER_SYSTEM_PROMPT_BASE,
        super::BUTLER_MEMBER_CORE_PROMPT,
        super::BUTLER_GROUP_MEMBER_PROMPT,
    ] {
        assert!(prompt.contains("「交付与展示」"));
        for detail in ["Excel 工作簿", "preview_code", "show_artifact"] {
            assert!(!prompt.contains(detail), "交付细节不该写死在模板里：{detail}");
        }
    }
}

#[test]
fn reporting_attention_prompt_skips_pure_questions_without_reading_progress() {
    let task = build_task_list_item(10, super::STATUS_RUNNING, "测试工作");
    let prompt = super::build_butler_task_attention_followup_prompt(&task, "permission_requested");
    assert_callback_contract(&prompt);
    assert!(prompt.contains("只有成员向用户的提问时通常不处理"));
    assert!(prompt.contains("不查看或评论进度"));
    assert!(!prompt.contains("最新消息"), "不再既要求查看最新消息又禁止阅读任务内容");
}

#[test]
fn reporting_feishu_policy_and_attention_prompt_keep_butler_as_single_channel() {
    let system_prompt = super::BUTLER_SYSTEM_PROMPT_BASE.replace("{BUTLER_NAME}", "总管家");
    assert!(system_prompt.contains("<external_channel_input>"));
    assert!(system_prompt.contains("deliver_to=\"sender\""));
    assert!(system_prompt.contains("external_channel=feishu"));

    let task = build_task_list_item(10, super::STATUS_RUNNING, "测试工作");
    let definition = build_task_definition(10);
    let attention_sys = super::build_butler_task_attention_system_message_for_channel(
        &task,
        &definition,
        "ask_user_question",
        "需要确认日期",
        0,
        0,
        0,
        1,
        Some("feishu"),
    );
    assert!(attention_sys.contains("external_channel=feishu"));

    let attention_prompt =
        super::build_butler_task_attention_followup_prompt_for_channel(&task, "ask_user_question", true);
    assert_callback_contract(&attention_prompt);
    assert!(attention_prompt.contains("不要静默忽略"));
    assert!(attention_prompt.contains("ask_user_respond"));
}
