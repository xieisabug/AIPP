use super::*;

#[test]
fn test_codex_legacy_approvals_use_legacy_decisions() {
    for method in [EXEC, PATCH] {
        for (choice, expected) in [
            ("accept", "approved"),
            ("acceptForSession", "approved_for_session"),
            ("cancel", "abort"),
        ] {
            let options = codex_permission_options(method, &json!({}));
            assert!(options.iter().any(|item| item.option_id == choice));
            assert_eq!(
                codex_approval_response(
                    method,
                    &json!({}),
                    AcpPermissionDecision::Selected(choice.into())
                )["decision"],
                expected
            );
        }
        assert!(legacy_response("decline")["decision"]["denied"]["rejection"].is_string());
        assert_eq!(legacy_response("future")["decision"], "abort");
    }
}

#[test]
fn test_codex_network_rule_and_human_approval_preserve_advertised_scope() {
    let method = "item/commandExecution/requestApproval";
    for action in ["allow", "deny"] {
        let rule = json!({"applyNetworkPolicyAmendment":{"network_policy_amendment":{"host":"example.org","action":action}}});
        let mut params = json!({"availableDecisions":["accept","acceptForSession",rule,"cancel"]});
        let options = codex_permission_options(method, &params);
        assert!(options
            .iter()
            .any(|o| o.option_id == "network:2" && o.name.contains("example.org")));
        assert_eq!(
            codex_approval_response(
                method,
                &params,
                AcpPermissionDecision::Selected("network:2".into())
            )["decision"],
            rule
        );
        for kind in ["humanCommand", "writeStdin"] {
            params["kind"] = json!(kind);
            let options = codex_permission_options(method, &params);
            assert!(options
                .iter()
                .all(|o| matches!(o.option_id.as_str(), "accept" | "decline" | "cancel")));
            assert_eq!(
                codex_approval_response(
                    method,
                    &params,
                    AcpPermissionDecision::Selected("network:2".into())
                )["decision"],
                "cancel"
            );
        }
    }
}

#[test]
fn test_codex_permissions_can_narrow_scope_and_request_strict_review() {
    let params = json!({"permissions":{"network":{"enabled":true},"fileSystem":{"read":["/tmp"]}}});
    let method = "item/permissions/requestApproval";
    let options = codex_permission_options(method, &params);
    for key in ["network", "fileSystem"] {
        let selection = format!("only:{key}");
        assert!(options.iter().any(|o| o.option_id == selection));
        assert_eq!(
            permission_response(&params, &selection),
            json!({"permissions":{(key):params["permissions"][key]},"scope":"turn"})
        );
    }
    assert_eq!(permission_response(&params, "strict")["strictAutoReview"], true);
    assert_eq!(permission_response(&params, "only:any")["permissions"], json!({}));
}

#[test]
fn test_codex_duplicate_question_text_roundtrips_and_respects_other() {
    let params = json!({"questions":[{"id":"a","question":"Name?","isOther":false},{"id":"b","question":"Name?","isOther":true}]});
    let (request, mapping) = codex_user_input_request(&params).unwrap();
    assert_eq!(request.questions[0].allow_other, Some(false));
    let answers = request
        .questions
        .iter()
        .zip(["Alice", "Bob"])
        .map(|(q, v)| (q.answer_key.clone().unwrap(), v.into()))
        .collect();
    let result = codex_user_input_response(&mapping, &answers);
    assert_eq!(result["answers"]["a"]["answers"][0], "Alice");
    assert_eq!(result["answers"]["b"]["answers"][0], "Bob");
    assert!(codex_user_input_request(
        &json!({"questions":[{"id":"a","question":"1"},{"id":"a","question":"2"}]})
    )
    .is_err());
}

#[test]
fn test_codex_dynamic_tools_require_exact_enabled_registrations() {
    let payload = json!([{"server_id":8,"tools":[
        {"tool_id":34,"tool_name":"read","parameters":"{}"},
        {"tool_id":35,"tool_name":"disabled","is_enabled":false},
        {"tool_id":36,"tool_name":"other"}
    ]}])
    .to_string();
    let specs = crate::acp_mcp_bridge::codex_dynamic_specs(
        &payload,
        "aipp_t34_read,aipp_t35_disabled,other",
    )
    .unwrap();
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0]["name"], "aipp_t34_read");
    assert_eq!(specs[0]["type"], "function");
    assert_eq!(dynamic_result(false, "denied")["success"], false);
    let session =
        Session { thread: Some("t".into()), turn: Some("u".into()), dynamic_tools: specs };
    assert!(session
        .foreign_request(&json!({"method":DYNAMIC,"params":{"threadId":"t","turnId":"old"}})));
    assert!(session.foreign_request(&json!({"method":EXEC,"params":{"conversationId":"old"}})));
    assert!(
        !session.foreign_request(&json!({"method":DYNAMIC,"params":{"threadId":"t","turnId":"u"}}))
    );
}

#[test]
fn test_codex_dynamic_output_keeps_json_text_and_media_in_order() {
    let reply = dynamic_output(&json!({"content":[
        {"type":"json","json":{"count":3}},
        {"type":"text","text":"ready"},
        {"type":"image","data":"AAAA","mimeType":"image/png"},
        {"type":"audio","data":"AQID","mimeType":"audio/wav"}
    ]}));
    assert_eq!(reply["contentItems"][0]["text"], r#"{"count":3}"#);
    assert_eq!(reply["contentItems"][1]["text"], "ready");
    assert_eq!(reply["contentItems"][2]["imageUrl"], "data:image/png;base64,AAAA");
    assert_eq!(reply["contentItems"][3]["audioUrl"], "data:audio/wav;base64,AQID");
}

#[test]
fn test_codex_unsupported_auth_callbacks_return_only_correlated_errors() {
    for method in ["account/chatgptAuthTokens/refresh", "attestation/generate"] {
        let reply = unavailable(
            &json!({"method":method,"id":"r","params":{"previousAccountId":"private-id"}}),
        )
        .unwrap();
        assert_eq!(reply["id"], "r");
        assert_eq!(reply["error"]["code"], -32000);
        assert!(reply.get("result").is_none());
        assert!(!reply.to_string().contains("private-id"));
    }
    assert!(unavailable(&json!({"method":"future"})).is_none());
}
