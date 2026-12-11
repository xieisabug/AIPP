use super::*;
use serde_json::json;

#[test]
fn test_menu_permissions_do_not_block_binding_or_accept_user_grants() {
    let read = json!({"scope_name":"im:chat.menu_tree:read","grant_status":1});
    let write = json!({"scope_name":"im:chat.menu_tree:write_only","grant_status":1});
    assert_eq!(missing_scopes(&[read.clone()], GroupAccess::Menu), ["im:chat.menu_tree:write_only"]);
    assert!(missing_scopes(&[read, write], GroupAccess::Menu).is_empty());
    assert!(missing_scopes(&[json!({"scope_name":"im:chat","grant_status":1})], GroupAccess::Menu).is_empty());
    assert_eq!(missing_scopes(&[json!({"scope_name":"im:chat","scope_type":"user","grant_status":1})], GroupAccess::Menu).len(), 2);
}

#[test]
fn test_attachment_scope_only_requested_for_downloading() {
    assert_eq!(missing_scopes(&[], GroupAccess::Bind), ["im:message.group_msg"]);
    assert_eq!(missing_scopes(&[], GroupAccess::Attachments), ["im:message.history:readonly"]);
    for scope in ["im:message", "im:message:readonly", "im:message.history:readonly"] {
        assert!(missing_scopes(&[json!({"scope_name":scope,"grant_status":1})], GroupAccess::Attachments).is_empty());
    }
}

#[test]
fn test_grants_match_operation_and_identity() {
    let mentions = json!({"scope_name":"im:message.group_at_msg:readonly","grant_status":1,"scope_type":"tenant"});
    let read = json!({"scope_name":"im:message.group_msg","grant_status":1});
    let user_grant = json!({"scope_name":"im:message.group_msg","grant_status":1,"scope_type":"user"});
    let pending = json!({"scope_name":"im:message.group_msg","grant_status":2});
    assert!(missing_scopes(&[mentions.clone()], GroupAccess::Mentions).is_empty());
    assert_eq!(missing_scopes(&[mentions, pending, user_grant], GroupAccess::Bind), ["im:message.group_msg"]);
    assert!(missing_scopes(&[read.clone()], GroupAccess::Bind).is_empty());
    assert_eq!(missing_scopes(&[read.clone()], GroupAccess::CreateChat), ["im:chat:create"]);
    assert!(missing_scopes(&[read, json!({"scope_name":"im:chat","grant_status":1})], GroupAccess::CreateChat).is_empty());
}
