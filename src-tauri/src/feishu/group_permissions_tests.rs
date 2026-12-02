use super::*;
use serde_json::json;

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
