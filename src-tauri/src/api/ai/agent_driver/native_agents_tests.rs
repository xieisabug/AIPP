use crate::api::ai::agent_driver::capabilities::AttachmentInput;
use super::*;

#[test]
fn test_native_todo_plan_maps_cursor_and_opencode_snapshots() {
    for running in ["inProgress", "in_progress"] {
        let entries = native_todo_plan(&json!([
            {"content":"Count","status":running},{"content":"Report","status":"pending","priority":"high"},
            {"content":"Verify","status":"completed"},{"content":"Optional","status":"cancelled"}
        ])).unwrap();
        assert_eq!(entries[0], json!({"content":"Count","status":"in_progress","priority":"medium"}));
        assert_eq!(entries[1]["priority"], "high");
        assert_eq!(entries[2]["status"], "completed");
        assert_eq!(entries[3]["status"], "cancelled");
    }
    assert!(native_todo_plan(&json!([{"content":"Missing status"}])).is_none());
    assert_eq!(native_todo_plan(&json!([])), Some(vec![]));
}

#[test]
fn test_antigravity_plan_reads_successful_update_steps() {
    let call = json!({"id":"call_1", "kind":"tool", "title":"Run update_steps", "status":"running",
        "metadata":{"tool":"update_steps"}, "input":{"steps":[
            {"title":"Count", "status":"done"}, {"title":"Report", "status":"in_progress"},
            {"title":"Review", "status":"pending"}]}});
    let running = merge_activity(None, &call, 0, 0);
    assert!(antigravity_plan(&running).is_none());
    let mut activity = merge_activity(Some(&running), &json!({"id":"call_1","status":"success"}), 0, 0);
    assert_eq!(antigravity_plan(&activity).unwrap(), vec![
        json!({"content":"Count","status":"completed","priority":"medium"}),
        json!({"content":"Report","status":"in_progress","priority":"medium"}),
        json!({"content":"Review","status":"pending","priority":"medium"}),
    ]);
    activity["metadata"]["server"] = json!("external");
    assert!(antigravity_plan(&activity).is_none());
    activity["metadata"].as_object_mut().unwrap().remove("server");
    activity["input"]["steps"][2]["status"] = json!("unknown");
    assert!(antigravity_plan(&activity).is_none());
    activity["input"]["steps"] = json!([]);
    assert_eq!(antigravity_plan(&activity), Some(vec![]));
    activity["status"] = json!("failed");
    assert!(antigravity_plan(&activity).is_none());
}

#[test]
fn test_native_activity_checkpoint_timing() {
    let running = merge_activity(None, &json!({"id":"cmd","status":"running"}), 0, 0);
    let progress = merge_activity(Some(&running), &json!({"id":"cmd","output":"partial"}), 0, 0);
    assert!(should_save_activity(None, &running, Duration::ZERO));
    assert!(!should_save_activity(Some(&running), &progress, Duration::from_millis(10)));
    assert!(should_save_activity(Some(&running), &progress, Duration::from_secs(1)));
    for status in ["success", "failed", "cancelled"] {
        let done = merge_activity(Some(&progress), &json!({"id":"cmd","status":status}), 0, 0);
        assert!(should_save_activity(Some(&progress), &done, Duration::ZERO));
    }
}

#[test]
fn test_native_profile_permission_defaults_reach_dispatch_and_respect_proactive_mode() {
    use crate::api::ai::agent_driver::queued_permission_fixture::Queue;
    let queue = Queue::new();
    for (driver, key, selected, proactive) in [
        ("cursor", "cursor_auto_review", "off", "on"),
        ("opencode", "opencode_permission", "allow", "ask"),
    ] {
        let saved = AssistantModelConfig { id: 1, assistant_id: 1, assistant_model_id: 1,
            name: key.into(), value: Some(selected.into()), value_type: "string".into() };
        let mut config = configuration(&[saved], &[], None).unwrap();
        config.load_dispatch_permissions(&queue.conn, queue.cid, driver, 1).unwrap();
        assert_eq!(config.wire[key], selected);
        config.apply_conversation_permissions(driver, crate::proactive::tools::PROACTIVE_RUN_KIND);
        assert_eq!(config.wire[key], proactive);
    }
}

#[test]
fn test_next_permissions_launch_changes_only_for_startup_settings() {
    let signature = |driver, runtime, key: &str, value: &str| {
        let mut config = configuration(&[], &[], None).unwrap();
        config.wire["runtime"] = json!(runtime);
        config.apply_next_permissions(driver, [(key.to_owned(), value.to_owned())].into_iter().collect()).unwrap();
        let mut signature = config.wire.clone();
        let control = config.live_permission(driver, &mut signature);
        (signature, control)
    };
    for (driver, runtime, key, first, second, restart) in [
        ("kiro", "cli", "autopilot", "off", "on", false),
        ("antigravity", "cli", "antigravity_mode", "default", "auto", false),
        ("antigravity", "cli", "antigravity_mode", "default", "yolo", true),
        ("antigravity", "standalone", "antigravity_mode", "default", "yolo", false),
        ("pi", "cli", "pi_approval", "all", "read_only", true),
        ("cursor", "cli", "cursor_auto_review", "on", "off", true),
        ("opencode", "cli", "opencode_permission", "default", "ask", true),
    ] {
        let (before, _) = signature(driver, runtime, key, first);
        let (after, control) = signature(driver, runtime, key, second);
        assert_eq!(before != after, restart, "{driver} {runtime} {second}");
        if !restart { assert_eq!(control, Some((key, second.into()))); }
    }
}

#[test]
fn test_native_agent_usage_normalizes_protocols_and_sums_requests() {
    for (driver, input, output, total, expected_output) in [
        ("pi", 10, 12, 0, 12), ("cursor", 10, 12, 0, 12),
        ("opencode", 10, 12, 0, 15), ("kiro", 60, 12, 72, 12),
        ("antigravity", 10, 12, 75, 15),
    ] {
        let mut usage = TurnUsage::default();
        for _ in 0..2 {
            usage.add(driver, serde_json::from_value(json!({
                "inputTokens": input, "outputTokens": output, "totalTokens": total,
                "cachedReadTokens": 45, "cachedWriteTokens": 5, "thoughtTokens": 3
            })).unwrap());
        }
        assert_eq!((usage.input, usage.output), (120, expected_output * 2), "{driver}");
        assert_eq!(usage.total(), 120 + expected_output * 2);
        assert_eq!(usage.metadata()["cached_input_tokens"], 90);
        assert_eq!(usage.metadata()["cached_write_tokens"], 10);
    }
}

#[test]
fn test_native_agent_proxy_environment_and_cache_key() {
    for driver in DRIVER_IDS {
        let mut config = configuration(&[], &[], None).unwrap();
        config.env.insert("no_proxy".into(), "internal.test".into());
        config.env.insert("HTTPS_PROXY".into(), "http://custom.test".into());
        let mut other = config.clone();
        let original = config.probe_cache_key(driver);
        config.apply_proxy(driver, Some("http://proxy.test"));
        assert_eq!(config.env["HTTPS_PROXY"], "http://custom.test");
        assert_eq!(config.env["HTTP_PROXY"], "http://proxy.test");
        for host in ["internal.test", "localhost", "127.0.0.1", "::1"] {
            assert!(config.env["NO_PROXY"].split(',').any(|entry| entry == host));
        }
        assert_eq!(config.env["NO_PROXY"], config.env["no_proxy"]);
        assert_eq!(config.wire["useProxy"].as_bool().unwrap_or(false), driver == "cursor");
        assert_ne!(config.probe_cache_key(driver), original);
        let first = config.probe_cache_key(driver);
        other.apply_proxy(driver, Some("http://other.test"));
        assert_ne!(first, other.probe_cache_key(driver));
    }
}

#[test]
fn test_native_agent_restore_capabilities_in_session_snapshots() {
    let sessions = |driver: &'static str, snapshot: Value| {
        let payload = super::super::capabilities::snapshot_event_payload(
            driver, NativeDriver(driver).declaration(), Some(&snapshot),
        ).unwrap();
        payload["state"]["agent_capabilities"]["sessions"].clone()
    };
    for driver in ["pi", "cursor", "opencode", "antigravity"] {
        let caps = sessions(driver, json!({"session_id":"saved"}));
        assert_eq!(caps["resume"]["support"], "supported", "{driver}");
    }
    let caps = sessions("kiro", json!({"session_id":"saved"}));
    assert_eq!(caps["resume"]["support"], "unknown");
    let caps = sessions("kiro", json!({"session_id":"saved", "load_session_supported":true, "session_resume_supported":false}));
    assert_eq!(caps["load"]["support"], "supported");
    assert_eq!(caps["resume"]["support"], "unsupported");
}

#[test]
fn test_agent_output_focus_native_first_response() {
    for frame in [
        json!({"type":"text","text":"answer"}),
        json!({"type":"activity","id":"thinking:1","kind":"reasoning","output":"thought"}),
        json!({"type":"activity","id":"call:1","kind":"tool","status":"running"}),
    ] {
        assert!(is_native_output(&frame), "{frame}");
    }
    for frame in [
        json!({"type":"response","ok":true}), json!({"type":"config_options"}),
        json!({"type":"text","text":""}), json!({"type":"activity"}),
        json!({"type":"done"}),
    ] {
        assert!(!is_native_output(&frame), "{frame}");
    }
}

/// T3 Cursor lifecycle: a completed agent turn does not prove unfinished tools succeeded.
#[test]
fn test_native_agents_unfinished_tools_never_become_success_on_turn_completion() {
    for (kind, status) in ["tool", "command", "patch", "file_read", "file_search", "file_write"].iter().flat_map(|kind| ["pending", "executing"].map(|status| (*kind, status))) {
        let mut tool = json!({"kind":kind, "status":status,"sequence":3});
        assert!(settle_activity(&mut tool, false, None));
        assert_eq!(tool["status"], "cancelled");
        assert_eq!(tool["sequence"], 4);
        assert!(tool["error"].as_str().unwrap().contains("未返回工具终态"));
    }
    let mut finished = json!({"kind":"tool", "status":"success","sequence":3});
    assert!(!settle_activity(&mut finished, false, Some("transport failed")));
    assert_eq!(finished["status"], "success");
}

#[test]
fn test_native_agents_terminal_activity_preserves_failure_and_cancellation() {
    let mut failed = json!({"kind":"tool", "status":"executing","sequence":1});
    assert!(settle_activity(&mut failed, false, Some("SDK transport closed")));
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["error"], "SDK transport closed");
    let mut reasoning = json!({"kind":"reasoning", "status":"executing","sequence":1});
    assert!(settle_activity(&mut reasoning, false, None));
    assert_eq!(reasoning["status"], "success");
    let mut cancelled = json!({"kind":"reasoning", "status":"executing","sequence":1});
    assert!(settle_activity(&mut cancelled, true, None));
    assert_eq!(cancelled["status"], "cancelled");
}

#[test]
fn test_native_agents_activity_updates_advance_sequence_and_keep_initial_position() {
    let first = merge_activity(None, &json!({"id":"tool", "kind":"tool", "status":"running", "input":{"path":"a"}, "output":"one"}), 2, 0);
    let next = merge_activity(Some(&first), &json!({"id":"tool", "status":"success", "output":"two", "append":true}), 9, 5);
    assert_eq!(first["status"], "executing");
    assert_eq!(next["sequence"], 2);
    assert_eq!(next["content_offset"], 2);
    assert_eq!(next["input"]["path"], "a");
    assert_eq!(next["output"], "onetwo");
    assert_eq!(next["status"], "success");
    assert_eq!(next["order"], 0);
    assert_eq!(next["started_at"], first["started_at"]);
    assert!(next["finished_at"].is_string());
}

#[test]
fn test_native_agents_activity_metadata_survives_partial_and_terminal_frames() {
    let first = merge_activity(None, &json!({"id":"edit", "kind":"patch", "status":"running", "input":{"path":"a.rs"}, "metadata":{"tool":"edit", "cwd":"/repo"}}), 2, 0);
    let done = merge_activity(Some(&first), &json!({"id":"edit", "status":"failed", "error":"file missing", "metadata":{"changes":[{"path":"a.rs", "diff":"+hello"}], "rawResult":{"content":[]}}}), 9, 1);
    assert_eq!(done["metadata"]["tool"], "edit");
    assert_eq!(done["metadata"]["cwd"], "/repo");
    assert_eq!(done["metadata"]["changes"][0]["diff"], "+hello");
    assert_eq!(done["metadata"]["rawResult"], json!({"content":[]}));
    assert_eq!(done["input"]["path"], "a.rs");
    assert_eq!(done["error"], "file missing");
    assert_eq!(done["content_offset"], 2);
    assert_eq!(done["kind"], "patch");
    assert_eq!(done["status"], "failed");
}

#[test]
fn test_native_agents_replay_order_tracks_first_seen_position_not_update_count() {
    let mut activities = HashMap::new();
    let thought = merge_activity(None, &json!({"id":"thinking:1","kind":"reasoning","status":"running","output":"think","append":true}), 0, 0);
    activities.insert("thinking:1".into(), thought);
    let command = merge_activity(None, &json!({"id":"command","kind":"command","status":"running"}), 0, 1);
    activities.insert("command".into(), command);
    for _ in 0..30 {
        let next = merge_activity(activities.get("thinking:1"), &json!({"id":"thinking:1","kind":"reasoning","status":"running","output":"more","append":true}), 0, 2);
        activities.insert("thinking:1".into(), next);
    }
    let saved = json!({"agent_activities":ordered_activities(&activities)});
    let restored: Value = serde_json::from_str(&saved.to_string()).unwrap();
    assert_eq!(restored["agent_activities"][0]["item_id"], "thinking:1");
    assert_eq!(restored["agent_activities"][1]["item_id"], "command");
    assert_eq!(restored["agent_activities"][0]["order"], 0);
    assert_eq!(restored["agent_activities"][0]["sequence"], 31);
    let thought = activities.get_mut("thinking:1").unwrap();
    assert!(settle_activity(thought, true, None));
    assert_eq!(thought["order"], 0);
    assert!(thought["finished_at"].is_string());
}

#[test]
fn test_native_agents_register_distinct_drivers_without_acp_aliases() {
    let registry = super::super::registry::AgentDriverRegistry::default();
    super::super::native::register_builtin_drivers(&registry).unwrap();
    for (index, id) in DRIVER_IDS.iter().enumerate() {
        let instance = registry.resolve_provider(index as i64 + 1, id, Vec::new()).unwrap();
        assert_eq!(instance.driver_id, *id);
        let driver = registry.driver(id).unwrap();
        assert!(!driver.matches_provider("acp", &[]));
        assert!(driver.metadata().operations.cancel_prompt);
        assert_eq!(driver.metadata().operations.attachment_input, if matches!(*id, "antigravity" | "opencode" | "kiro") { AttachmentInput::PromptTextWithImagesAndPdf } else { AttachmentInput::PromptTextWithImages });
        let caps = serde_json::to_value(driver.capabilities()).unwrap();
        assert_eq!(caps["sessions"]["resume"]["support"], if *id == "kiro" { "unknown" } else { "supported" });
        assert_eq!(caps["attachments"]["image"]["support"], "unknown");
    }
    assert!(registry.resolve_provider(9, "opencode_go", Vec::new()).is_err());
}

#[test]
fn test_native_agents_environment_preserves_values_and_rejects_malformed_input() {
    let json = parse_environment(r#"{"TOKEN":"contains=equals", "FLAG":"true"}"#).unwrap();
    let lines = parse_environment("# comment\nTOKEN=contains=equals\nFLAG=true\n").unwrap();
    assert_eq!(json, lines);
    assert!(parse_environment("MISSING_VALUE").is_err());
    assert!(parse_environment(r#"{"TOKEN":42}"#).is_err());
    assert!(parse_environment("=invalid").is_err());
}

#[tokio::test]
async fn test_native_agents_control_preserves_protocol_errors_without_retry() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let control = NativeControl { driver: NativeDriver("pi"), tx, busy: Arc::new(AtomicBool::new(false)) };
    let actor = tokio::spawn(async move {
        let Some(Command::Request { wire, reply }) = rx.recv().await else { panic!("missing configuration request") };
        assert_eq!(wire["key"], "model");
        assert_eq!(wire["value"], "provider/opaque/model");
        reply.send(Err("Pi set_model: credential expired".into())).unwrap();
        assert!(timeout(Duration::from_millis(30), rx.recv()).await.is_err());
    });
    let failure = control.set_config_option("model".into(), "provider/opaque/model".into()).await.unwrap_err();
    assert!(failure.to_string().contains("credential expired"));
    actor.await.unwrap();
    assert!(control.cancel_current_prompt().await.is_err());
}

fn permission_option(id: &str, kind: &str) -> crate::api::ai::acp::AcpPermissionOptionPayload {
    crate::api::ai::acp::AcpPermissionOptionPayload { option_id: id.into(), name: id.into(), kind: kind.into() }
}

/// AIPP auto-review only ever answers with the one-time allow; everything else goes to the user with the reason.
#[test]
fn test_native_agents_review_outcome_allows_once_and_explains_holds() {
    let options = [permission_option("always", "allow_always"), permission_option("once", "allow_once"), permission_option("deny", "reject_once")];
    assert_eq!(review_outcome(&options, "safe", "只读查询"), ReviewOutcome::Allow("once".into()));
    match review_outcome(&options, "risky", "会删除工作区外的文件") {
        ReviewOutcome::Ask(reason) => assert!(reason.contains("会删除工作区外的文件")),
        other => panic!("risky requests must ask the user: {other:?}"),
    }
    match review_outcome(&options, "error", "自动审核模型未配置") {
        ReviewOutcome::Ask(reason) => assert!(reason.contains("未完成") && reason.contains("自动审核模型未配置")),
        other => panic!("failed reviews must ask the user: {other:?}"),
    }
    let only_always = [permission_option("always", "allow_always"), permission_option("deny", "reject_once")];
    match review_outcome(&only_always, "safe", "安全") {
        ReviewOutcome::Ask(reason) => assert!(reason.contains("没有提供「允许一次」")),
        other => panic!("a persistent allow is never chosen automatically: {other:?}"),
    }
}

#[test]
fn test_native_agents_review_and_permission_settings_follow_the_assistant() {
    use crate::db::assistant_db::AssistantModelConfig;
    let assistant = |name: &str, value: &str| AssistantModelConfig { id: 0, assistant_id: 1, assistant_model_id: 0, name: name.into(), value: Some(value.into()), value_type: "string".into() };
    let config = configuration(&[assistant("tool_review_mode", "auto_model"), assistant("pi_approval", "read_only")], &[], None).unwrap();
    assert_eq!(config.review, PermissionReview::Model);
    assert_eq!(config.wire["pi_approval"], "read_only");
    assert_eq!(config.wire["aipp_review"], true, "the review mode is part of the session signature");
    let manual = configuration(&[assistant("tool_review_mode", "off")], &[], None).unwrap();
    assert_eq!(manual.review, PermissionReview::Manual);
    for (saved, has_model, expected) in [
        (None, true, true), (None, false, false), (Some("off"), true, false),
        (Some("auto_model"), false, true), (Some("invalid"), true, false),
    ] {
        let configs = saved.map(|value| assistant("tool_review_mode", value));
        let config = configuration_with_review_default(configs.as_slice(), &[], None, has_model).unwrap();
        assert_eq!(config.review, if expected { PermissionReview::Model } else { PermissionReview::Manual });
        assert_eq!(config.wire["aipp_review"], expected);
    }
    let provider = LLMProviderConfig { id: 1, llm_provider_id: 2, name: "tool_review_mode".into(),
        value: "off".into(), append_location: String::new(), is_addition: false };
    for (value, expected) in [("", false), ("auto_model", true)] {
        let config = configuration_with_review_default(&[assistant("tool_review_mode", value)],
            std::slice::from_ref(&provider), None, true).unwrap();
        assert_eq!(config.review, if expected { PermissionReview::Model } else { PermissionReview::Manual });
    }
}

#[test]
fn test_unattended_permissions_use_native_modes_only_for_background_runs() {
    let base = configuration(&[], &[], None).unwrap();
    for (driver, key, modes) in [
        ("kiro", "kiro_autopilot", vec![("on", "off"), ("off", "off")]),
        ("pi", "pi_approval", vec![("none", "all"), ("read_only", "all"), ("all", "all")]),
        ("opencode", "opencode_permission", vec![("default", "ask"), ("allow", "ask"), ("ask", "ask")]),
        ("antigravity", "antigravity_mode", vec![("yolo", "auto"), ("auto", "auto"),
            ("auto_edit", "auto"), ("plan", "plan"), ("default", "default")]),
    ] {
        for (saved, expected) in modes {
            let mut config = base.clone();
            config.wire[key] = json!(saved);
            config.apply_conversation_permissions(driver, "butler_contact");
            assert_eq!(config.wire[key], saved);
            assert_eq!(config.review, PermissionReview::Manual);
            for kind in [crate::proactive::tools::PROACTIVE_RUN_KIND, "scheduled_run"] {
                let mut config = config.clone();
                config.apply_conversation_permissions(driver, kind);
                assert_eq!(config.wire[key], expected, "{driver} {kind} {saved}");
                assert_eq!(config.wire["aipp_review"], true);
                assert_eq!(config.review, PermissionReview::Unattended);
            }
        }
    }
    for driver in DRIVER_IDS {
        let mut config = base.clone();
        config.apply_conversation_permissions(driver, "scheduled_run");
        assert_eq!(config.review, PermissionReview::Unattended, "{driver}");
        if driver == "kiro" { assert_eq!(config.wire["kiro_autopilot"], "off"); }
        if driver == "pi" { assert_eq!(config.wire["pi_approval"], "all"); }
    }
}

#[test]
fn test_config_rejection_replies_to_caller_and_allows_next_config() {
    let request = json!({"type":"config", "key":"model", "value":"new"});
    let mut current = json!("old");
    let (reply, mut receiver) = oneshot::channel();
    handle_bridge_response(&json!({"ok":false, "config_rejected":true, "error":"turn active"}), Some((request.clone(), reply)), |_| {
        panic!("a rejected setting must not be published")
    }).unwrap();
    assert_eq!(receiver.try_recv().unwrap().unwrap_err(), "turn active");
    assert_eq!(current, "old");
    let (reply, mut receiver) = oneshot::channel();
    handle_bridge_response(&json!({"ok":true}), Some((request, reply)), |wire| {
        current = wire["value"].clone();
        Ok(())
    }).unwrap();
    assert_eq!(receiver.try_recv().unwrap(), Ok(Value::Null));
    assert_eq!(current, "new");
}

#[test]
fn rejected_steer_leaves_session_available_for_cancellation() {
    let (reply, mut receiver) = oneshot::channel();
    handle_bridge_response(&json!({"ok":false,"error":"steer failed"}),
        Some((json!({"type":"steer"}), reply)), |_| unreachable!()).unwrap();
    assert_eq!(receiver.try_recv().unwrap().unwrap_err(), "steer failed");
}

#[test]
fn test_other_bridge_failures_still_stop_session() {
    for (kind, frame, error) in [
        ("cancel", json!({"ok":false, "error":"cancel failed"}), "cancel failed"),
        ("config", json!({"ok":false}), "Native response omitted error detail"),
        ("config", json!({"ok":false, "error":"native config timeout"}), "native config timeout"),
        ("config", json!({"error":"missing status"}), "Native response omitted boolean ok status"),
    ] {
        let (reply, mut receiver) = oneshot::channel();
        let result = handle_bridge_response(&frame, Some((json!({"type":kind}), reply)), |_| unreachable!());
        assert_eq!(result.unwrap_err(), error);
        assert_eq!(receiver.try_recv().unwrap().unwrap_err(), error);
    }
    let frame = json!({"ok":false, "error":"prompt failed"});
    assert_eq!(handle_bridge_response(&frame, None, |_| unreachable!()).unwrap_err(), "prompt failed");
}

#[test]
fn test_native_agents_permission_parameters_unwrap_json_text() {
    assert_eq!(permission_parameters(&json!("{\"command\":\"ls -la\"}")), "{\"command\":\"ls -la\"}");
    assert_eq!(permission_parameters(&json!({"path":"a.txt"})), "{\"path\":\"a.txt\"}");
    assert_eq!(permission_parameters(&json!("plain text")), "plain text");
}

#[test]
fn test_agent_permission_review_requires_unambiguous_one_time_choice() {
    for options in [
        vec![permission_option("yes", "allow_once"), permission_option("yes", "allow_always")],
        vec![permission_option("", "allow_once")],
        vec![permission_option("always", "allow_always")],
    ] {
        assert!(matches!(review_outcome(&options, "safe", "读取文件"), ReviewOutcome::Ask(_)));
    }
}

#[test]
fn test_pi_directory_switch_never_passes_original_session_path_or_approval_to_new_runtime() {
    let (db, conn) = ConversationDatabase::shared_in_memory();
    db.create_tables().unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let launch = |path: &std::path::Path| {
        let settings = HashMap::from([("agent_dir_PI_CODING_AGENT_DIR".to_string(), path.display().to_string())]);
        configuration(&[], &env::provider_settings(&settings), None).unwrap()
    };
    let first = launch(a.path());
    let path = a.path().join("sessions").join("fixture.jsonl").display().to_string();
    db.upsert_agent_session_id_for_instance(7, "pi", Some(21), &path, &first.directory_scope).unwrap();
    super::super::next_permissions::save(&conn, 7, "pi", 21, &path, "pi_approval", "none").unwrap();
    let mut second = launch(b.path());
    second.load_dispatch_permissions(&conn, 7, "pi", 21).unwrap();
    assert_eq!(second.wire["pi_approval"], "all");
    assert!(db.get_agent_session_id_for_instance(7, "pi", Some(21), &second.directory_scope).unwrap().is_none());
    let mut original = launch(a.path());
    original.load_dispatch_permissions(&conn, 7, "pi", 21).unwrap();
    assert_eq!(original.wire["pi_approval"], "none");
    assert_eq!(db.get_agent_session_id_for_instance(7, "pi", Some(21), &original.directory_scope).unwrap(), Some(path));
}
