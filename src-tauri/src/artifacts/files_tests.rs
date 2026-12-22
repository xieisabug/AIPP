use super::*;
use crate::mcp::tool_review::{is_review_exempt_in_scope, is_review_exempt_tool};
use serde_json::json;

#[test]
fn test_artifact_file_first_write_and_edit_share_the_bound_workspace() {
    let data = tempfile::tempdir().unwrap();
    let files = ArtifactFiles::new(data.path(), 7);
    let args = json!({"action":"write","file_path":"Tools/Demo/index.html","content":"hello"});
    assert!(files.resolve(&args).is_err());
    fs::create_dir_all(files.workspace.join(".aipp")).unwrap();
    let path = files.workspace.join("artifacts/Tools/Demo/index.html");
    let operation = Some("aipp:operation");
    let artifact = Some("aipp:artifact");
    for (action, tool) in [("write", "write_file"), ("read", "read_file"), ("edit", "edit_file")] {
        let request = json!({"action":action,"file_path":"Tools/Demo/index.html","content":"hello",
            "old_string":"hello","new_string":"world"});
        let raw = request.to_string();
        assert_eq!(files.resolve(&request).unwrap(), (tool, path.clone()));
        assert_eq!(
            is_review_exempt_in_scope(true, artifact, "artifact_file", &raw, Some(&files)),
            action != "read"
        );
        assert!(!is_review_exempt_tool(true, artifact, "artifact_file", &raw));
        assert!(!is_review_exempt_in_scope(false, artifact, "artifact_file", &raw, Some(&files)));
        let absolute = json!({"file_path":path,"content":"hello"}).to_string();
        assert_eq!(
            is_review_exempt_in_scope(true, operation, tool, &absolute, Some(&files)),
            action != "read"
        );
        assert!(!is_review_exempt_in_scope(false, operation, tool, &absolute, Some(&files)));
        assert!(!is_review_exempt_in_scope(
            true,
            operation,
            "execute_bash",
            &absolute,
            Some(&files)
        ));
        assert!(!is_review_exempt_tool(true, operation, tool, &absolute));
        if action == "write" {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "hello").unwrap();
        }
    }
}

#[test]
fn test_artifact_file_rejects_other_conversations_metadata_and_escape_paths() {
    let data = tempfile::tempdir().unwrap();
    let files = ArtifactFiles::new(data.path(), 7);
    fs::create_dir_all(files.workspace.join(".aipp")).unwrap();
    for path in [
        workspace_path(data.path(), 70).join("artifacts/demo/x"),
        files.workspace.join(".aipp/artifacts.json"),
        files.workspace.join("artifacts_backup/demo/x"),
        files.workspace.join("artifacts/demo/../../.aipp/artifacts.json"),
    ] {
        assert!(!files.exempts(Some("aipp:operation"), "write_file", &json!({"file_path":path})));
        assert!(
            files.resolve(&json!({"action":"write","file_path":path})).is_err(),
            "{}",
            path.display()
        );
    }
    // Only artifact_file interprets relative paths under artifacts_dir. In
    // particular, an artifact key may itself be named "artifacts".
    let relative = json!({"action":"write","file_path":"artifacts/demo/index.html"});
    assert!(!files.exempts(Some("aipp:operation"), "write_file", &relative));
    assert_eq!(
        files.resolve(&relative).unwrap().1,
        files.workspace.join("artifacts/artifacts/demo/index.html")
    );
    for path in [
        "index.html",
        "../demo/x",
        "demo/../x",
        r"demo\..\x",
        "demo/.aipp/x",
        "demo/x:stream",
        "demo/.. /x",
    ] {
        assert!(files.resolve(&json!({"action":"write","file_path":path})).is_err(), "{path}");
    }
    assert!(files
        .resolve(&json!({"action":"write","file_path":"demo/x","conversation_id":8}))
        .is_err());
    assert!(files.resolve(&json!({"action":"execute_bash","file_path":"demo/x"})).is_err());
}

#[test]
fn test_artifact_file_rechecks_existing_links_and_missing_descendants() {
    let data = tempfile::tempdir().unwrap();
    let files = ArtifactFiles::new(data.path(), 7);
    let dir = files.workspace.join("artifacts/demo");
    fs::create_dir_all(&dir).unwrap();
    let outside = data.path().join("outside");
    fs::write(&outside, "unchanged").unwrap();
    let target = dir.join("index.html");
    assert!(files.check(&target).is_ok());
    fs::hard_link(&outside, &target).unwrap();
    assert!(files.check(&target).is_err());
    assert!(files.check(&target.join("new.txt")).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(data.path(), dir.join("link")).unwrap();
        assert!(files.check(&dir.join("link/new.txt")).is_err());
        std::os::unix::fs::symlink(data.path().join("missing"), dir.join("dangling")).unwrap();
        assert!(files.check(&dir.join("dangling")).is_err());
    }
}
