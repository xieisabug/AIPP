use super::*;

#[test]
fn test_menu_links_use_receipt_then_position_for_feishu_and_lark() {
    let mut receipt: SendMessageData = serde_json::from_value(json!({"message_id":"om_1","message_position":"0"})).unwrap();
    assert_eq!(message_link(&receipt, "https://open.feishu.cn","oc_1").unwrap(), "https://applink.feishu.cn/client/chat/open?openChatId=oc_1&position=0");
    receipt.message_position = Some(json!(123));
    assert_eq!(message_link(&receipt, "https://open.larksuite.com","oc_2").unwrap(), "https://applink.larksuite.com/client/chat/open?openChatId=oc_2&position=123");
    receipt.message_position = None;
    assert!(message_link(&receipt, "https://open.feishu.cn","oc_1").is_err());
    receipt.message_app_link = Some("https://applink.feishu.cn/native".into());
    assert_eq!(message_link(&receipt, "", "oc_1").unwrap(), "https://applink.feishu.cn/native");
}

#[test]
fn test_renew_menu_before_card_interaction_expires() {
    let state = State { issued_at: 100, ..State::default() };
    assert!(!renewal_due(&state, 100 + RENEW_AFTER - 1));
    assert!(renewal_due(&state, 100 + RENEW_AFTER));
    assert!(renewal_due(&state, 100 + 30 * 86400));
}

#[test]
fn test_renewal_resumes_partial_patch_and_preserves_unrelated_menu_items() {
    let anchor = |url: &str| Anchor { id: url.into(), url: url.into() };
    let state = State {
        menu_id: Some("ours".into()),
        previous_links: Some(["old-members".into(), "old-reset".into()]),
        members: Some(anchor("new-members")), reset: Some(anchor("new-reset")),
        ..State::default()
    };
    let payload = menu_payload("new-members", "old-reset");
    let mut item = payload["menu_tree"]["chat_menu_top_levels"][0].clone();
    item["chat_menu_top_level_id"] = json!("ours");
    item["children"][0]["chat_menu_second_level_id"] = json!("members-id");
    item["children"][1]["chat_menu_second_level_id"] = json!("reset-id");
    item["children"].as_array_mut().unwrap().reverse();
    let items = [item.clone()];
    let children = renewal_children(&items, &state).unwrap();
    assert_eq!(children[0]["chat_menu_second_level_id"], "members-id");
    assert_eq!(children[1]["chat_menu_second_level_id"], "reset-id");
    item["children"][0]["chat_menu_item"]["redirect_link"]["common_url"] = json!("user-link");
    assert!(renewal_children(&[item], &state).is_none());
    assert!(owned_id(&items, &state).is_none());
}

#[test]
fn test_menu_binding_generation_changes_after_unbinding_the_same_group() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE butler_chat_group(id INTEGER PRIMARY KEY); INSERT INTO butler_chat_group VALUES(1);").unwrap();
    store::schema(&conn).unwrap();
    let bind = || conn.execute("INSERT INTO feishu_group_binding(chat_id,group_id,bound_by) VALUES('chat',1,'user')", []).unwrap();
    bind();
    let first = load(&conn, "chat", 1, "app").unwrap();
    assert_eq!(load(&conn, "chat", 1, "app").unwrap().generation, first.generation);
    assert!(load(&conn, "forwarded", 1, "app").is_err());
    assert!(load(&conn, "chat", 1, "other_app").is_err());
    store::unbind_group(&conn, 1).unwrap();
    assert!(for_group(&conn, 1).unwrap().is_none());
    bind();
    assert_ne!(load(&conn, "chat", 1, "app").unwrap().generation, first.generation);
}

#[test]
fn test_menu_ownership_requires_both_card_links() {
    let state = State {
        members: Some(Anchor { id: "om_1".into(), url: "https://example.com/members".into() }),
        reset: Some(Anchor { id: "om_2".into(), url: "https://example.com/reset".into() }),
        ..State::default()
    };
    let payload = menu_payload("https://example.com/members", "https://example.com/reset");
    let mut ours = payload["menu_tree"]["chat_menu_top_levels"][0].clone();
    assert_eq!(ours["chat_menu_item"]["action_type"], "NONE");
    assert_eq!(ours["children"][1]["chat_menu_item"]["name"], "重置成员上下文");
    assert_eq!(ours["children"][1]["chat_menu_item"]["action_type"], "REDIRECT_LINK");
    ours["chat_menu_top_level_id"] = json!("ours");
    let mut other = ours.clone();
    other["children"][1]["chat_menu_item"]["redirect_link"]["common_url"] = json!("https://example.com/other");
    assert_eq!(owned_id(&[other.clone()], &state), None);
    assert_eq!(owned_id(&[other, ours], &state), Some("ours"));
}

#[test]
fn test_confirmation_scoped_to_current_operator_message_and_binding() {
    let mut pending = Confirmation {
        app_id:"app".into(), chat:"chat".into(), group:1, generation:"binding".into(), user:"owner".into(),
        message:"card".into(), ids:vec![5], expires:Instant::now()+Duration::from_secs(300),
    };
    assert!(pending.matches("app","chat",1,"binding","owner","card"));
    assert!(!pending.matches("app","chat",1,"binding","other","card"));
    assert!(!pending.matches("app","forward",1,"binding","owner","card"));
    assert!(!pending.matches("app","chat",1,"rebound","owner","card"));
    assert!(!pending.matches("app","chat",1,"binding","owner","old"));
    pending.expires = Instant::now();
    assert!(!pending.matches("app","chat",1,"binding","owner","card"));
}
