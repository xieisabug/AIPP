use super::*;
use serde_json::json;

#[test]
fn test_notification_file_and_management_actions_match_their_allowed_scopes() {
    let offer = |operation| Offer::permission(OPERATION_PERMISSION_REQUEST_EVENT,
        &json!({"request_id":"r1", "operation": operation})).unwrap();
    assert_eq!(offer("read_file").choices.iter().map(|(_, r)| r.clone()).collect::<Vec<_>>(), [
        Reply::Operation("allow"), Reply::Operation("deny"), Reply::Operation("allow_for_conversation"),
        Reply::Operation("allow_for_assistant"), Reply::Operation("allow_and_save"),
    ]);
    assert_eq!(offer("superadmin_execute").choices.len(), 2);
}

fn agent(kind: &str, choices: &[(&str, &str, &str)]) -> Offer {
    let options: Vec<_> = choices.iter().map(|(id, name, kind)|
        json!({"option_id":id,"name":name,"kind":kind})).collect();
    Offer::permission(ACP_PERMISSION_REQUEST_EVENT, &json!({
        "request_id":"agent-1","tool_call_id":"call-1","agent_kind":kind,"options":options
    })).unwrap()
}

#[test]
fn test_notification_agent_uses_offered_ids_and_separates_cancellation() {
    let cancel = "__aipp_cancel_permission__";
    let bridge = agent("antigravity", &[("native-no","No","reject_once"), (cancel,"No","reject_once")]);
    assert_eq!(bridge.choices, [
        ("拒绝".into(), Reply::Agent(Some("native-no".into()))),
        ("取消请求".into(), Reply::Agent(Some(cancel.into()))),
    ]);
    let generic = agent("acp", &[("cancel","Deny","reject_once"), ("persist","Always","allow_always")]);
    assert_eq!(generic.choices[0].1, Reply::Agent(Some("cancel".into())));
    assert_eq!(generic.choices[1].0, "始终允许");
    assert_eq!(generic.choices.last().unwrap().1, Reply::Agent(None));
    let codex = agent("codex_app_server", &[("acceptForSession","Allow","allow_always"),
        ("execpolicy:5","允许并记住命令前缀：git status","allow_always"), ("cancel","拒绝并中止本轮","reject_always")]);
    assert_eq!(codex.choices.len(), 3);
    assert_eq!(codex.choices[0].0, "本会话允许");
    assert_eq!(codex.choices[1].1, Reply::Agent(Some("execpolicy:5".into())));
    assert_eq!(codex.choices[2].0, "拒绝并中止本轮");
}

#[test]
fn test_notification_tickets_isolate_requests_and_every_overflow_choice() {
    let mut tickets = Tickets::new();
    let file = Offer::permission(OPERATION_PERMISSION_REQUEST_EVENT,
        &json!({"request_id":"one","operation":"write_file"})).unwrap();
    let a = Ticket::register_in(&mut tickets, Some(4), file).unwrap();
    let b = Ticket::register_in(&mut tickets, Some(4), Offer::tool(82)).unwrap();
    assert!(Ticket::register_in(&mut tickets, Some(4), Offer::tool(82)).is_none());
    let page = a.buttons(0, 4);
    assert_eq!(page.len(), 4);
    let (next, action) = lookup(&tickets, &page[3].key).unwrap();
    assert_eq!(next.id, a.id);
    assert_eq!(action, "page-3");
    let next = a.buttons(3, 4);
    let (owner, index) = lookup(&tickets, &next[1].key).unwrap();
    assert_eq!(owner.offer.choices[index.parse::<usize>().unwrap()].1, Reply::Operation("allow_and_save"));
    tickets.remove(&a.id);
    assert!(lookup(&tickets, &next[0].key).is_none());
    assert_eq!(lookup(&tickets, &b.buttons(0, 5)[1].key).unwrap().0.offer.target, Target::Tool(82));
    assert!(lookup(&tickets, "").is_none());
}

#[test]
fn test_notification_vault_actions_require_the_offered_destination() {
    let mut request = VaultUseRequest {
        request_id: "vault-1".into(), conversation_id: Some(7), message_id: None, group_anchor: None,
        assistant_name: None, entries: vec![], tool: "shell".into(), preview: String::new(), preview_kind: "command",
        destination: crate::vault::placeholder::Destination { kind: "local", label: "命令".into(), origin: None, insecure: false },
        can_allow_conversation: true, can_always: false, created_at: 0,
    };
    assert_eq!(Offer::vault(&request).choices[2].1, Reply::Vault(Decision::Conversation));
    request.can_allow_conversation = false;
    assert_eq!(Offer::vault(&request).choices.len(), 2);
    request.destination.origin = Some("https://example.com:8443".into());
    request.can_always = true;
    assert_eq!(Offer::vault(&request).choices[2], ("始终允许用于 example.com:8443".into(), Reply::Vault(Decision::Always)));
    assert_eq!(Offer::input("input".into()).choices, [
        ("前往填写".into(), Reply::Open), ("拒绝".into(), Reply::DeclineInput),
    ]);
}
