use super::*;
use serde_json::json;
use std::fs;

fn workspace() -> (tempfile::TempDir, ArtifactFiles, PathBuf) {
    let data = tempfile::tempdir().unwrap();
    let files = ArtifactFiles::new(data.path(), 7);
    let dir = data.path().join("artifact_workspaces/conversation_7/artifacts/demo");
    fs::create_dir_all(&dir).unwrap();
    (data, files, dir.join("index.html"))
}

#[test]
fn test_native_artifact_claude_and_acp_require_native_identity_and_one_target() {
    let (data, files, path) = workspace();
    let outside = data.path().join("other");
    let mut diff = json!({"kind":"edit","toolCallId":"d","rawInput":{"path":path,"content":"b"},
        "content":[{"type":"diff","path":path,"newText":"b"}]});
    assert!(Writes::acp("acp", &diff).unwrap().allowed(&files));
    diff["content"] = json!([]);
    assert!(Writes::acp("acp", &diff).is_none());
    for (name, input) in [
        ("Write", json!({"file_path":path,"content":"a"})),
        ("Edit", json!({"file_path":path,"old_string":"a","new_string":"b"})),
        ("MultiEdit", json!({"file_path":path,"edits":[{"old_string":"a","new_string":"b"}]})),
    ] {
        let mut req = json!({"subtype":"can_use_tool","tool_name":name,"input":input});
        assert!(Writes::claude(&req).unwrap().allowed(&files));
        req["blocked_path"] = json!(outside);
        assert!(Writes::claude(&req).is_none());
        let mut call = json!({"kind":"edit","toolCallId":"a","rawInput":input,
            "_meta":{"claudeCode":{"toolName":name}},"locations":[{"path":path}]});
        assert!(Writes::acp("acp", &call).unwrap().allowed(&files));
        call["locations"] = json!([{"path":path},{"path":outside}]);
        assert!(Writes::acp("acp", &call).is_none());
    }
    let req = json!({"subtype":"can_use_tool","tool_name":"Write","input":{"file_path":path,"content":"x"}});
    for (key, value) in [
        ("tool_name", "Read"),
        ("tool_name", "Bash"),
        ("tool_name", "mcp__x__Write"),
        ("permission_mode", "plan"),
        ("subtype", "other"),
    ] {
        let mut invalid = req.clone();
        invalid[key] = json!(value);
        assert!(Writes::claude(&invalid).is_none());
    }
}

#[test]
fn test_native_artifact_bridge_writes_recheck_scope_and_reject_unverified_tools() {
    let (data, files, path) = workspace();
    fs::write(&path, "a").unwrap();
    let other = ArtifactFiles::new(data.path(), 8);
    for (driver, frame) in [
        ("pi", json!({"fileTool":"write","input":json!({"path":path,"content":"a"}).to_string()})),
        (
            "pi",
            json!({"fileTool":"edit","input":json!({"path":path,"edits":[{"oldText":"a","newText":"b"}]}).to_string()}),
        ),
        ("opencode", json!({"fileTool":"write","fileInput":{"filePath":path,"content":"a"}})),
        (
            "opencode",
            json!({"fileTool":"edit","fileInput":{"filePath":path,"oldString":"a","newString":"b"}}),
        ),
    ] {
        let writes = Writes::bridge(driver, &frame).unwrap();
        assert!(writes.allowed(&files));
        assert!(!writes.allowed(&other));
        assert!(Writes::bridge("cursor", &frame).is_none());
        for (key, value) in [
            ("fileTool", json!("bash")),
            ("fileTool", json!(null)),
            ("toolMeta", json!({"mcp":{"serverName":"foreign"}})),
            ("confirmation", json!("fake")),
        ] {
            let mut invalid = frame.clone();
            invalid[key] = value;
            assert!(Writes::bridge(driver, &invalid).is_none());
        }
        fs::hard_link(&path, data.path().join("link")).unwrap();
        assert!(!writes.allowed(&files));
        fs::remove_file(data.path().join("link")).unwrap();
    }
}

#[test]
fn test_native_artifact_acp_drivers_reject_ambiguous_permission_frames() {
    let (data, files, path) = workspace();
    for (driver, name, args) in [
        ("kiro", "fs_write", json!({"path":path,"command":"create","file_text":"a"})),
        (
            "kiro",
            "fs_write",
            json!({"path":path,"command":"str_replace","old_str":"a","new_str":"b"}),
        ),
        ("antigravity", "write_to_file", json!({"TargetFile":path,"CodeContent":"a"})),
        ("antigravity", "edit_file", json!({"Path":path,"Target":"a","Replacement":"b"})),
        (
            "antigravity",
            "multi_replace_file_content",
            json!({"TargetFile":path,"ReplacementChunks":[{"TargetContent":"a","ReplacementContent":"b"}]}),
        ),
    ] {
        let call = json!({"toolCallId":"one","kind":"edit","name":name,"args":args,"rawInput":args,
            "content":[{"type":"diff","path":path,"newText":"b"}]});
        assert!(Writes::bridge(driver, &json!({"fileCall":call})).unwrap().allowed(&files));
        for (key, value) in [
            ("name", json!("execute")),
            ("kind", json!("delete")),
            ("args", json!({})),
            ("_meta", json!({"mcp":{}})),
            ("content", json!([{"type":"diff","path":data.path(),"newText":"x"}])),
        ] {
            let mut invalid = call.clone();
            invalid[key] = value;
            assert!(Writes::acp(driver, &invalid).is_none());
        }
    }
}

fn start(changes: &mut CodexChanges, entries: Value) {
    let event = json!({"threadId":"t","turnId":"a","item":{
        "id":"i","type":"fileChange","status":"inProgress","changes":entries}});
    changes.observe("item/started", &event, "t", Some("a"));
}

fn approval() -> Value {
    json!({"method":"item/fileChange/requestApproval","params":{
        "threadId":"t","turnId":"a","itemId":"i","grantRoot":null}})
}

#[test]
fn test_native_artifact_codex_only_accepts_the_complete_batch_once() {
    let (data, files, path) = workspace();
    let add = json!({"kind":{"type":"add"},"path":path,"diff":"a"});
    let edit = json!({"kind":{"type":"update","move_path":null},"path":path.with_extension("js"),"diff":"b"});
    let mut changes = CodexChanges::default();
    start(&mut changes, json!([add, edit]));
    let mut wrong = approval();
    wrong["params"]["turnId"] = json!("b");
    assert!(changes.take(&wrong, "t", Some("b")).is_none());
    wrong = approval();
    wrong["method"] = json!("item/commandExecution/requestApproval");
    assert!(changes.take(&wrong, "t", Some("a")).is_none());
    assert!(changes.take(&approval(), "t", Some("a")).unwrap().allowed(&files));
    assert!(changes.take(&approval(), "t", Some("a")).is_none());

    for extra in [
        json!({"kind":{"type":"delete"},"path":path,"diff":"-"}),
        json!({"kind":{"type":"update","movePath":path},"path":path,"diff":"x"}),
        json!({"kind":{"type":"add"},"path":data.path().join("outside"),"diff":"z"}),
        json!({}),
    ] {
        start(&mut changes, json!([add, extra]));
        assert!(!changes.take(&approval(), "t", Some("a")).is_some_and(|w| w.allowed(&files)));
        start(&mut changes, json!([add]));
        for update in [&extra, &edit] {
            let frame = json!({"threadId":"t","turnId":"a","itemId":"i","changes":[update]});
            changes.observe("item/fileChange/patchUpdated", &frame, "t", Some("a"));
        }
        assert!(!changes.take(&approval(), "t", Some("a")).is_some_and(|w| w.allowed(&files)));
    }
    start(&mut changes, json!([add]));
    let mut root = approval();
    root["params"]["grantRoot"] = json!(path.parent());
    assert!(changes.take(&root, "t", Some("a")).is_none());
    start(&mut changes, json!([add]));
    start(&mut changes, json!([edit]));
    assert!(changes.take(&approval(), "t", Some("a")).is_none());
    start(&mut changes, json!([add]));
    changes.observe(
        "item/completed",
        &json!({"threadId":"t","turnId":"a","item":{"id":"i"}}),
        "t",
        Some("a"),
    );
    assert!(changes.take(&approval(), "t", Some("a")).is_none());
}
