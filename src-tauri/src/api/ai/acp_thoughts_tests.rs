use super::*;
use crate::api::ai::agent_activity::persist_activities;
use crate::db::conversation_db::Repository;

#[allow(dead_code)]
#[path = "../../db/tests/test_helpers.rs"]
mod fixture;

#[test]
fn test_acp_thoughts_survive_tool_and_reply_updates() {
    let (repo, conversation) = fixture::create_message_test_db();
    let message = repo.create(&fixture::create_test_message(
        conversation, "response", "", None, Some("round".into()),
    )).unwrap();
    let identity = AgentEventIdentity::new("acp", conversation).with_response_message(message.id);
    let mut thoughts = AcpThoughts::default();
    assert!(thoughts.finish(false, None).is_none());
    let first = thoughts.append(&identity, 0, "核对").unwrap();
    let next = thoughts.append(&identity, 0, "资料").unwrap();
    assert_eq!(first["item_id"], next["item_id"]);
    assert_eq!(next["output"], "核对资料");
    let done = thoughts.finish(false, None).unwrap();
    assert_eq!(done["status"], "success");
    assert!(done["sequence"].as_u64() > next["sequence"].as_u64());
    assert!(thoughts.finish(false, None).is_none());
    let tool = "🔎<!-- MCP_TOOL_CALL:{} -->";
    repo.update_content(message.id, tool).unwrap();
    let second = thoughts.append(&identity, tool.chars().count(), "确认结果").unwrap();
    assert_ne!(first["item_id"], second["item_id"]);
    assert_eq!(second["response_message_id"], message.id);
    assert_eq!(second["content_offset"], tool.chars().count());
    thoughts.finish(false, None).unwrap();
    persist_activities(&repo, message.id, &thoughts.items).unwrap();
    let reply = format!("{tool}完成");
    repo.update_content(message.id, &reply).unwrap();
    let saved = repo.read(message.id).unwrap().unwrap();
    assert_eq!(saved.content, reply);
    assert_eq!(crate::db::butler_execution::agent_final_text(
        &saved.content, saved.metadata_json.as_deref(),
    ), None);
    let metadata: Value = serde_json::from_str(saved.metadata_json.as_deref().unwrap()).unwrap();
    let items = metadata["agent_activities"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["kind"], "reasoning");
    assert_eq!(items[0]["agent_kind"], "acp");
    assert_eq!(items[0]["output"], "核对资料");
    assert_eq!(items[1]["output"], "确认结果");
    assert_eq!(thoughts.text(), "核对资料确认结果");
}

#[test]
fn test_acp_thoughts_are_scoped_to_a_turn_and_settle_on_stop() {
    let identity = AgentEventIdentity::new("acp", 1).with_response_message(7);
    let mut thoughts = AcpThoughts::default();
    assert!(thoughts.append(&identity, 0, "").is_none());
    let first = thoughts.append(&identity, 0, "草稿").unwrap();
    assert_eq!(thoughts.finish(true, None).unwrap()["status"], "cancelled");
    let mut next = AcpThoughts::default();
    let second = next.append(&identity.with_response_message(8), 0, "本轮").unwrap();
    assert_ne!(first["item_id"], second["item_id"]);
    assert_eq!(next.finish(false, Some("failed")).unwrap()["status"], "failed");
    assert_eq!(next.text(), "本轮");
}
