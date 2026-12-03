use super::*;

fn roster() -> Vec<group::Member> {
    ["研究员", "设计师"].into_iter().enumerate().map(|(index, name)| group::Member {
        id: index as i64 + 1, group_id: 8, name: name.into(), assistant_id: 10 + index as i64,
        conversation_id: 20 + index as i64, joined_after: 0, delivered_through: 0, active: true,
    }).collect()
}

#[test]
fn test_toggle_and_route_next_message() {
    let members = roster();
    let mut selected = vec![];
    toggle(&mut selected, "2");
    toggle(&mut selected, "1");
    assert_eq!(route_body(&selected, &members, "对一下交付".into(), false).unwrap(), "@设计师 @研究员 对一下交付");
    assert_eq!(route_body(&selected, &members, "@研究员 查一下".into(), false).unwrap(), "@研究员 查一下");
    assert_eq!(route_body(&selected, &members, "请继续".into(), true).unwrap(), "请继续");
    toggle(&mut selected, ALL);
    assert_eq!(route_body(&selected, &members, String::new(), false).unwrap(), "@所有人");
    toggle(&mut selected, "1");
    assert_eq!(prefix(&selected, &members).unwrap(), "@研究员");
    assert!(prefix(&selected, &members[1..]).is_err());
    toggle(&mut selected, "1");
    assert_eq!(route_body(&selected, &members, "普通消息".into(), false).unwrap(), "普通消息");
}

#[test]
fn test_panel_is_scoped_to_the_operator_chat_binding_and_lifetime() {
    let config = FeishuRuntimeConfig {
        pairing_only: false, butler_enabled: true, enabled: true, app_id: "panel_scope_test".into(),
        app_secret: String::new(), base_url: String::new(), allow_p2p: true, allow_group: false,
        only_reply_feishu_originated: false, allowed_open_ids: Default::default(), allowed_chat_ids: Default::default(),
    };
    let key = key(&config, "chat", "alice");
    let panel = Panel { group_id: 8, message_id: "first".into(), selected: vec!["1".into()], expires: Instant::now() + TTL };
    lock(&PANELS).insert(key.clone(), panel);
    assert!(current(&config, "chat", "alice", 8).unwrap().is_armed());
    assert!(current(&config, "chat", "bob", 8).is_none());
    assert!(current(&config, "another_chat", "alice", 8).is_none());
    assert!(current(&config, "chat", "alice", 9).is_none());
    lock(&PANELS).get_mut(&key).unwrap().expires = Instant::now();
    assert!(current(&config, "chat", "alice", 8).is_none());
    lock(&PANELS).remove(&key);
}

#[test]
fn test_panel_commands_card_and_form() {
    for input in ["@", "/@", "/members", "/AT"] { assert_eq!(parse_command(input), Some(Command::Members)); }
    assert_eq!(parse_command("@研究员"), None);
    let panel = card(8, &roster(), &["1".into()]);
    let body = panel["body"]["elements"].as_array().unwrap();
    let columns = body[0]["columns"].as_array().unwrap();
    assert_eq!(columns.len(), 3);
    assert_eq!(columns[1]["elements"][0]["type"], "primary");
    assert_eq!(columns[0]["elements"][0]["behaviors"][0]["value"]["target"], "all");
    let form = body.last().unwrap();
    assert_eq!(form["tag"], "form");
    let fold = &form["elements"][0];
    assert_eq!(fold["expanded"], false);
    let fields = &fold["elements"];
    assert_eq!(fields[0]["options"].as_array().unwrap().len(), 3);
    assert_eq!(fields[1]["name"], "body");
    assert_eq!(fields[2]["form_action_type"], "submit");
}
