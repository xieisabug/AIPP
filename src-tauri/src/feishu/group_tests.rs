use super::*;

fn mention(key: &str, name: &str, open_id: &str) -> IncomingMention {
    IncomingMention { key: key.into(), name: name.into(), open_id: open_id.into() }
}

#[test]
fn test_unbound_mentions_only_match_current_bot_open_id() {
    let others = [mention("@_user_1", "总管家", "ou_member")];
    assert!(!super::super::events::mentions_bot(&others, Some("ou_bot")));
    assert!(!super::super::events::mentions_bot(&others, None));
    let mixed = [others[0].clone(), mention("@_user_2", "机器人", "ou_bot")];
    assert!(super::super::events::mentions_bot(&mixed, Some("ou_bot")));
}

#[test]
fn test_parse_command_recognizes_group_commands() {
    assert_eq!(parse_command(" /bind "), Some(Command::Bind));
    assert_eq!(parse_command("/actions"), Some(Command::Actions));
    assert_eq!(parse_command("/reset"), Some(Command::Reset));
    assert_eq!(parse_command("绑定群聊。"), Some(Command::Bind));
    assert_eq!(parse_command("/UNBIND"), Some(Command::Unbind));
    assert_eq!(parse_command("停止！"), Some(Command::Stop));
    assert_eq!(parse_command("停止讨论"), Some(Command::Stop));
    assert_eq!(parse_command("帮我绑定群聊的周报"), None);
}

#[test]
fn test_clean_text_strips_bot_mention_and_keeps_names() {
    let mentions = [
        mention("@_user_1", "总管家", "ou_bot"),
        mention("@_user_10", "张三", "ou_zhang"),
    ];
    let text = clean_text("@_user_1  @_user_10 和 @写作助手 看下  周报", &mentions, Some("ou_bot"));
    assert_eq!(text, "@张三 和 @写作助手 看下 周报");
    assert_eq!(clean_text("@_user_1 /bind", &mentions, Some("ou_bot")), "/bind");
    assert_eq!(clean_text("@_all 大家说说", &[], None), "@所有人 大家说说");
    // 读不到机器人身份时保留为文字，交给调度识别。
    assert_eq!(clean_text("@_user_1 你好", &mentions, None), "@总管家 你好");
}

#[test]
fn test_member_template_is_stable_and_avoids_system_colors() {
    assert_eq!(member_template(Some(7)), member_template(Some(7)));
    assert_eq!(member_template(None), member_template(Some(0)));
    for id in -3..30 {
        let template = member_template(Some(id));
        assert!(!["red", "grey", "default"].contains(&template), "{template}");
    }
}

#[test]
fn test_member_card_has_named_header_and_round_tag() {
    let card = member_card("写作助手", "green", Some((2, 3)), "初稿如下", None).unwrap();
    assert_eq!(card["header"]["title"]["content"], "写作助手");
    assert_eq!(card["header"]["template"], "green");
    assert_eq!(card["header"]["text_tag_list"][0]["text"]["content"], "第 2/3 轮");
    assert_eq!(card["config"]["update_multi"], true);
    assert!(card["body"]["elements"].as_array().unwrap().iter().all(|element| element["tag"] != "button"));
    let plain = member_card("研究员", "blue", None, "好的", Some(42)).unwrap();
    assert!(plain["header"].get("text_tag_list").is_none());
    assert_eq!(plain["body"]["elements"].as_array().unwrap().last(), Some(&mentions::open_button(42)));
    let bound = bound_card(42, "项目组", &["研究员".to_string()]);
    assert!(bound["body"]["elements"].as_array().unwrap().contains(&mentions::open_button(42)));
}

#[test]
fn test_status_card_lists_progress_and_stop_button() {
    let activity = Activity {
        running: vec!["写作助手".into(), "研究员".into()],
        queued: vec!["总管家".into()],
        round: Some((1, 3)),
        routing: false,
    };
    let card = status_card(&activity, 42);
    assert_eq!(card["header"]["title"]["content"], "讨论中 · 第 1/3 轮");
    let text = card["body"]["elements"][0]["content"].as_str().unwrap();
    assert!(text.contains("**写作助手**、**研究员** 正在回复"), "{text}");
    assert!(text.contains("接下来：总管家"), "{text}");
    let stop = &card["body"]["elements"][1]["behaviors"][0]["value"];
    assert_eq!(stop[CARD_ACTION_KEY], "stop");
    assert_eq!(stop["group_id"], 42);

    let routing = status_card(&Activity { routing: true, ..Default::default() }, 1);
    assert_eq!(routing["header"]["title"]["content"], "正在回复");
    assert_eq!(routing["body"]["elements"][0]["content"], "正在安排谁来回复");
}

#[test]
fn test_bind_card_offers_existing_groups_and_create_form() {
    let card = bind_card(&BindChoices {
        chat_id: "oc_1".into(),
        groups: vec![(5, "周报小组".into(), 3)],
        chief: "总管家".into(),
        assistants: vec![(12, "写作助手".into())],
    });
    let elements = card["body"]["elements"].as_array().unwrap();
    let bind = elements.iter().find(|e| e["tag"] == "button" && e["behaviors"][0]["value"][CARD_ACTION_KEY] == "bind").unwrap();
    assert_eq!(bind["text"]["content"], "周报小组 · 3 位成员");
    assert_eq!(bind["behaviors"][0]["value"]["group_id"], 5);
    let form = elements.iter().find(|e| e["tag"] == "form").unwrap();
    let select = form["elements"].as_array().unwrap().iter().find(|e| e["tag"] == "multi_select_static").unwrap();
    assert_eq!(select["selected_values"], json!(["chief"]));
    assert_eq!(select["options"][1]["value"], "12");
    let submit = form["elements"].as_array().unwrap().iter().find(|e| e["tag"] == "button").unwrap();
    assert_eq!(submit["behaviors"][0]["value"][CARD_ACTION_KEY], "create");
    assert_eq!(submit["behaviors"][0]["value"]["chat_id"], "oc_1");

    let empty = bind_card(&BindChoices { chat_id: "oc_1".into(), groups: vec![], chief: "总管家".into(), assistants: vec![] });
    assert!(!empty["body"]["elements"].as_array().unwrap().iter().any(|e| e["tag"] == "hr"));
}

#[test]
fn test_with_speaker_adds_member_header() {
    let card = with_speaker(json!({ "schema": "2.0", "body": { "elements": [] } }), Some(&("研究员".into(), 3)));
    assert_eq!(card["header"]["title"]["content"], "研究员");
    assert_eq!(card["header"]["template"], member_template(Some(3)));
    let untouched = with_speaker(json!({ "schema": "2.0" }), None);
    assert!(untouched.get("header").is_none());
}
